# Letopis #123 — Multi-query search Implementation Plan

> Этот документ описывает исходную реализацию на `fc379151`. Отдельное
> [предложение по параллельному поиску](../specs/2026-12-27-issue-123-parallel-queries.md) меняет границы чтения и
> состав задач. Исходные решения и измерения сохранены для сравнения.

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Один вызов `search` принимает несколько формулировок и возвращает точный глобальный Top-K уникальных ссылок.

**Architecture:** SQLite сортирует полные списки FTS5 и vec1 в одном закреплённом чтении. `SearchService` фильтрует и суммирует вклады в Rust. `EmbeddingService` параллельно вызывает провайдера и публикует одну диагностику на команду.

**Tech Stack:** Rust 1.95.0, rusqlite 0.40.2, FTS5, vec1 flat/cos, ureq 3.4.2, futures 0.3.34 с thread-pool, Python 3.12 и Ollama для измерений.

**Spec:** [Согласованный дизайн](../specs/2026-12-27-issue-123-multi-query-search-design.md) · [Сравнение формул](../../zkit/letopis/checks/issue-123-rrf/report.md)

## Global Constraints

- Рабочая копия `/Users/zdkadiev/.codex/worktrees/letopis-issue-123/letopis`, ветка
  `feat/issue-123-multi-query-search`. Сверять [AGENTS.md](../../../AGENTS.md) и спецификацию перед каждой задачей.
- `queries` обязателен. Точные дубли эквивалентны одной строке. Нет отдельного лимита Q. Исключить `query`,
  `paths`, граф, пагинацию, публичные веса и настройки пула.
- Только итоговый K = min(limit или 100, 100). Полные списки по одному, без поточной выдачи в сервис. Прямая
  сумма Weighted RRF в порядке Rust `str::Ord`, FTS перед семантикой, веса `0.425` и `1.0 - 0.425`, сдвиг 5,
  точное сравнение `f64`, затем ID.
- Один refresh, preflight всех ревизий, одно чтение кэша и прикреплённых векторов. HTTP без записи. Схема,
  режим vec1, drain и вывод ссылок сохраняются.
- Только новая прямая зависимость `futures = { version = "=0.3.34", features = ["thread-pool"] }`. Никаких
  изменений Cargo до задачи 4.
- В каждом цикле проверить падение по смыслу до правки, оформить Given/When/Then, после успеха проверить
  описанную мутацию, восстановить код и повторить тесты. Перед каждым коммитом Rust — `make fmt`, `make check`,
  `git diff --check`. Стадировать только перечисленные изменения, проверить `git diff --cached --stat`.
  Команды запускаются из корня этой рабочей копии.

## Review Focus

1. Один ID занимает третье место во всех каналах с разными лидерами и выигрывает при K=2. Проверяют задачи 1 и 3.
2. Отфильтрованный лидер, два адреса одного знания и изменившийся файл не должны сдвинуть ранги или дать два
   наблюдения. Задачи 1 и 5.
3. JSON-экранирование даёт точный дубль, а отличающиеся регистр и пробелы сохраняют разные запросы. Задача 3.
4. Первая строка завершается последней, другая падает, следующая группа успешна. Не терять диагностику и не
   менять порядок. Задачи 2 и 4.
5. Публикация индекса или смена модели между группами не смешивает снимки и не стирает чужую ошибку. Задача 5.

---

### Task 1: Полные каналы и точный Top-K одной строки

**Files:**
`src/service/{mod,types,search,search_test,test_utils,document_refresher_test,status_test,traversal_test}.rs`,
`src/storage/{cache,cache_test,vector}.rs`,
`tests/{storage_cache,storage_vectors,knowledge_search,search_filters}.rs`. Остальные прямые вызовы
перечислить командой ниже.

**Interfaces:**
`StorageReader::text_index_get_by_any_token(&self, tokens: &[&str]) -> StorageResult<Vec<TextMatch>>` и
`vector_index_get_by_vector(&self, expected: &Sha256, query: &[f32], dimensions: usize) -> StorageResult<VectorOutcome<Vec<VectorMatch>>>`.
Сохранить поля существующих типов совпадений для проверки ID, row_id, search_hash и метрик. Прежний лимит
исчезает из методов хранилища и их документации. В `search.rs` один приватный `SearchRanking` на вызов с
`add_text_matches(&mut self, matches: Vec<TextMatch>) -> CommandResult<()>`,
`add_vector_matches(&mut self, matches: Vec<VectorMatch>) -> CommandResult<()>` и
`into_links(self, limit: NonZeroUsize) -> CommandResult<Vec<SearchLink>>`. Существующие проверки
`SearchEligibility` и `CurrentKnowledge` принадлежат этому вызову.

