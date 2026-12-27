# Правила проектирования Letopis

## Простой и элегантный код. KISS, DRY, YAGNI и SOLID {#simplicity}
<!-- letopis: {"created_at":1798402109,"source_snapshot":"53b9fa956a880169a7d45ce28d567e2ed679b10f"} -->

Код должен быть простым и элегантным. Читатель должен видеть основную
операцию, её ограничения и возможные ошибки, не восстанавливая поток
управления по цепочке обёрток. Это критерий ревью каждой правки.

- **KISS.** Выбирай самое простое решение, которое выполняет весь контракт.
  В `compute_vector` шаблон `let Ok([vector]) = … else` сразу выражает
  требование получить ровно один вектор. Проверки размерности и конечности
  компонент при этом сохраняются.
- **DRY.** Одно правило имеет одного владельца. `get_index_mode_by_args`
  распознаёт допустимые флаги и для разбора запроса, и для установки
  обработчика SIGINT. Два самостоятельных списка допустимых флагов могут
  разойтись. Похожая форма двух разных проверок ещё не повод их объединять.
- **YAGNI.** Вводи зависимость или настройку, когда её требует конкретный
  сценарий. Для проверки одного вектора достаточно явных условий. Иерархия
  настраиваемых валидаторов для гипотетических форматов усложнила бы этот код.

**Принцип наименьшего удивления.** Чтение и публикация Markdown не должны
запускать отправку документов провайдеру. Это отдельное действие `embed`.
Поиск может отправлять строки запроса. Обе границы видны в справке CLI.

**Контрпример.** `vectors[0]` короче, но паникует при пустом ответе и молча
игнорирует лишние векторы. При упрощении проверь оба случая.

**На ревью.** Какое требование выполняет каждый слой? Что сломается, если
его убрать? Проверь, что ошибочные входы по-прежнему дают типизированную ошибку.

