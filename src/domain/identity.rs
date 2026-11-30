use super::ValueError;
use std::borrow::{Borrow, Cow};

/// A lexically normalized path relative to the Git root; no filesystem access.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct RepoPath(String);

impl RepoPath {
    /// Parses a root-relative path, normalizing dot components and rejecting unsafe forms.
    ///
    /// # Arguments
    ///
    /// * `raw` — the candidate root-relative path to normalize.
    ///
    /// # Returns
    /// The parsed root-relative path.
    ///
    /// # Errors
    /// Returns [`ValueError::InvalidPath`] for absolute paths, C0 control characters,
    /// `#`, root escapes, or a path that normalizes to an empty string.
    pub fn parse(raw: &str) -> Result<Self, ValueError> {
        Ok(Self(normalize_path(raw)?.into_owned()))
    }

    /// Returns the normalized path, preserving case and Unicode.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An explicit X-4 heading anchor, excluding source line-range syntax.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Anchor(String);

impl Anchor {
    /// Parses an anchor, rejecting invalid ASCII grammar and the reserved line-range form.
    ///
    /// # Arguments
    ///
    /// * `raw` — the candidate anchor text without the hash separator.
    ///
    /// # Returns
    /// The parsed anchor.
    ///
    /// # Errors
    /// Returns [`ValueError::InvalidAnchor`] unless the anchor starts with an
    /// ASCII letter and contains only ASCII letters, digits, `_` or `-`.
    /// The source line-range form `L<digits>-L<digits>` is also rejected.
    pub fn parse(raw: &str) -> Result<Self, ValueError> {
        validate_anchor(raw)?;
        Ok(Self(raw.into()))
    }

    /// Returns the validated anchor without the hash separator.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Identity of a whole Markdown file or an anchored knowledge section.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct KnowledgeId(String);

impl KnowledgeId {
    /// Parses a root-relative Markdown path and optional explicit anchor.
    ///
    /// # Arguments
    ///
    /// * `raw` — the identity text, optionally containing a `#` and explicit anchor.
    ///
    /// # Returns
    /// The parsed knowledge identity.
    ///
    /// # Errors
    /// Returns [`ValueError::InvalidPath`] for an invalid path or a path without
    /// a `.md` or `.markdown` suffix, and [`ValueError::InvalidAnchor`] for an
    /// invalid explicit anchor.
    pub fn parse(raw: &str) -> Result<Self, ValueError> {
        let (path, anchor) = match raw.split_once('#') {
            Some((path, anchor)) => {
                validate_anchor(anchor)?;
                (path, Some(anchor))
            }
            None => (raw, None),
        };
        // A canonical identity needs only the allocation for its complete spelling.
        match normalize_path(path)? {
            Cow::Borrowed(path) => {
                validate_knowledge_path(path)?;
                Ok(Self(raw.to_owned()))
            }
            Cow::Owned(path) => {
                Self::new(RepoPath(path), anchor.map(|text| Anchor(text.to_owned())))
            }
        }
    }

    /// Creates a knowledge identity from validated components.
    ///
    /// # Arguments
    ///
    /// * `path` — the validated root-relative Markdown path.
    /// * `anchor` — the validated optional heading anchor to append.
    ///
    /// # Returns
    /// The validated knowledge identity.
    ///
    /// # Errors
    /// Returns [`ValueError::InvalidPath`] when the path does not end in `.md`
    /// or `.markdown`.
    pub fn new(path: RepoPath, anchor: Option<Anchor>) -> Result<Self, ValueError> {
        validate_knowledge_path(path.as_str())?;
        let mut result = path.0;
        if let Some(a) = anchor {
            result.push('#');
            result.push_str(a.as_str());
        }
        Ok(Self(result))
    }

    /// Returns the canonical identity, including its optional anchor.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for KnowledgeId {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

fn normalize_path(raw: &str) -> Result<Cow<'_, str>, ValueError> {
    if raw.starts_with('/') || raw.bytes().any(|byte| byte <= 0x1f || byte == b'#') {
        return Err(ValueError::InvalidPath);
    }
    if raw.split('/').all(|part| !matches!(part, "" | "." | "..")) {
        return Ok(Cow::Borrowed(raw));
    }
    let mut parts = Vec::new();
    for part in raw.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop().ok_or(ValueError::InvalidPath)?;
            }
            _ => parts.push(part),
        }
    }
    if parts.is_empty() {
        return Err(ValueError::InvalidPath);
    }
    Ok(Cow::Owned(parts.join("/")))
}

fn validate_knowledge_path(path: &str) -> Result<(), ValueError> {
    if !path.ends_with(".md") && !path.ends_with(".markdown") {
        return Err(ValueError::InvalidPath);
    }
    Ok(())
}

fn validate_anchor(raw: &str) -> Result<(), ValueError> {
    let is_reserved = raw
        .strip_prefix('L')
        .and_then(|r| r.split_once("-L"))
        .is_some_and(|(a, b)| is_ascii_digits_only(a) && is_ascii_digits_only(b));
    if !raw.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        || !raw
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        || is_reserved
    {
        return Err(ValueError::InvalidAnchor);
    }
    Ok(())
}

fn is_ascii_digits_only(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

#[cfg(test)]
#[path = "identity_test.rs"]
mod tests;