- [x] В `tests/knowledge_search.rs` заменить ожидание
  `restrictive_filter_does_not_refill_outside_sql_candidates` на `eligible_tail_survives_limit_one` с
  `assert_eq!(links[0].element_id.as_str(), "b.md")`. В `tests/search_filters.rs` для имеющегося примера с
  `code.rs` проверить `assert_eq!(ids(&value["result"]), ["a.md"])`. В обоих случаях K=1.
- [x] В `tests/storage_cache.rs` и `tests/storage_vectors.rs` до изменения сигнатур потребовать при старом
  лимите 1 соответственно `["a.md","b.md","c.md"]` и `["z.md","a.md","b.md","c.md"]`. Испорченный URI в хвосте
  должен дать `InternalError` и при K=1. Запустить
  `cargo test --locked --offline --test knowledge_search eligible_tail_survives_limit_one` и
  `cargo test --locked --offline --test storage_cache --test storage_vectors --no-fail-fast`, зафиксировать
  провал старой обрезки.
- [x] Найти потребителей через
  `rg -l 'text_index_get_by_any_token|vector_index_get_by_vector|vector_index_get_nearest_by_vector' src tests`.
  Удалить параметр лимита и соответствующие привязки SQL в `cache.rs:604` и `vector.rs:673`, обновить все
  найденные вызовы, тестовые реализации и макросы. Оставить native K по числу ключей, joins, исключение
  source, порядок метрики и URI. Литеральный OR остаётся в хранилище.
- [x] В `src/service/search_test.rs` добавить `overlap_below_both_heads_wins`. Для FTS [a,b,x] и semantic
  [c,d,x] проверить `assert_eq!(rank_ids(&fts, &vectors, 2), ["x.md","c.md"])`. На семи совпадениях и K=5
  проверить `assert_eq!(fixture.reads.get(), 5)` без фильтров и `assert_eq!(fixture.reads.get(), 7)` при
  `needs_recheck:false`. Сохранить проверки signed zero, nonfinite, дубликатов, равенств и разницы в один шаг
  округления.
- [x] Заменить одновременную материализацию каналов в `SearchService::search` и `rank_candidates` на указанный
  аккумулятор. Получать один список, проверять конечность метрик до фильтров, учитывать только первое
  вхождение ID, выдавать последовательные ранги прошедшим фильтры, прибавлять `calculate_rank_weight`
  непосредственно к сумме. Освобождать список перед следующим SQL. Сортировать итог один раз.
- [x] Разделить проверку ограничений и построение ссылки. Хранить решение по ID, сравнения ревизий и при
  необходимости уже вычисленные флаги на один вызов. Для источника и ревизии требовать одну привязку. Без
  `needs_recheck` читать рабочие файлы только у победителей. Без фильтров отложить также метаданные и
  привязки. Сверять загруженные метаданные с информацией выбранного совпадения. Не скрывать повреждение
  прочитанных строк.
- [x] Проверить `cargo test --locked --offline --lib service::search` и
  `cargo test --locked --offline --test knowledge_search --test search_filters --test storage_cache --test storage_vectors`.
  Ожидать 0 ошибок. Мутации — обрезка списка до одного ID, подсчёт исключённого ранга, повторное наблюдение.
  Закоммитить `git commit -m "Rank complete eligible search channels before the global limit"`.

Проверено в `e9066149`.

### Task 2: Отделить получение векторов от публикации диагностики

**Files:** `src/service/{mod,types,embedding,embedding_test,search,search_test,traversal_test}.rs`,
`tests/{embedding_service,search_filter_fallback}.rs`.

**Interfaces:** В `types.rs` добавить
`QueryEmbeddingGroup::Ready { embeddings: Vec<QueryEmbedding>, last_error: Option<QueryError> }` и
`QueryEmbeddingGroup::Unavailable`. В `Embedder` добавить
`embed_query_group(&mut self, config: &EmbeddingConfig, dimensions: Option<NonZeroUsize>, texts: &[&str]) -> EmbeddingResult<QueryEmbeddingGroup>`
и
`publish_query_result(&mut self, identity: &Sha256, failure: Option<&QueryError>) -> EmbeddingResult<VectorOutcome<()>>`.
Существующие одиночные методы сохраняют контракты, вызывая общую логику для одной строки. `Unavailable` всей
группы прекращает дальнейшие попытки. Сбой отдельной строки даёт `QueryEmbedding::Unavailable` ровно в её
позиции.

