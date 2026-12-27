use serde_json::Value;
use std::{
    collections::{BTreeMap, VecDeque},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[derive(Clone)]
pub enum FixtureReply {
    Status {
        status: u16,
        body: String,
    },
    CloseDelimited {
        body: String,
    },
    Redirect {
        location: String,
    },
    DelayedHeaders {
        delay: Duration,
        body: String,
    },
    DelayedBody {
        delay: Duration,
        body: String,
    },
    Barrier {
        barrier: ResponseBarrier,
        body: String,
    },
}
#[derive(Clone, Default)]
pub struct ResponseBarrier(Arc<(Mutex<(bool, bool)>, Condvar)>);
impl ResponseBarrier {
    pub fn wait_until_entered(&self) {
        let (lock, wake) = &*self.0;
        let state = lock.lock().unwrap();
        let (state, timeout) = wake
            .wait_timeout_while(state, Duration::from_secs(5), |state| !state.0)
            .unwrap();
        assert!(
            state.0 && !timeout.timed_out(),
            "provider did not reach barrier"
        );
    }
    pub fn release(&self) {
        let (lock, wake) = &*self.0;
        lock.lock().unwrap().1 = true;
        wake.notify_all();
    }
    fn wait(&self, stop: &AtomicBool) {
        let (lock, wake) = &*self.0;
        let mut state = lock.lock().unwrap();
        state.0 = true;
        wake.notify_all();
        let start = std::time::Instant::now();
        while !state.1 && !stop.load(Ordering::Relaxed) {
            if start.elapsed() >= Duration::from_secs(20) {
                drop(state);
                panic!("test did not release provider barrier");
            }
            state = wake
                .wait_timeout(state, Duration::from_millis(10))
                .unwrap()
                .0;
        }
    }
}
#[derive(Default)]
struct Captures {
    requests: Vec<Value>,
    headers: Vec<String>,
}
enum Replies {
    Repeated(FixtureReply),
    Sequence(VecDeque<FixtureReply>),
    ByText(BTreeMap<String, FixtureReply>),
}
pub struct HttpFixture {
    url: String,
    stop: Arc<AtomicBool>,
    captures: Arc<Mutex<Captures>>,
    worker: Option<JoinHandle<()>>,
}
impl HttpFixture {
    pub fn start(reply: FixtureReply) -> Self {
        Self::start_with_replies(Replies::Repeated(reply))
    }
    /// Serve each response once in request order.
    ///
    /// # Panics
    /// Panics for an empty sequence, or on drop if a request exhausted it.
    pub fn start_sequence(replies: Vec<FixtureReply>) -> Self {
        assert!(!replies.is_empty(), "fixture response sequence is empty");
        Self::start_with_replies(Replies::Sequence(replies.into()))
    }

    /// Serves concurrent requests according to their single input text.
    ///
    /// # Arguments
    ///
    /// * `replies_by_text` — reusable replies for every expected query.
    ///
    /// # Returns
    ///
    /// A local server that joins all response threads on drop.
    ///
    /// # Panics
    ///
    /// Panics on listener setup failure or on drop after an unexpected request.
    pub fn start_by_text(replies_by_text: BTreeMap<String, FixtureReply>) -> Self {
        Self::start_with_replies(Replies::ByText(replies_by_text))
    }

    pub fn get_base_url(&self) -> String {
        self.url.clone()
    }
    pub fn take_requests(&self) -> Vec<Value> {
        std::mem::take(&mut self.captures.lock().unwrap().requests)
    }
    pub fn take_headers(&self) -> Vec<String> {
        std::mem::take(&mut self.captures.lock().unwrap().headers)
    }

    fn start_with_replies(replies: Replies) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let captures = Arc::new(Mutex::new(Captures::default()));
        let worker_stop = Arc::clone(&stop);
        let worker_captures = Arc::clone(&captures);
        let worker = thread::spawn(move || {
            serve_requests(&listener, replies, &worker_captures, &worker_stop);
        });
        Self {
            url: format!("http://{address}/api"),
            stop,
            captures,
            worker: Some(worker),
        }
    }
}
impl Drop for HttpFixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let result = worker.join();
            if !thread::panicking() {
                result.unwrap();
            }
        }
    }
}

