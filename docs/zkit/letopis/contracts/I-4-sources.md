# I-4 / I-7 — адресованные источники
> x-boundary: I-4 · x-direction: internal · x-status: draft
> x-serves: FR-17, FR-18, FR-19, FR-20, FR-23, FR-24 · x-limits: []

## Реализованная граница TK-20 — 2026-10-25

[Исходная спецификация TK-20](../../../superpowers/specs/2026-10-25-tk-20-source-identity-design.md)
описывает наблюдение за адресованным источником. Действующий вызов
[`SourceReader::get_source_by_uri(&self, uri: &SourceUri)`](../../../../src/service/mod.rs#L701-L718)
возвращает `DocumentResult<Option<SourceObservation>>`.
`SourceService` использует переданный при создании `CacheDatabase` и присоединяется
к совместимой транзакции или открывает собственное чтение. Внутри этой области
`StorageReader` возвращает метаданные узла. Чтение источника не обновляет граф.
Отсутствующий source или knowledge по этому адресу даёт `None` до I/O.
Локальный source наблюдается через confined FileSystem: точные bytes файла либо
включительного диапазона, без UTF-8/EOL преобразования. Результат содержит только
метаданные и `Available` либо `SourceNotFound`; недоступный файл/полный диапазон
имеет `hash=None`, unsafe/I/O/storage failures остаются типизированной ошибкой.

HTTP/HTTPS — непрозрачный исходный адрес с query/fragment: `hash=None`, `lines=None`,
`Unfetched`, без filesystem/network I/O. Это неизвестные bytes, не утверждение 404.
`SourceNotFound` — типизированная причина для будущих CLI consumers; новых публичных
полей/flags TK-20 не добавляет. Live bytes наблюдаются заново при следующем чтении,
а принадлежность и `created_at` берутся из pinned view. Source text не возвращается
и не хранится. Старые кэши требуют [явной пересборки](../../../development.md#tk-20-явная-пересборка-кэша-при-обновлении).

Локальный адрес отклоняется, если после нормализации `.`/`..` и слешей путь
начинается с `http:` или `https:` без учёта регистра: например `./https:notes`,
`dir/../HTTP:notes`, `./https://Host/a`, в том числе с диапазоном строк. Такой
адрес не превращается в URL: его сохранённый ID иначе менял бы классификацию
при повторном чтении. Принятый ID повторно разбирается с тем же адресом и типом.
Корневой файл с таким префиксом нужно переименовать или поместить в однозначный
каталог (`docs/https:notes`). Грамматика RepoPath/KnowledgeId и исходное написание
настоящих абсолютных HTTP/HTTPS URL не меняются. Неверная external-ссылка следует
обычной политике invalid-file: прежняя валидная проекция сохраняется, а в свежий
кэш некорректный source/edge не попадает; исправление ссылки не требует пересборки.

## Реализованная граница TK-21 — 2026-10-25

[Утверждённая спецификация](../../../superpowers/specs/2026-10-25-tk-21-provenance-design.md)
и [отчёт проверки](../checks/TK-21/report.md) уточняют исторический Layout ниже.
В `service/mod.rs` объявлены `SourceProvenance` и `BasisRetainer`; конкретный
`ProvenanceService<G,F>` находится в `service/provenance.rs`.

```rust
SourceProvenance::observe_sources(ProvenanceRequest {
    source_snapshot: Option<&TreeOid>, sources: &BTreeSet<SourceUri>,
}) -> DocumentResult<ProvenanceObservation>
SourceProvenance::compare_revision(SourceRevisionRequest {
    source_snapshot: Option<&TreeOid>, source: &SourceUri, revision: &TreeOid,
}) -> Result<SourceRevisionComparison, SnapshotError>
BasisRetainer::retain_snapshots(&BTreeSet<TreeOid>) -> DocumentResult<()>
```

`ProvenanceObservation` содержит только `BTreeSet<SearchFlag>` и
`BTreeSet<ProvenanceIssue>`. Caller передаёт snapshot и source targets одного
pinned view. Наблюдение не открывает Storage, не refresh/pin/write и не возвращает
bytes. Check и Search используют тот же read view для metadata, bindings и
ранжирования; live bytes читаются отдельно и не имеют межфайловой атомарности.

Refresher под существующим index.lock проверяет/закрепляет каждый доступный
эффективный basis до SQL write transaction, включая last-valid metadata и ранее
отсутствовавший tree при неизменном Markdown. Git I/O/corruption/pin failure
прерывают публикацию, отсутствующий/невалидный root остаётся диагностикой.
Корректный ref может остаться после SQL rollback. Markdown не изменяется.
Сохранённое поле snapshot удерживает прежнее основание при edit; удалённое поле
означает отсутствие основания, которое пересборка кэша не восстанавливает из истории.

Точные bytes всего файла или включительного диапазона сравниваются без
UTF-8/EOL нормализации. Отличие — `source_changed`, отсутствующий полный адрес
в current или basis — `source_not_found`. Неизвестный basis — `source_changed`
как причина перепроверки, с `missing_source_snapshot` либо
`source_snapshot_unavailable` в check; независимые причины не теряются.
В `check` и `status` конечная запись неподходящего типа в рабочем дереве или
основании даёт одну находку `not_regular_file` на пару знания и привязки.
Поля `details.path`, `element_id` и `target` определяют владельца и полный адрес.
Тип определяется без перехода по ссылкам, включая висячие. Отсутствующий файл
или неполный диапазон обычного файла даёт `source_not_found`.

Для `diff` отбор локальных привязок выполняется по путям источников и ID текущих
знаний после обновления корпуса. Сравнение полных версий файла сохраняет
исходные байты строк; попадание в привязку проверяется по изменённым строкам
каждой доступной стороны. Полные равные адресованные срезы пропускаются.
Неопределённый результат сохраняет состояния обеих сторон в диагностике.
[Публичный контракт сравнения](X-1-cli.md#сравнение-привязанных-источников)

Check добавляет `source_not_found` по owner path/element_id/target, сортирует и
дедуплицирует findings. Search объединяет эти flags с `stale`, сохраняя ровно
`element_id/path/lines/revision/flags`; знание остаётся находимым при ошибке источника.
HTTP/HTTPS остаются `Unfetched`, без ложного 404 и без локального/сетевого чтения.

`compare_revision` сравнивает одну и ту же пару source+revision с basis данного
знания: Equal/Different/SourceNotFound/BasisUnavailable/Unfetched. Явно запрошенный
root проверяется первым: missing — NotFound, wrong type/format — InvalidRequest,
corruption — InternalError. Разные trees с равными адресованными bytes равны.
На момент TK-21 JSON search filters оставались TK-22, source в CLI inspect — TK-24;
расширение search реализовано ниже в TK-22. Нет новой schema/history/cache/процесса/runtime.

## Реализованная граница TK-22 — 2026-10-25

[Проверка filters](../checks/TK-22/report.md) подтверждает новый read-only метод
`SourceProvenance::validate_revisions(&BTreeSet<TreeOid>) -> Result<(), SnapshotError>`.
Search проверяет все нормализованные requested trees после refresh и до configuration,
inference и candidate-dependent exits, в том числе при отсутствии токенов в строках или при пустом корпусе.
`SearchFilters` передаёт `RecheckFilter::{Any,Required,NotRequired}` и ordered sets
точных SourceUri/TreeOid. Поля сочетаются AND, значения списка OR; пустой список
не ограничивает. Source и revision совпадают в одной текущей pinned binding;
каждое знание сравнивается со своим basis. Whole-file и range — разные identities.
Remote URL не загружается и не доказывает равенство bytes. Наблюдение flags выполняется
один раз и сохраняется в returned link; отсутствие flags не удостоверяет истинность.
По состоянию на TK-22 оставались отдельные задачи TK-24 для `inspect` и TK-28 для `status`.

## Реализованная граница issue #108 — 2026-11-10

[Согласованная спецификация #108](../../../superpowers/specs/2026-11-10-issue-108-historical-provenance-design.md)
уточняет `SourceProvenance::observe_sources_batch`: в пределах одного принятого
плана первое успешно прочитанное и проверенное содержимое группы
`(TreeOid, RepoPath)` задаёт исторические результаты всех её запланированных
адресов источников. Это относится и к batch из одного запроса с несколькими диапазонами;
отдельный `observe_sources` сохраняет прежнее последовательное чтение адресов.
Разные trees и пути остаются разными группами. Каждый уникальный
валидный адрес источника хешируется SHA-256 по точным bytes, без UTF-8/EOL нормализации;
буфер blob освобождается после подготовки группы, до live capture.

Планирование не выполняет I/O. Группа читается при первом востребованном адресе;
будущие root/path не читаются заранее. Запросы и источники сохраняют прежний
порядок; каждая локальная привязка отдельно захватывает свежие live bytes после
исторического результата и до следующей привязки. Ошибка будущей группы не
опережает ошибку текущего live capture. Флаги и typed failure/absence semantics
на стабильных объектах не меняются; HTTP/HTTPS остаются `Unfetched`.

Повреждение, исчезновение или изменение Git policy после успешного чтения группы
может остаться незамеченным при выдаче подготовленного результата. Следующее
фактическое Git-чтение проверяет объект и policy заново; следующий batch и
singleton `observe_sources` не наследуют исторические результаты. Отсутствие
файла не подготавливает группу; прежний точный результат `None` сохраняет
приоритет при последующем восстановлении файла. Недоступные roots перепроверяются.

План принимается целиком до I/O: не более 4096 уникальных roots и точных
исторических результатов суммарно и 1 MiB адресных строк. Превышение любого
бюджета или переполнение счётчика включает прежний последовательный fallback
для всего вызова, без отклонения или усечения допустимого входа. Повторное
использование и его приватное состояние принадлежат provenance service;
Git владеет разрешением пути и проверкой каждого фактического чтения.
`compare_revision`, raw reader, strong pin и полные closure audits не меняются;
полный `check` и `index --full` по-прежнему проверяют все необходимые descendants
до SQL publication. Нет межвызовного кеша, новых refs, schema или правок авторского
basis/Markdown/HEAD/реального index. Это уточнение не переписывает историческую
спецификацию #65 и receipts их captured revisions.

## Layout

Следующий Layout сохраняет исторические имена и более широкий целевой контракт;
это не дополнительные существующие Rust APIs и не доказательство готовности filters.

```text
SourceAddress { uri: NormalizedUri, lines: Option<InclusiveLines> }
SourceObservation { address: SourceAddress, hash: Option<Sha256> }
BasisInput { knowledge: KnowledgeId, source_snapshot: TreeOid,
  sources: Set<SourceAddress>, current: WorkingCopy }
validate_basis(input: BasisInput) -> Result<(), DomainError>      // I-4
observe(knowledge: NodeMetadata, indexed: IndexReadView,
  current: WorkingCopy, filters: X1Filters)
  -> Result<{flags: Set<X1Flag>, matches: bool}, DomainError>     // I-7
```

WorkingCopy — текущие файлы рабочей копии, прочитанные в этом вызове; основания читаются Git-объектами по source_snapshot. CanonicalSnapshot (I-12) используется только inspect ([D-95](../decisions.md#D-95)).

InclusiveLines: start/end целые, 1≤start≤end, обе включительны. Без диапазона читаются bytes всего файла. Validate_basis не отказывает индексации [D-93](../decisions.md#D-93): он сравнивает bytes по всем связям знания в одном основании; несовпадение даёт флаг source_changed, недоступный tree или диапазон — диагностику file:<путь знания> и флаг перепроверки. Для явно запрошенной revision неверный тип OID — invalid_request, отсутствующий существующий по форме объект — not_found; повреждение Git — internal_error, не маскируется.

Observe не подтверждает знание и не пишет новый source_snapshot. Flags из существующего X-1, совпадение source+revision проверяется на одной привязке; исторический hash вычисляется из Git, не берётся из текущего source hash. Без обнаруженной причины flags пуст; это не проверка истинности. Чтение одинакового path внутри вызова можно разделить временным владением, постоянного source cache нет. Веб-загрузчик в порт не входит.

Вход-пример: source_snapshot=S1, source=src/a.rs#L2-L5; current — рабочая копия. Равные адресованные bytes дают matches=true для фильтра S1 даже при другом commit, неравные — source_changed. Исчезнувший диапазон даёт source_not_found и сохранение знания; новая ссылка на него индексируется с этим флагом и диагностикой. Выход только метаданные/состояние, не исходный текст.

При индексации validate_basis передаёт каждый найденный в метаданных source_snapshot Git-порту для pin в существующем refs namespace ([D-93](../decisions.md#D-93)); отсутствующий tree — диагностика и признак перепроверки, не отказ. Ссылочная достижимость basis обязательна независимо от совпадения bytes.

## Timing and limits

Synchronous in-process call; no independent deadline or quota. The injected cache owner joins a compatible scope or starts a pinned read. Computing embeddings never runs inside the write unit. Resource limits remain those of mechanics and resource-math.

## Errors

Storage/Git failures propagate as Result error using the existing X-1 code/message/details; no successful result is fabricated after I/O failure. Caller releases its read view or rolls back the write unit.