- [x] Добавить `group_preserves_failure_until_publication` в `embedding_test.rs`. Управляемый провайдер для
  `["a","b"]` возвращает ошибку, затем вектор. Проверить `assert_eq!(embeddings.len(), 2)`,
  `assert!(matches!(embeddings[0], QueryEmbedding::Unavailable))`, `assert_eq!(last_error.unwrap().at, 42)`
  при часах 42. Проверить старое значение `query_error` до публикации и одну замену после неё. Для смены
  identity ожидать `VectorOutcome::ConfigChanged`.
- [x] Запустить `cargo test --locked --offline --lib group_preserves_failure_until_publication`. Сначала
  подтвердить отсутствие API, затем на первой реализации проверить, что преждевременная очистка диагностики
  ломает сценарий.
- [x] Реализовать последовательную группу через текущие проверки области транзакции, конфигурации и
  размерности до и после вычисления. Разделить `compute_vector` и `publish_query`, сохранить безопасный
  `QueryError { at, error }`. Согласовать тестовые реализации `Embedder`. Без HTTP и при несовместимой
  identity не писать диагностику.
- [x] В `search.rs` перевести `QueryCandidates` на новый API. Хранить последний сбой в порядке строк и число
  завершённых вычислений. Выполнить финализацию один раз на обеих ветвях результата поиска, с проверкой
  identity. Ошибка SQL после сбоя провайдера сохраняет этот сбой. Неполная серия без сбоев сохраняет прежнюю
  запись. Полный успех очищает её даже при последующей ошибке чтения победителя. При двух ошибках возвращать
  исходную ошибку поиска.
- [x] Добавить `late_search_failure_preserves_query_diagnostic_policy` в `search_test.rs` с тремя исходами
  `assert_eq!(stored, Some(failure))`, `assert_eq!(stored, Some(previous))`, `assert_eq!(stored, None)`.
  До задачи 3 проверять прерванную серию на состоянии финализации, затем на нескольких строках.
  Проверить отказ записи и первичную ошибку. Запустить `cargo test --locked --offline --lib service::` и
  `cargo test --locked --offline --test embedding_service --test search_filter_fallback`, ожидать успех.
  Мутация — удалять запись после любого успеха. Коммит
  `git commit -m "Publish query diagnostics once per search"`.

Проверено в `cb3370d4` и `74e13523`. Ошибка группы `QueryEmbeddingGroupError` хранит также последнюю
диагностику, если после отказа провайдера упало чтение параметров из SQL.

### Task 3: Один запрос CLI с несколькими строками

**Files:** `src/cli/{input,cli_test,help}.rs`, `src/{commands,commands_test}.rs`,
`src/service/{types,search,search_test}.rs`,
`tests/{knowledge_search,search_consistency,search_filters,search_filter_fallback,cli_reading,cli_help}.rs`,
потребители ниже, `README.md`, `skills/letopis-search/SKILL.md`,
`docs/zkit/letopis/contracts/{X-1-cli.md,schemas/X-1-cli.yaml}`.

**Interfaces:** `SearchInput.queries: Vec<String>`, `SearchRequest.queries: Vec<String>` вместо `query`. Общая
`SearchRequest::validate_queries(&self) -> CommandResult<()>` при разборе и при прямом входе сервиса до
refresh. Приватная `get_unique_queries(queries: &[String]) -> Vec<&str>` в `search.rs` оставляет уникальные
исходные строки с токенами по возрастанию. Использовать API задач 1 и 2. Сигнатуры `Searcher::search` и
`SearchLink` остаются прежними.

- [x] В `src/cli/cli_test.rs::search_tests` добавить `search_requires_nonblank_queries`. Проверить
  `assert!(parse(r#"{"queries":["x","x","!!!"]}"#).is_ok())` и
  `assert_eq!(parse(body).unwrap_err().get_kind(), CommandErrorKind::InvalidRequest)` для отсутствия поля,
  null, [], числа, строки вместо массива, массива с null/числом/пустой/пробельной строкой, дубликата ключа,
  `query`, `paths`, неизвестного поля вместе с корректным массивом. Сохранить изолированные проверки limit и
  filters с валидным новым входом. Проверить падение
  `cargo test --locked --offline --lib search_requires_nonblank_queries`.
- [x] В `src/service/search_test.rs` добавить `three_third_places_beat_disjoint_heads`. Для FTS [a,b,x],
  [c,d,x], [e,f,x] проверить `assert_eq!(ids, ["x.md","a.md","c.md","e.md","b.md","d.md","f.md"])` и префиксы
  K=1,2,5. В `exact_query_duplicates_preserve_original_text` для JSON `["x","\u0078","X"," x ","!!!"]`
  проверить `assert_eq!(provider_texts, [" x ","X","x"])` на входе исполнителя, тот же ответ после перестановки и
  `assert_eq!(refresh_count, 1)`. Для одних знаков пунктуации проверить пустой ответ, ноль MATCH/HTTP и
  preflight всех OID.