fn serve_requests(
    listener: &TcpListener,
    replies: Replies,
    captures_mutex: &Mutex<Captures>,
    stop: &AtomicBool,
) {
    match replies {
        Replies::ByText(replies_by_text) => thread::scope(|scope| {
            let replies_by_text = &replies_by_text;
            while let Some(mut stream) = accept_request(listener, stop) {
                scope.spawn(move || {
                    let request = capture_request(&mut stream, captures_mutex);
                    let text = get_query_text(&request).expect("single query");
                    let reply = replies_by_text.get(text).expect("unexpected query");
                    write_reply(&mut stream, reply, stop);
                });
            }
        }),
        Replies::Repeated(reply) => {
            while let Some(mut stream) = accept_request(listener, stop) {
                capture_request(&mut stream, captures_mutex);
                write_reply(&mut stream, &reply, stop);
            }
        }
        Replies::Sequence(mut replies) => {
            while let Some(mut stream) = accept_request(listener, stop) {
                capture_request(&mut stream, captures_mutex);
                let reply = replies
                    .pop_front()
                    .expect("fixture response sequence exhausted");
                write_reply(&mut stream, &reply, stop);
            }
        }
    }
}

/// Returns the single input string of a query request.
///
/// # Arguments
///
/// * `request` — JSON body received by the provider fixture.
///
/// # Returns
///
/// The query text, or `None` if the request does not contain exactly one string.
pub(crate) fn get_query_text(request: &Value) -> Option<&str> {
    let [text] = request["input"].as_array()?.as_slice() else {
        return None;
    };
    text.as_str()
}

fn accept_request(listener: &TcpListener, stop: &AtomicBool) -> Option<TcpStream> {
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _)) => return Some(stream),
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(2));
            }
            Err(error) => panic!("fixture accept failed: {error}"),
        }
    }
    None
}

fn capture_request(stream: &mut TcpStream, captures_mutex: &Mutex<Captures>) -> Value {
    stream.set_nonblocking(false).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut bytes = Vec::new();
    let end = loop {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        bytes.push(byte[0]);
        if bytes.ends_with(b"\r\n\r\n") {
            break bytes.len();
        }
    };
    let headers = String::from_utf8(bytes.clone()).unwrap();
    let length: usize = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().unwrap())
        })
        .unwrap();
    bytes.resize(end + length, 0);
    stream.read_exact(&mut bytes[end..]).unwrap();
    let request: Value = serde_json::from_slice(&bytes[end..]).unwrap();
    let mut captures = captures_mutex.lock().unwrap();
    captures.requests.push(request.clone());
    captures.headers.push(headers);
    request
}

fn pause(delay: Duration, stop: &AtomicBool) {
    let start = std::time::Instant::now();
    while start.elapsed() < delay && !stop.load(Ordering::Relaxed) {
        thread::sleep(Duration::from_millis(2));
    }
}
fn write_reply(stream: &mut TcpStream, reply: &FixtureReply, stop: &AtomicBool) {
    let (status, body, extra) = match reply {
        FixtureReply::Status { status, body } => (*status, body.as_str(), String::new()),
        FixtureReply::Redirect { location } => (302, "", format!("Location: {location}\r\n")),
        FixtureReply::DelayedHeaders { delay, body } => {
            pause(*delay, stop);
            (200, body.as_str(), String::new())
        }
        FixtureReply::CloseDelimited { body } | FixtureReply::DelayedBody { body, .. } => {
            (200, body.as_str(), String::new())
        }
        FixtureReply::Barrier { barrier, body } => {
            barrier.wait(stop);
            (200, body.as_str(), String::new())
        }
    };
    if stop.load(Ordering::Relaxed) {
        return;
    }
    let length = if matches!(reply, FixtureReply::CloseDelimited { .. }) {
        String::new()
    } else {
        format!("Content-Length: {}\r\n", body.len())
    };
    let header = format!(
        "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\n{length}Connection: close\r\n{extra}\r\n"
    );
    if stream.write_all(header.as_bytes()).is_err() {
        return;
    }
    if let FixtureReply::DelayedBody { delay, .. } = reply {
        pause(*delay, stop);
    }
    let _ = stream.write_all(body.as_bytes());
}
