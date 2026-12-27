# Инварианты embeddings

## Вектор запроса не расходует попытки документа {#transient}
<!-- letopis: {"created_at":1798402109,"source_snapshot":"53b9fa956a880169a7d45ce28d567e2ed679b10f"} -->

На одну уникальную строку с токенами при доступной модели выполняется
одна попытка вычисления. Её вектор существует только в текущем поиске.
Для запроса нельзя резервировать попытку документа или сохранять его
вектор в индексе знаний. Диагностика модели хранится отдельно.

**Пример.** Тест `query_failure_is_single_attempt_without_document_reservation_or_vector`
задаёт три повтора для документов. После ошибки запроса сервер получил
ровно один вызов, а у документа нет сохранённого вектора и записи о попытке.
При успешном одиночном запросе старая ошибка очищается без записи вектора.

**Контрпример.** Отправка запроса через механизм повторов `drain`
увеличивает задержку и расходует бюджет фоновой обработки. Проверяй
число HTTP-вызовов и состояние хранилища, даже если итоговая выдача верна.

[Только строки запроса при наличии работы для embed](../../tests/cli_reading.rs#L168-L202 "letopis:type=external;path=tests/cli_reading.rs#L168-L202")

[Успех и отказ при запросе](../../tests/embedding_service.rs#L667-L723 "letopis:type=external;path=tests/embedding_service.rs#L667-L723")

[Разделение ответственности](../design/design-rules.md#srp "letopis:type=related_to;path=letopis/design/design-rules.md#srp")

[Векторизация документов](embeddings.md#drain "letopis:type=related_to;path=letopis/invariants/embeddings.md#drain")

## Сбой одной строки и общая диагностика поиска {#diagnostics}
<!-- letopis: {"created_at":1798402109,"source_snapshot":"7f60894f09a7166a0ffe4e6e986e7ecfa667259d"} -->

Ошибка провайдера оставляет текстовые совпадения текущей строки и успешные
семантические каналы остальных строк. После закрытия чтений поиск обновляет
`query_error` максимум один раз. Среди ошибок выбирается последняя по
каноническому порядку строк с её фактическим временем.

**Пример.** Строка B завершилась с тайм-аутом в секунду 41. Строка A
завершилась с ошибкой соединения в секунду 42. Если в порядке обработки
A предшествует B, диагностикой остаётся тайм-аут B с временем 41.

**Контрпример.** Если каждый поток обновляет `query_error`, поздний успех
стирает чужую ошибку, а два сбоя соревнуются за последнюю запись в БД.
Очистить старую ошибку можно после успешного завершения всех ожидаемых
попыток. Поиск без попыток её сохраняет.

[Обратный порядок завершения](../../src/service/embedding_index_test.rs#L226-L261 "letopis:type=external;path=src/service/embedding_index_test.rs#L226-L261")

[Успех следующей группы](../../tests/search_filter_fallback.rs#L18-L42 "letopis:type=external;path=tests/search_filter_fallback.rs#L18-L42")

[Публикация после чтений](../../src/service/search.rs#L775-L797 "letopis:type=external;path=src/service/search.rs#L775-L797")

[Смена модели](embeddings.md#model-identity "letopis:type=related_to;path=letopis/invariants/embeddings.md#model-identity")

[Поведение запроса](../architecture/embedding-execution.md#service "letopis:type=related_to;path=letopis/architecture/embedding-execution.md#service")

## Смена модели не должна смешивать векторы и диагностику {#model-identity}
<!-- letopis: {"created_at":1798402109,"source_snapshot":"33e19295e367051f8e5e00eb7d99a9c2792e4787"} -->

Группа проверяется относительно модели, выбранной поиском. При смене
идентичности модели уже принятые группы сохраняют свой вклад, а затронутая
группа и последующие строки используют только текстовый канал. Старый
поиск не может перезаписать или очистить диагностику новой модели.

**Пример.** В `model_reset_between_groups_keeps_only_accepted_vectors`
заключительная строка `omega` обрабатывается без вызова провайдера.
Запись новой модели `new diagnostic` с временем 9 остаётся в БД.

**Контрпример.** Два пространства векторов могут иметь одинаковую
размерность. Проверка длины без идентичности модели пропустит такую
замену. Сверяй идентичность и при чтении, и при публикации результата.

[Замена модели между группами](../../tests/search_consistency.rs#L214-L273 "letopis:type=external;path=tests/search_consistency.rs#L214-L273")

[Защищённая запись диагностики](../../src/service/embedding_index.rs#L351-L365 "letopis:type=external;path=src/service/embedding_index.rs#L351-L365")

[Ревизия корпуса](search.md#revision "letopis:type=related_to;path=letopis/invariants/search.md#revision")

## Один активный drain и сохранённый бюджет попыток {#drain}
<!-- letopis: {"created_at":1798402109,"source_snapshot":"7f60894f09a7166a0ffe4e6e986e7ecfa667259d"} -->

В CLI только явная команда `letopis embed` вычисляет векторы документов.
`index` публикует граф и полнотекстовый индекс. Если после обновления
не хватает векторов, повторный поиск сам эту работу не запускает.

Владение `embed.lock` исключает параллельную обработку документов двумя
процессами. Попытка фиксируется до запроса к провайдеру. Во время сетевого
вызова транзакция записи не удерживается.

**Пример.** Второй процесс при занятой блокировке получает `AlreadyRunning`.
Первый публикует один вектор. Если завершить первый процесс после резерва,
блокировка освобождается, а попытка остаётся учтённой. При исчерпанном
бюджете повторный запуск не отправляет HTTP-запрос.

**Контрпример.** Если считать попытку только после ответа, аварийное
завершение перед записью позволит повторять работу без ограничений.
Тест должен отдельно проверить сохранённый счётчик и отсутствие нового
запроса после перезапуска.

[Проверка команд с ожидающим документом](../../tests/status_command.rs#L298-L336 "letopis:type=external;path=tests/status_command.rs#L298-L336")

[Захват блокировки](../../src/service/embedding_drain.rs#L47-L56 "letopis:type=external;path=src/service/embedding_drain.rs#L47-L56")

[Резерв перед вычислением](../../src/service/embedding_drain.rs#L134-L168 "letopis:type=external;path=src/service/embedding_drain.rs#L134-L168")

[Конкуренция и прерывание](../../src/service/embedding_index_test.rs#L1527-L1567 "letopis:type=external;path=src/service/embedding_index_test.rs#L1527-L1567")

[Явная векторизация](../architecture/embedding-execution.md#drain-execution "letopis:type=related_to;path=letopis/architecture/embedding-execution.md#drain-execution")