- [x] Выполнить замену DTO и общей проверки, использовать trim только для определения пустоты. Получать
  конфигурацию один раз и обходить строки внутри одного `with_read_tx`. До задачи 4 подавать группы по одной
  строке. Перенести финализацию диагностики за весь цикл. Точный повтор не участвует ни в HTTP, ни в RRF.
  Применить K один раз после цикла. Провести сценарий частичного успеха и раннего выхода из задачи 2 на
  нескольких строках.
- [x] Мигрировать активные вызовы по `rg -n 'SearchRequest *\{|"query"|\.query\b' src tests -g '*.rs'`,
  включая `tests/support/thin_slice.rs`. Проверить экранированные тела отдельно через
  `rg -n 'query' tests -g '*.rs'`. Сохранить самостоятельные поля других протоколов и намеренно ошибочные
  примеры.
- [x] В `tests/cli/{run,tk24_workflow}.py`, `tests/cli/README.md`, `tests/target_corpus/{run,test_run}.py`,
  `tests/performance/{scenarios,contention,test_compare,test_scenarios,test_contention,test_ownership,test_profile}.py`
  мигрировать обращения к текущему бинарнику. Старые пустые пробы без MATCH заменить на
  `{"queries":["!!!"],"limit":1}`. Проверить ожидаемые тела в моках. В `test_compare.py` учитывать, что список
  `["!!!"]` непустой, но токенов не даёт. Сохранить старый протокол в зафиксированных запусках #100 и старых
  бинарниках.
- [x] В схеме `$defs.SearchInput` потребовать `queries`, массив с minItems=1 и строками, содержащими хотя бы
  один непробельный символ, без uniqueItems. Добавить в `tests/cli/test_runner.py` тест
  `test_search_schema_requires_queries` с `self.assertTrue(validator.is_valid({"queries":["x","x"]}))` и
  `self.assertFalse(validator.is_valid({"query":"x"}))`. Сверить описание limit и `x-commands.search` с X-1.
  Обновить справку, README и навык примерами `{"queries":["retry"]}` и
  `{"queries":["retry policy","PublishEvent"],"limit":10}`, объяснить фильтры, отсутствие квот, частичный
  отказ и чтение ссылок. Сохранить синтаксис команды агента `/search`.
- [x] Запустить `cargo test --locked --offline search` и
  `for suite in tests/cli tests/performance tests/target_corpus; do python3.12 -B -m unittest discover -s "$suite" -p 'test_*.py' -q || break; done`
  из подготовленной среды. Ожидать три успешных набора, перечислить пропуски. Мутации — удалить дедупликацию,
  вернуть ранний K, заменить исходную строку обрезанной. Коммит
  `git commit -m "Accept independent search queries and fuse their complete rankings"`.

Проверено в `af6ef46b` и `aa404c2d`. Обновлены также проверка релизного бинарника и выбор формата
для каждой стороны сравнительного стенда.

### Task 4: Ограниченный параллелизм HTTP

**Files:** `Cargo.toml`, `Cargo.lock`, `src/lib.rs`,
`src/service/{embedding,embedding_test,search,search_test,mod}.rs`, `tests/embedding_service.rs`,
`docs/zkit/letopis/decisions.md`.

**Interfaces:** API группы из задачи 2. Приватная `const QUERY_PARALLELISM: usize = 2` в `embedding.rs`,
`Embedder::get_query_parallelism(&self) -> NonZeroUsize` для размера группы в поиске, значение по умолчанию в
тестовых реализациях 1. Владелец пула — `EmbeddingService`. Сервис поиска вызывает `chunks(parallelism.get())`
на отсортированных строках. Группа возвращает один исход на каждую строку в том же порядке.

- [x] Добавить `two_requests_overlap_and_keep_input_order` в `embedding_test.rs`. Первая задача ждёт сигнала
  второй с таймаутом, вторая отвечает первой. Проверить `assert_eq!(peak, 2)`,
  `assert_eq!(vectors, [vec![1.0,0.0], vec![0.0,1.0]])`. Для пяти строк через `SearchService` проверить
  `assert_eq!(calls, 5)`, `assert!(peak <= 2)`. Запустить
  `cargo test --locked --offline --lib two_requests_overlap_and_keep_input_order`, ожидать провал
  последовательной реализации без зависания.
- [x] Закрепить согласованную зависимость в Cargo.toml, выполнить `cargo check --offline` для обновления lock,
  при отсутствии пакетов подготовить через `cargo fetch`, затем `cargo fetch --locked` и
  `cargo tree --locked --offline -i futures`. Проверить только необходимое изменение графа зависимостей.
  Записать уточнение D-96 о локальном исполнителе без Tokio.