[Разделение команд](../../src/commands.rs#L206-L225 "letopis:type=external;path=src/commands.rs#L206-L225")
[Правила проекта](../../AGENTS.md#L12-L13 "letopis:type=external;path=AGENTS.md#L12-L13")
[Проверка одного вектора](../../src/service/embedding.rs#L21-L42 "letopis:type=external;path=src/service/embedding.rs#L21-L42")
[Режим index и обработчик отмены](../../src/cli/input.rs#L130-L159 "letopis:type=external;path=src/cli/input.rs#L130-L159")
[Режим index при разборе команды](../../src/cli/input.rs#L178-L183 "letopis:type=external;path=src/cli/input.rs#L178-L183")
[Ответственность сервиса](design-rules.md#srp "letopis:type=related_to;path=letopis/design/design-rules.md#srp")
[Структура файла](design-rules.md#service-layout "letopis:type=related_to;path=letopis/design/design-rules.md#service-layout")

## Один файл реализации сервиса — одна структура с методами {#service-layout}
<!-- letopis: {"created_at":1798402109,"source_snapshot":"33e19295e367051f8e5e00eb7d99a9c2792e4787"} -->

В одном файле держи структуру сервиса, её методы и реализации трейтов.
Локальные функции оставляй рядом. В `service/utils.rs` выноси только
утилиты, которые используют несколько сервисов.

Передавай зависимости через конструктор и обращайся к ним через `self`.
У `EmbeddingDrainService` приватны и поля, и метод `reserve`. Тест в дочернем
модуле вызывает его напрямую.

**Пример.** `ConfigurationService` хранит `file_reader` и `provider`.
Метод `get_config` получает байты, разбирает конфигурацию и проверяет её.
Метод `get_config_bytes` использует файловую зависимость. Функция
`map_configuration_error_to_command_error` только преобразует ошибку.

```rust
let configuration =
    Configuration::parse(&bytes).map_err(map_configuration_error_to_command_error)?;
self.validate_configuration(&configuration)
    .map_err(map_configuration_error_to_command_error)?;
Ok(Some(configuration))
```

**Контрпример.** Отдельная структура `ConfigContext` с теми же двумя полями,
создаваемая ради передачи в `read_config(context)`, дублирует сервис.
Если операция требует только этих полей, оставь её методом сервиса.

**На ревью.** Проверь, у какой операции есть самостоятельная ответственность.
Контракты принадлежат `service/mod.rs`, общие типы — `service/types.rs`,
ошибки — `service/error.rs`. Тесты реализации лежат в соседнем `*_test.rs`.

[Закрытые зависимости](../../src/service/embedding_drain.rs#L16-L45 "letopis:type=external;path=src/service/embedding_drain.rs#L16-L45")
[Тест резерва](../../src/service/embedding_drain_test.rs "letopis:type=external;path=src/service/embedding_drain_test.rs")
[Раскладка сервисов](../../AGENTS.md#L20-L20 "letopis:type=external;path=AGENTS.md#L20-L20")
[Чтение конфигурации и преобразование ошибок](../../src/service/configuration.rs#L14-L72 "letopis:type=external;path=src/service/configuration.rs#L14-L72")
[Именование](../development/repository-conventions.md#naming "letopis:type=related_to;path=letopis/development/repository-conventions.md#naming")
[Компоненты](../architecture/component-boundaries.md#component-boundaries "letopis:type=related_to;path=letopis/architecture/component-boundaries.md#component-boundaries")

## SRP. Единственная ответственность — Single Responsibility Principle {#srp}
<!-- letopis: {"created_at":1798402109,"source_snapshot":"33e19295e367051f8e5e00eb7d99a9c2792e4787"} -->

Разделяй код по причинам изменения. Формат ответа модели, политика повторов
для документов и публикация поисковой ошибки меняются по разным причинам.

**Пример.** `EmbeddingService::compute_vector` получает и проверяет вектор.
`EmbeddingDrainService::process_work` резервирует попытку для документа
и сохраняет результат. `EmbeddingIndexService::publish_query_result`
обновляет диагностику поиска в транзакции для выбранной модели.

```rust
let vector = match self.inference.compute_vector(config, &text, dimensions) {
    Ok(vector) => vector,
    Err(error) => return self.finish_failure(config, &work.search_hash, &error),
};
```

**Контрпример.** Если `compute_vector` заодно сохраняет результат по
`search_hash`, для временного запроса придётся выдумать хеш документа
или добавить флаг `save`. Теперь политика хранения меняет код вычисления,
а фоновая индексация может принять результат запроса за вектор знания.

**На ревью.** Можно ли проверить ответ модели без SQLite? Можно ли поменять
число повторов для документов, не меняя вычисление вектора запроса?

[Получение вектора](../../src/service/embedding.rs#L6-L42 "letopis:type=external;path=src/service/embedding.rs#L6-L42")

[Работа с документом](../../src/service/embedding_drain.rs#L136-L170 "letopis:type=external;path=src/service/embedding_drain.rs#L136-L170")

[Публикация диагностики](../../src/service/embedding_index.rs#L351-L365 "letopis:type=external;path=src/service/embedding_index.rs#L351-L365")

[Временные векторы](../invariants/embeddings.md#transient "letopis:type=related_to;path=letopis/invariants/embeddings.md#transient")

[Границы интерфейсов](design-rules.md#isp "letopis:type=related_to;path=letopis/design/design-rules.md#isp")

## OCP. Открытость для расширения — Open/Closed Principle {#ocp}
<!-- letopis: {"created_at":1798402109,"source_snapshot":"f3a44471cf61f57a7d281f4b838e21c278d4e704"} -->

Дай изменяемой части отдельный контракт там, где уже есть несколько
вариантов. Новая реализация с теми же гарантиями не должна требовать
новых веток в стабильном алгоритме.

**Пример.** Обход разрешает стартовые вершины через `GraphRead`.
В тесте `GeneratedRead` возвращает вершины и страницы соседей из
подготовленных данных. Для подключения такого источника обходу не нужна
проверка типа хранилища.

```rust
let node = state
    .graph_read
    .nodes_get_by_uri(id)
    .map_err(map_error_to_traversal_graph_command_error)?
    .ok_or_else(build_traversal_start_not_found_error)?;
```

**Контрпример.** Ветка `if is_test_store` в обходе графа позволяет тесту
пройти по другому пути и пропустить ошибку рабочего алгоритма.
Новый способ чтения потребовал бы ещё одной ветки в этом же месте.

**На ревью.** Замени источник, сохранив порядок и границы страниц.
Если нужно менять обход, выясни, какого поведения не хватает контракту.
При изменении самого контракта обнови и потребителей.

[Получение начальных вершин](../../src/service/graph.rs#L63-L86 "letopis:type=external;path=src/service/graph.rs#L63-L86")

[Контракт чтения графа](../../src/service/mod.rs#L840-L869 "letopis:type=external;path=src/service/mod.rs#L840-L869")

[Тестовый источник соседей](../../src/service/graph_test.rs#L432-L451 "letopis:type=external;path=src/service/graph_test.rs#L432-L451")

[Подстановка реализаций](design-rules.md#lsp "letopis:type=related_to;path=letopis/design/design-rules.md#lsp")

## LSP. Принцип подстановки Лисков — Liskov Substitution Principle {#lsp}
<!-- letopis: {"created_at":1798402109,"source_snapshot":"f3a44471cf61f57a7d281f4b838e21c278d4e704"} -->

Любая реализация должна принимать допустимые входы своего интерфейса и
сохранять обещанные результаты, ошибки и побочные эффекты. Это относится
и к тестовым двойникам.

**Пример.** У `SourceReader` есть разные исходы. Неизвестный адрес даёт
`Ok(None)`. Отсутствующий локальный источник для известной привязки даёт
`SourceNotFound`. Сбой ввода-вывода даёт `Err`. В тесте
`propagate_private_source_failure` причина доступна внутри ошибки, а в
публичном тексте её нет.

```rust
let file = map_file_result_to_document_result(
    self.filesystem
        .file_get_by_path(Path::new(local.get_path().as_str())),
)?;
```

**Контрпример.** Если адаптер заменяет ошибку чтения на `Ok(None)`,
потребитель принимает отказ доступа за отсутствие адреса. Сигнатура
сохранилась, но вывод о состоянии знания стал ложным.

**На ревью.** Проверь рабочую реализацию и тестовый двойник на одних
и тех же входах. Сравни результат для отсутствующего адреса, отсутствующего файла,
отказа в доступе и HTTP-адреса. Для URL сетевого запроса быть не должно.

[Контракт наблюдения](../../src/service/mod.rs#L698-L717 "letopis:type=external;path=src/service/mod.rs#L698-L717")

[Разбор исходов](../../src/service/source.rs#L23-L65 "letopis:type=external;path=src/service/source.rs#L23-L65")

[Ошибка с закрытой причиной](../../src/service/source_test.rs#L163-L184 "letopis:type=external;path=src/service/source_test.rs#L163-L184")

[Адреса источников](../architecture/source-addresses.md "letopis:type=related_to;path=letopis/architecture/source-addresses.md")

## ISP. Разделение интерфейсов — Interface Segregation Principle {#isp}
<!-- letopis: {"created_at":1798402109,"source_snapshot":"53b9fa956a880169a7d45ce28d567e2ed679b10f"} -->

Потребителю нужен минимальный набор операций для его сценария. Один объект
может реализовать несколько узких интерфейсов.

**Пример.** `TraversalService` получает `EmbeddingReadiness` и вызывает
`prepare_model()`. Поиску дополнительно нужны запуск вычислений и обработка
результатов, поэтому `SearchEmbeddings` расширяет `EmbeddingReadiness`.
Оба потребителя обходятся без метода векторизации документов `drain()`.
Поисковой задаче `SearchReader` даёт только транзакцию чтения, ревизию
и два полных списка совпадений. Запись и обход графа ей недоступны.

```rust
pub(crate) trait EmbeddingReadiness {
    /// Resolves configuration and prepares the matching vector index before the read begins.
    fn prepare_model(&mut self) -> EmbeddingResult<ConfigState>;
}
```

**Контрпример.** Пока поиск зависел от общего `Embedder`, в тесте пришлось
[заглушить `drain()`](https://github.com/zdkadiev/letopis/blob/c26b6ab85dcd372758d18561d291255f02cea2ac/src/service/search_test.rs#L1597-L1629)
через `panic!("search cannot drain")`.
Это сигнал, что контракт заставляет клиента знать о чужой операции.
Сохранение публичного API библиотеки совместимо с узкими внутренними трейтами.

**На ревью.** Какие методы клиент действительно вызывает? Можно ли реализовать
его зависимость без заглушек, которые всегда паникуют?

[Чтение одной задачи](../../src/service/mod.rs#L1552-L1573 "letopis:type=external;path=src/service/mod.rs#L1552-L1573")
[Готовность модели и поиск](../../src/service/mod.rs#L1575-L1630 "letopis:type=external;path=src/service/mod.rs#L1575-L1630")

[Зависимость обхода](../../src/service/traversal.rs#L24-L27 "letopis:type=external;path=src/service/traversal.rs#L24-L27")

[Проверка готовности перед чтением](../../src/service/traversal.rs#L73-L83 "letopis:type=external;path=src/service/traversal.rs#L73-L83")

[Инверсия зависимостей](design-rules.md#dip "letopis:type=related_to;path=letopis/design/design-rules.md#dip")

## DIP. Инверсия зависимостей — Dependency Inversion Principle {#dip}
<!-- letopis: {"created_at":1798402109,"source_snapshot":"33e19295e367051f8e5e00eb7d99a9c2792e4787"} -->

Прикладной слой формулирует нужные операции. Конкретную технологию
подбирает корень композиции в `src/lib.rs`.

**Пример.** `ConfigurationService` получает `&dyn FileReader` и
`&dyn EmbeddingProvider`. Сервис проверяет конфигурацию через
`self.provider.config_validate(config)`. В `with_configuration_service`
корень композиции открывает локальную файловую систему и строит провайдера.

```rust
fn validate_configuration(&self, configuration: &Configuration) -> EmbeddingResult<()> {
    let Some(config) = configuration.get_embedding_config() else {
        return Ok(());
    };
    self.provider.config_validate(config)
}
```

**Контрпример.** Вызов `HttpProviders::new(...)` внутри `get_config`
привязывает чтение настроек к конкретному HTTP-клиенту и способу получения
ключа. Для теста разбора файла тогда придётся учитывать настройку клиента.

**На ревью.** Можно ли подставить другой провайдер в точке сборки, сохранив
правила проверки конфигурации? Проверь импорты и место создания зависимостей.

[Контракт провайдера](../../src/service/mod.rs#L1402-L1437 "letopis:type=external;path=src/service/mod.rs#L1402-L1437")

[Зависимости и проверка](../../src/service/configuration.rs#L14-L59 "letopis:type=external;path=src/service/configuration.rs#L14-L59")

[Сборка зависимостей](../../src/lib.rs#L168-L181 "letopis:type=external;path=src/lib.rs#L168-L181")

[Передача вызова провайдеру](../architecture/embedding-execution.md#providers "letopis:type=related_to;path=letopis/architecture/embedding-execution.md#providers")