- [x] В `EmbeddingService` использовать `Arc<P>` для `P: EmbeddingProvider + Send + Sync + 'static`,
  `Arc<dyn Clock + Send + Sync>` для часов и ленивый `Option<ThreadPool>`. Передавать часы через
  `Arc::new(SystemClock::new())` из обеих точек сборки в `lib.rs`. Сделать только задействованные фикстуры
  часов и провайдера потокобезопасными, заменить их `Rc<RefCell<_>>` на `Arc<Mutex<_>>`, счётчик на
  `AtomicUsize`. Базы остаются в `Rc`.
- [x] В `embedding.rs` выделить приватный `QueryInference<P>` с разделяемыми провайдером и часами.
  Использовать его
  `compute_query(&self, request: QueryEmbeddingRequest<'_>) -> EmbeddingResult<Result<Vec<f32>, QueryError>>`
  в прямом и параллельном путях. Внешняя ошибка означает отказ инфраструктуры, внутренняя — безопасный сбой
  провайдера. Сохранить одну реализацию валидации вектора с drain. Для работы потока захватить только
  провайдера, часы, собственный текст, конфигурацию и размерность. Проверить `Send + 'static` компилятором. Не
  дублировать проверку ответа или HTTP-протокол. Для одной строки вызывать напрямую. Без готовой модели не
  создавать пул.
- [x] Для группы из нескольких строк создать пул один раз через `ThreadPoolBuilder::pool_size` и `create`.
  Размер пула равен минимуму из P и числа доступных запросов. Сначала запустить все `spawn_with_handle`, затем `block_on(join_all(handles))`. При ошибке запуска дождаться
  уже запущенных без повторной отправки. Проверить identity до и после группы. При смене отбросить всю эту
  группу и больше не обращаться к старой модели. Отдельные ошибки провайдера классифицировать в порядке строк.
  Проверить время и безопасное сообщение последнего сбоя в каноническом порядке. Порядок прихода HTTP
  не фиксирован. Проверять соответствие запросов входным строкам без зависимости от сетевого порядка.
- [x] Проверить `cargo test --locked --offline --lib service::embedding` и
  `cargo test --locked --offline --test embedding_service --test search_filter_fallback`. Ожидать успех.
  Мутации — ожидать каждую задачу сразу, поменять ответы местами, убрать повторную проверку identity. Коммит
  `git commit -m "Run query embeddings on a bounded futures thread pool"`.

Проверено в `e9815371`. Приватный `compute_query` принимает запрос по ссылке.

### Task 5: Согласованность, отказы и отмена

**Files:**
`tests/{search_consistency,search_filter_fallback,search_filters,search_contention,cli_cancellation}.rs`,
`tests/support/embedding.rs`, `src/service/search_test.rs`, `docs/zkit/letopis/{decisions,mechanics}.md`,
`docs/zkit/letopis/contracts/{I-8-read-view,I-11-diagnostics,X-2-embeddings}.md`.

**Interfaces:** Использовать настоящий CLI, `wire_searcher`, `ResponseBarrier` и `HttpFixture`. Для
конкуренции добавить `HttpFixture::start_by_text(replies_by_text: BTreeMap<String, FixtureReply>) -> Self`.
Ответ выбирать по телу запроса. Обслуживать одновременные соединения, ограничить ожидание, освобождать все
барьеры и присоединять потоки при завершении. Не менять порядок старого `start_sequence`.

- [x] В `search_consistency.rs` добавить `publication_between_groups_keeps_one_revision`. Для трёх строк при
  P=2 удержать третий HTTP-ответ, опубликовать новые координаты и новый вектор из другого writer. Проверить
  `assert!(links.iter().all(|link| link.revision == old_revision))`, старые ID и строки для всех каналов,
  новую публикацию в следующем вызове и `assert_can_checkpoint(&repo)`. Повторить со сменой модели во время
  второй группы, проверить сохранение первой группы, FTS для остатка и неизменность новой диагностики.
- [x] В `search_filter_fallback.rs` добавить `mixed_group_retains_success_and_reports_failure`. На четырёх
  строках поменять очередность отказа и успеха, проверить
  `assert_eq!(get_query_problems(&status), [expected_query_problem()])`,
  `assert!(response.get("warnings").is_none())` при штатном drain, наличие FTS провалившейся строки и
  уникального семантического ID успешной. Повторить полный отказ, отключение, новую успешную серию, отсутствие
  токенов. Проверить, что тексты и секреты отсутствуют в ошибках.
- [x] В `search_filters.rs` проверить составное ограничение на одной привязке для разных каналов. В
  `search_test.rs` имитировать смену флагов при повторном обращении к одному ID, проверить
  `assert_eq!(observations, 1)` и совпадение флагов со значением, допущенным фильтром. В `cli_cancellation.rs`
  отправить SIGINT при двух зависших HTTP-вызовах из трёх. Проверить штатный единственный ответ отмены,
  `assert_eq!(requests.len(), 2)`, отсутствие третьего вызова и возможность дальнейшей публикации.
- [x] До добавления конкурентной фикстуры запустить
  `cargo test --locked --offline --test search_consistency publication_between_groups`, проверить ожидаемый
  провал. Реализовать фикстуру, устранить обнаруженные нарушения в владельцах задач 1–4. Выполнить
  `cargo test --locked --offline --test search_consistency --test search_filters --test search_filter_fallback --test search_contention --test cli_cancellation`.
  Мутация — переоткрыть чтение между группами. Проверить, что тест видит подмену снимка.
- [x] Зафиксировать замену ограничения D-108 и уточнения D-109, MC-6, I-8, I-11 и X-2. Сохранить исторические
  результаты. Проверить соответствие README, схемы и help. Коммит
  `git commit -m "Verify multi-query isolation, provider failures and cancellation"`.

Проверено в `8a840930` и `b2ab196d`. При фильтре свежести проверяем новые ID по порядку идентификаторов
внутри канала для повторного использования разбора Markdown. Ранги определяет исходный порядок SQL.
Состав выдачи и число отдельных чтений проверены независимо.

### Task 6: Измерения на 10k и 100k

**Files:** Создать `tests/performance/multi_query_search.py`, `tests/performance/test_multi_query_search.py`,
`docs/zkit/letopis/checks/issue-123/{method.md,report.md,manifest.json,summary.csv}`. Использовать
`tests/performance/{measure,search_corpus}.py`, [методику #100](../../zkit/letopis/checks/issue-100/method.md)
и [набор уточнений](../../zkit/letopis/checks/issue-123-rrf/focused.json). Результаты эксперимента с формулами
оставить неизменными.

**Interfaces:** `merge_round_robin(rankings: list[list[str]], limit: int) -> list[str]`,
`recall_at_k(ranked_ids: list[str], gold_ids: set[str], limit: int) -> float`,
`measure_process(argv, repository, data, options)` из существующего модуля. Новый сценарий принимает `--work`
с подготовленными копиями корпусов и бинарниками и `--output` с новым каталогом результатов.

- [x] Добавить `test_round_robin_applies_one_limit` с
  `self.assertEqual(merge_round_robin([["a","b"],["a","c"]], 2), ["a","b"])`, `test_recall_uses_unique_gold` с
  `self.assertEqual(recall_at_k(["b","a"], {"a","b"}, 1), 0.5)`. Зафиксировать отказ принимать неуспешный CLI,
  незаметный переход на FTS, повтор ID, несоответствие revision и усечённый вывод. Запустить
  `python3.12 -B -m unittest discover -s tests/performance -p test_multi_query_search.py`, ожидать отсутствие
  реализации.
- [x] Реализовать сценарий с обходом по позициям, затем по спискам, пропуская дубли. Для v0.6.0 передавать
  `query`, для новой версии `queries`. Сравнить старую и новую одиночную строку, отдельные вызовы новой версии
  с объединением и составной вызов. В диагностическом прогоне сохранить полные списки ID из SQLite до RRF.
  Независимо вычислить сумму и максимум по этим каналам, поочерёдную выдачу по готовым спискам. Проверить
  совпадение ID с независимым эталоном при совпадающих входных каналах. Повторить тесты до успеха, мутация —
  обрезать до удаления дублей.
- [x] Подготовить новый `work=$(mktemp -d "$PWD/.artifacts/issue-123.XXXXXX")` после `mkdir -p .artifacts`. В
  отдельных выгрузках `git archive` собрать `cargo build --release --locked --offline --bin letopis` для
  `f877e798` и текущего HEAD. Сохранить бинарники как `$work/baseline` и `$work/current`. В отдельных копиях
  для замеров менять только `QUERY_PARALLELISM` на 1, 4, 3, 10, именовать сборки `p1`, `p4`, `p3`, `p10`. P=1
  вызывает прямой путь. Записать хеши, diff экспериментальных копий, модель, систему, версии и вопросы до
  запуска.
- [x] Подготовить `$work/10000` и `$work/100000` по методике #100 на копиях баз. Проверить числа знаний и
  векторов, отсутствие незавершённых записей и модель. При несовпадении хешей проверить содержимое либо заново
  создать базы через `search_corpus.py`. Не использовать рабочую `.letopis` для измерений.
- [x] Выполнить
  `python3.12 -B tests/performance/multi_query_search.py --work "$work" --output "$work/results"`. На обоих
  размерах K=5,100 и Q=1,3,10, FTS и hybrid, прогрев и чередование версий. Для Q=1 взять исходный вопрос, Q=3
  — его две подсказки, Q=10 — десять последовательных разных вопросов по кругу из #100. Повторить с частыми
  терминами и дублями. На 100k отдельно измерить `needs_recheck`. Сравнить P=1,2,4,Q при Q=3,10 с управляемой
  задержкой и с Ollama. Проверить одинаковую выдачу при фиксированных ответах. Для малой серии указывать число
  запусков, p95 только от 100 успешных наблюдений.
- [x] Отдельно в инструментированной копии измерить интервал `with_read_tx`, число фактических HTTP, строк
  каналов, уникальных ID и наблюдений. Не включать этот прогон в статистику обычного CLI. Отчёт содержит
  Recall@1/5/10/100, пропуски и регрессии, p50/p95, CPU, peak RSS, дельты. Для отдельных запусков время
  суммировать, RSS брать максимальный. Зафиксировать эффект и выбор P, перепроверить итоговый бинарник при
  изменении P. Не вводить порог скорости или иные веса по результатам эксперимента.
- [x] Сверить ссылки, хеши, пересчёт таблиц и ограничения сравнения. Проверить, что в коммит не попали
  базы, секреты и временные сборки. Коммит
  `git commit -m "Measure exact multi-query search and document acceptance results"`.

Первый прогон и проверка 15 746 процессов завершены в `04e79171`. Отдельный длинный запрос выявил
рост пикового RSS, поэтому перед финальной приёмкой добавлена следующая проверка.

### Task 7: Ограничить запас памяти при росте векторного списка и перепроверить результат

**Files:** `src/storage/vector.rs`, `tests/storage_vectors.rs`, при необходимости `src/storage/vector_test.rs`.
Дополнить `docs/zkit/letopis/checks/issue-123/` итоговыми результатами, сохранив отдельно первый прогон.

**Interfaces:** Оставить `vector_index_get_by_vector(connection: &Connection, bytes: &[u8], count: i64) -> StorageResult<Vec<VectorMatch>>`.
Число ключей vec1 задаёт нативный K и служит только оценкой размера вектора Rust. Число знаний
может быть меньше из-за старых векторов или больше из-за общих хешей. Все совпадения обязательны.

- [x] Зафиксировать базу на копии корпуса 100k. При K=5 один замер RSS для 10 и 80 уникальных строк дал
  151,2 и 470,1 МиБ. Отдельная проверка в изолированной копии дала 95,1 и 112,3 МиБ при способе ниже.
  Сохранить измерения и сверить ID до и после. Не считать число байтов переносимым условием теста.
- [x] В `tests/storage_vectors.rs` проверить `nearest_keeps_sparse_and_shared_vector_matches` на редком
  соединении с лишними ключами и на одном хеше с несколькими знаниями. Включить пустой результат и
  проверку порядка, например `assert_eq!(ids, ["a.md", "b.md", "c.md"])` для трёх связанных строк.
  На старом коде корректность должна сохраниться. Красный контроль — измеренный рост RSS и мутация
  с отсечением по числу ключей, которая обязана сломать тест для общего вектора.
- [x] В `src/storage/vector.rs` накапливать результаты декодирования в одном Vec. Подсказка для
  `try_reserve_exact` — количество ключей. Использовать её однократно при обработке строки после
  `count / 2` накопленных результатов. Резервировать только разницу до count. Не выделять под произвольное
  число осиротевших ключей до подтверждения плотности. Сохранить типизированные ошибки, проверку метрик,
  порядок и строки сверх оценки. Не менять SQL, сигнатуры, CLI и правила оценки.
- [x] Выполнить `cargo test --locked --offline --test storage_vectors --test knowledge_search`, мутацию,
  повторить проверки и `make check`. Нужны все успешные тесты после восстановления. Коммит
  `git commit -m "Bound vector result allocation growth for repeated search channels"`.
- [x] На итоговой ревизии повторить матрицу задачи 6 в новом каталоге и сверить все ранги с предыдущим
  прогоном. Проверить память длинного запроса и повторов, сравнить время, CPU и RSS, зафиксировать
  перемены и ограничения, включая процесс модели за пределами CLI. Объяснить в методике, что при
  изменении расчёта эталона нужны новый каталог либо повторный расчёт по полным спискам. Не смешивать
  результаты разных бинарников. Коммит `git commit -m "Verify final search memory and ranking measurements"`.

Проверено в `eef28bdf` и `2d009615`. В [итоговом отчёте](../../zkit/letopis/checks/issue-123/final-report.md)
приведены в том числе парные замеры длинных запросов и проверка эквивалентности всех 15 746 ответов.

### Task 8: Проверка базы знаний в составе итоговой приёмки

**Files:** `letopis/architecture/{cli-observation,component-boundaries,embedding-execution,filesystem-locking,git-snapshots,markdown-projection,search-pipeline,storage}.md`,
`letopis/development/{performance-bottlenecks,repository-conventions}.md` по результатам diff и check.

**Interfaces:** Итоговый CLI из задач 1–7, опубликованные в ветке исходники и отчёт задачи 6.
Правила описаны в [навыке Letopis](../../../skills/letopis/SKILL.md) и X-1. Использовать текущий протокол.

- [x] Собрать текущий CLI через `cargo build --release --locked --offline --bin letopis`. Выполнить
  `printf '%s\n' '{}' | target/release/letopis diff` и аналогично `check`. Проверить `ok`, каждую затронутую
  привязку и `result.problems`. Обновить затронутые утверждения о текущем поиске в
  `letopis/architecture/search-pipeline.md` и других найденных файлах по правилам репозитория, повторить обе
  проверки. Сверить реальные зависимости слоёв, отсутствие SQL в сервисе и освобождение чтения.
- [x] Сохранить `created_at`, ID, входящие связи и привязку исторических измерений к их собственной ревизии.
  Сверить утверждения и адреса строк с фактическим кодом, включая источники без изменения байтов, когда
  они описывают старую семантику. Использовать `git rev-parse 'HEAD^{tree}'` только после побайтовой
  проверки всех привязок затронутого элемента через `git show`. Не переписывать исторические отчёты.
- [x] Повторить `diff`, `check`, `search` с несколькими строками, проверить снимок через `inspect` и
  адреса ссылок. Требуются пустые `result.problems` и `result.elements` у diff и пустые
  `result.problems` у check. Коммит `git commit -m "Refresh verified search knowledge and source bindings"`.

Проверено в `e74f0edd`. Сверены 126 привязок и 234 ссылки, для 106 адресов сопоставлены хеши
в одном снимке inspect. После коммита diff и check не нашли проблем.

## Итоговая проверка ветки

- [x] На итоговом дереве выполнить `make verify` до `ok`, повторить Python-наборы задачи 3. Проверить тестовую
  схему X-1, `letopis search --help` и разобрать её пример построенным CLI. Выполнить
  `python3 -B tests/storage/run.py --platform host --evidence "$work/storage-host"` и
  `python3 -B tests/storage/run.py --platform linux --evidence "$work/storage-linux"` в поддерживаемом
  окружении. Для каждого нужен успешный выход и свежий отчёт. Отдельно зафиксировать недоступные проверки.
- [x] Проверить ссылки и сохранённые результаты. Выполнить `git diff --check main...HEAD` и
  `git status --short --branch`. В итогах отдельно указать корректность, качество, затраты и пропуски.
  Реализация касается только `queries` из #123.

### Результаты 27 декабря 2026 года

- Продукт `eef28bdf`, отчёт `2d009615`, проверенные знания `e74f0edd`. После сборки
  изменились только документы. Содержимое исходников, зависимостей и тестов сверено по SHA-256.
- На macOS ARM64 и в Docker Linux ARM64 прошли оба прогона `tests/storage/run.py`.
  Каждый включает `make verify V=1`, строгий Rustdoc, отладочные и release-тесты, проверку схемы,
  настоящий таймаут HTTP в 60 секунд, нативные команды и проверку скопированного бинарника.
  По сумме результатов тестовых процессов на macOS прошло 1 388 и 1 378 проверок соответственно,
  на Linux — 1 374 и 1 363. В каждом профиле 11 штатных пропусков, включая вспомогательные
  точки входа. Указанный тест таймаута и наблюдатель корпуса запускаются отдельно.
- На конечных бинарниках с зафиксированными сборкой и наблюдателем прошли 116 тестов
  производительности, 50 тестов корпуса и 27 тестов CLI без пропусков. Также прошли 9 тестов
  релизных скриптов, проверка бинарника `scripts/release.py smoke`, два теста контракта адресов,
  проверка 27 случаев конфигурации X-1 и пример из `search --help` с проверкой обеих схем.
- Дополнительный сквозной стенд CLI на macOS завершил 55 команд. Первую попытку прервал штатный
  предел 600 секунд на вложенный `make verify`. При повторном запуске только для этого шага задали
  3 600 секунд, как в стенде хранилища. Продуктовый таймаут и файлы стенда не изменяли для повтора.
- Это приёмка части #123, относящейся к `queries`. Поиск по путям отложен.
