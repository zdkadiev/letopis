# X-1 — CLI
> x-boundary: X-1 · x-direction: published · x-status: draft
> x-serves: FR-1…FR-6, FR-11…FR-13, FR-17…FR-36, C-1 · x-limits: []

## Layout
Машиночитаемый каталог всех входов, успешных ответов и общей ошибки: [X-1-cli.yaml](schemas/X-1-cli.yaml), JSON Schema 2020-12. Поле x-commands сопоставляет имя команды с input/success/error внутри $defs; необязательное x-argv перечисляет argv-флаги после имени команды, и его отсутствие означает, что ключ задаёт полный argv. Имя команды и флаги находятся в argv, в stdin — только описанный JSON без новой обёртки command. Примеры: [contracts-examples.json](../checks/contracts/contracts-examples.json). Каталог — дизайн, не реализация CLI.

Пустой stdin или stdin, содержащий только JSON-пробелы, равнозначен `{}`; при запуске с терминала stdin не читается и запрос считается пустым. Для нетерминального stdin ожидается первый байт не более 250 мс; если байт не пришёл, запрос считается пустым. После первого байта поток читается до EOF, чтобы принять полный JSON. Обязательные поля проверяются как обычно.

| Команда | Вход / успешный result | Семантика |
|---|---|---|
| init | {} / {} | инициализация Git work tree, не являющегося bare: `.letopis/`, схемы `cache.db`/`vectors.db`, сгенерированный `config.json`, если файла нет; существующие валидные файлы и данные не заменяются, [D-70](../decisions.md#D-70), [D-95](../decisions.md#D-95), [D-104](../decisions.md#D-104) |
| check | необязательный paths / problems | обновляет кэш всего корпуса по X-4 и фильтрует находки по пути файла-владельца; пустой problems означает отсутствие находок в выбранной области, [D-93](../decisions.md#D-93) |
| diff | необязательные source_paths, element_ids, from, to / comparison, elements, problems | сравнивает локальные привязки текущего корпуса и выдаёт затронутые строки |
| inspect | element_ids / snapshot, elements | актуальные path/lines/hash знаний и source одного Git-снимка, без текста; неизвестный ID отклоняет пакет |
| search | queries, необязательные limit и filters / список уникальных ссылок | гибридный поиск по нескольким строкам с единым лимитом |
| traverse | element_ids, mode, direction, depth, limit; необязательные edge_types, edge_limit / elements и опциональный edges | relations/containment/both; стартовые элементы исключены, повторные достижения возвращаются один раз |
| index | необязательный paths / revision, published, files_updated, files_removed, invalid_files_updated | argv: без флагов инкрементально; --verify проверяет замыкания снимков; --full принудительно перепарсивает выбранные файлы и проверяет замыкания. paths ограничивает наблюдаемые владельцы и удаления, но проверка снимков остаётся глобальной; пустые paths охватывают весь корпус |
| status | {} / revision, embedding_backlog, embedding_failed, locks (занятые flock index/embed и PID), problems | текущее состояние последней публикации и её источников в рабочем дереве, включая проблемы индекса, источников, конфигурации и embeddings, [D-95](../decisions.md#D-95) |
| config | {} / конфигурация либо null | читает `.letopis/config.json`; до настройки (файла нет) result:null; меняется правкой файла, D-70, D-91, [D-95](../decisions.md#D-95) |
| embed | {} / {} | явно вычисляет недостающие векторы опубликованных знаний под `embed.lock`. Допустима также форма `embed --drain` ([D-110](../decisions.md#D-110)) |

Уточнение 2026-10-29 ([D-105](../decisions.md#D-105)): search/traverse/inspect и check с непустым paths автоматически обновляют кэш из Markdown, проверяя корни/refs оснований и фактически адресованные объекты, без полного обхода source_snapshot. Полный check (paths отсутствует или пуст) выполняет batched-аудит всех оснований результирующей валидной проекции до SQL; `index --full` дополнительно перепарсивает весь корпус. Невалидный Markdown сохраняет last-valid основание; валидная замена/удаление убирает старое. Полный check сверяет проверенную revision с закреплённым read view; при публикации другой revision в промежутке возвращает internal_error с предложением retry. Повреждение несвязанных дочерних объектов выявляется полным check/`index --full`; успешное routine-чтение не удостоверяет весь снимок. Inspect отдельно полностью проверяет новый снимок захваченных bytes.

`init` принимает только пустой объект `{}` и до любых записей требует инициализированный Git work tree, не являющийся bare; подкаталог разрешается в Git-корень, вне work tree возвращается `invalid_request` без создания состояния. После Git-guard существующий config проверяется и валидируется до создания БД; затем открываются/проверяются схемы, конфигурация публикуется атомарно только при отсутствии, победитель гонки перечитывается и валидируется, а завершение каталога синхронизируется. Повторный и конкурентный вызовы сохраняют валидный config и логическое содержимое БД; повреждённое/несовместимое состояние не перезаписывается. Успех не индексирует корпус, не вызывает provider, не сбрасывает векторы и не запускает drain; частично завершённое состояние сохраняется для повторного вызова.

Пути относительны Git-корню. ID знания — путь или путь#якорь (KnowledgeId), ID source — нормализованный адрес (SourceId: path или path#Lstart-Lend), [D-91](../decisions.md#D-91)/[D-93](../decisions.md#D-93); UUID нет. ElementId в inspect/traverse принимает обе формы; путь обозначает либо элемент корпуса, либо source. Рёбра возвращаются тройками source/target/type без ID. Source без текущих ссылок отсутствует в графе: его адрес даёт not_found. Файл `.letopis/config.json` имеет вложенную схему Configuration с обязательной секцией `embedding_model` (`enabled`, `provider`, `model`, `parameters`, `max_retries`) и правится агентом или пользователем как файл. Сгенерированное значение: `enabled:false`, `provider:null`, `model:null`, `parameters:{}`, `max_retries:0`. Поддерживается только вложенная форма; старые плоские файлы отклоняются с диагностикой ручной миграции и не переписываются. Оба поля provider/model либо null (только при `enabled:false` и пустых parameters), либо заданы вместе; частичная конфигурация недопустима. Настроенные параметры локально проверяются и при `enabled:false`. Identity — SHA-256 JCS четырёх настроенных полей (`provider`, `model`, `parameters`, `max_retries`), без `enabled` и корневой обёртки, поэтому переформатирование файла или переключение `enabled` не сбрасывает векторы, а смена настроенных полей сбрасывает `.letopis/vectors.db` при следующем вызове команды, синхронизирующей embedding readiness (наблюдающий status — исключение). Сброс — одна транзакция записи vectors.db (BEGIN IMMEDIATE): повторная сверка identity, пересоздание vec1, очистка vector_keys и embed_failures, запись meta.config_identity; блокировки index.lock/embed.lock не берутся, drain перед сохранением вектора сверяет meta.config_identity и при несовпадении завершается. Валидный `enabled:false` не запускает inference/reset/drain, сохраняет векторы и попытки, даёт нулевые embedding-счётчики и скрывает сохранённые execution-ошибки. Невалидное содержимое остаётся видимой проблемой конфигурации; поиск работает через FTS. Служебная БД — пересоздаваемый кэш; её удаление не меняет контракт команд, следующий вызов обновляющей корпус команды выполняет reindex (status не пересобирает кэш), а векторы неизменных текстов из `.letopis/vectors.db` переиспользуются (D-92). SHA-256 представлен 64 строчными hex, snapshot — полный Git OID, revision — счётчик публикаций индекса (D-95); точный тип tree проверяется приложением. Источник ребра — элемент, содержащий ссылку.

## Help и version

Распознаются ровно три формы argv: `--help`, `<команда> --help` (init, check, diff, inspect, search, traverse, index, embed, status, config) и `--version`. Вывод — обычный текст в stdout, exit 0, stderr пуст; это осознанное исключение из правила «один JSON в stdout», потому что help не является результатом команды. `--help` перечисляет команды, правила ввода/вывода, коды ошибок и примеры; `<команда> --help` — поля JSON-входа, форму result и пример; для `index` строка Usage включает `[--verify] [--full]`, для `embed` — `[--drain]`. `--version` печатает `letopis <версия>` из метаданных пакета. Формы распознаются до чтения stdin: репозиторий, конфигурация, сеть и сервисы не затрагиваются, поэтому работают вне Git-репозитория. Любой другой argv (пустой, `-h`, `-V`, `--help search`, не-UTF-8) ведёт себя как прежде: `invalid_request`, exit 1. Машинная схема [X-1-cli.yaml](schemas/X-1-cli.yaml) описывает init, config и остальные формы argv.

## Явная векторизация документов

Команда `letopis embed` принимает пустой объект или пустой ввод. Исполнение
синхронное, в процессе вызова. Перед отправкой текста настроенному провайдеру
команда сверяет его хеш с индексом. Для новых правок сначала выполните `index`.
Даже после `index` с непустым `paths` команда `embed` рассматривает весь
опубликованный корпус. Совпадающие хеши используют один вектор.

Успех `{"ok":true,"result":{}}` возможен и при отсутствии работы, недоступной
конфигурации или занятой блокировке. Ошибки модели расходуют бюджет попыток.
Проверяйте `embedding_backlog`, `embedding_failed` и `problems` через `status`.
Ошибка хранилища или захвата блокировки возвращается самой командой.

Другие команды CLI не запускают векторизацию документов. Доступная модель
может получать строки запроса в `search`. При смене модели синхронизация
конфигурации в `search`, `traverse` или `embed` может сбросить старые векторы.

## Сравнение привязанных источников

`diff` обновляет корпус и выбирает текущие знания с локальными привязками. Команда вычисляет отчёт синхронно. Задачи по эмбеддингам остаются в очереди для отдельного запуска `embed`. Пустой запрос сравнивает каждый источник в авторском дереве `source_snapshot` с рабочим файлом. Непустые `source_paths` и `element_ids` действуют совместно. Пути указывают целые файлы от корня репозитория, включая удалённые. Для каждого фильтра пустой список равнозначен отсутствию. Повторы нормализованных путей и ID учитываются один раз. Неизвестный запрошенный ID даёт `not_found`, даже если фильтр пути исключает все его привязки.

| Границы | Сравнение |
|---|---|
| Обе опущены | Индивидуальное дерево каждого знания и рабочие файлы |
| Только `from` | Коммит и рабочие файлы текущего checkout. Коммит совпадает с зафиксированным `HEAD` или является его предком |
| `from` и `to` | Два различных коммита. Из `to` достижим `from` по родителям, включая всех родителей слияний |
| Только `to` | Ошибка `invalid_request` |

Явная граница принимает полный OID коммита, `HEAD` или полное имя локальной ссылки `refs/…`, в том числе тега на коммит. Каждое имя разрешается один раз. Неизвестная версия или отсутствующий обязательный `HEAD` даёт `not_found`. Ошибочный тип объекта, сокращение, выражение ревизии или нарушенный порядок дают `invalid_request`. Порядок проверяется и для пустой выборки. Разные упорядоченные коммиты могут иметь одинаковое дерево. Если доказать родство не позволяет граница неглубокого клона, возвращается `validation_failed`. Повреждение нужного объекта или смена зафиксированного `HEAD` при сравнении явно заданного коммита с рабочими файлами даёт `internal_error`.

В `comparison.from` и `comparison.to` возвращаются разрешённые OID коммитов либо маркеры `source_snapshot` и `working_tree` соответственно. Каждый элемент содержит текущие `element_id`, `path`, включительные `lines`, авторский `source_snapshot` (OID дерева или `null`) и затронутые `sources`. Элементы отсортированы по ID, привязки — по каноническому адресу. `before` и `after` имеют состояние `available` с SHA-256 точных адресованных байтов либо только `state`. Обе стороны допускают `file_missing`, `range_unavailable` и `not_regular_file`; неявная левая сторона также допускает `missing_source_snapshot` и `source_snapshot_unavailable`.

Для привязки целого файла учитываются различие байтов, создание и удаление. Для диапазона сравниваются строки полных версий с сохранением окончаний. Сначала исключаются общий префикс и суффикс строк. Для оставшихся строк выбирается кратчайшее выравнивание: совпадающие строки сопоставляются сразу, при равенстве вариантов первой удаляется старая строка. Непустая изменённая сторона блока должна пересечь полный доступный диапазон на этой стороне. Если оба адресованных среза доступны и равны, привязка пропускается. В `hunks` идут только затронутые строки, обрезанные по диапазону отдельно на каждой стороне. Номер первой выданной строки отсчитывается от единицы. Для пустой стороны сохраняется позиция исходного блока. При нулевом байте или нарушении UTF-8 в доступном адресованном срезе подтверждённая правка получает `hunks:[]` и `hunks_omitted:"binary"`. Создание и удаление пустого файла дают пустой массив блоков и разные состояния сторон.

Если подтвердить изменение нельзя из-за недоступности стороны, `problems` содержит одну диагностику `validation_failed` с `details.reason` равным `source_unavailable`. Поля `element_id`, `target`, `source_snapshot`, `before` и `after` в `details` определяют привязку и состояния. Порядок — по ID, затем адресу. Пустой отчёт содержит `comparison` и два пустых массива. При сбое команды возвращается общая ошибка без частичного отчёта. [Каталог примеров](../checks/contracts/contracts-examples.json)

## Наблюдение status

Status читает последнюю опубликованную ревизию без refresh/reindex, schema bootstrap/repair, сброса vector identity, inference или запуска drain. Отсутствующий кэш или кэш без публикации даёт revision:null, нулевые embedding-счётчики и отсутствие проблем из кэша; config и блокировки наблюдаются независимо. Отсутствующие cache.db/vectors.db и служебный каталог не создаются; при опубликованном кэше и отсутствующем vectors.db все текущие хеши входят в backlog. Существующее недоступное или несовместимое хранилище — ошибка, а не пустой успех. Изменение файла отражается после публикации refresh другой командой.

Embedding-счётчики считают различные текущие knowledge search_hash: общие тексты учитываются один раз, source и осиротевшие vector/failure строки исключены. При совпадающей активной identity usable vector исключает хеш из обоих счётчиков; без вектора attempts ≥ 1+max_retries даёт failed, иначе backlog. Исчерпанные хеши выводятся в стабильном порядке. При отсутствующей/невалидной конфигурации или несовпадении её identity с закреплённой vector identity все текущие различные хеши считаются backlog, failed=0; сброса identity/попыток нет. Невалидный или нечитаемый config даёт безопасную проблему. Валидная disabled-конфигурация даёт embedding_backlog=0 и embedding_failed=0, не показывает исчерпанные попытки и query_error, но сохраняет их в vectors.db; после включения те же настройки снова показывают execution-проблемы. vec.query_error наблюдается при отсутствующей или enabled-конфигурации, не при disabled.

Revision, строки кэша, vector coverage, attempts и query_error читаются в одном read view. Атомарности между этим снимком, live config, Git-наблюдениями и блокировками нет; status не держит database writer.

В locks включаются только занятые kernel flock на существующих index.lock/embed.lock: проверка неблокирующая, свободный файл с прежним PID игнорируется, отсутствующие файлы и каталог не создаются. PID — записанное в файле положительное число, а не подтверждённая идентичность текущего владельца: при быстрой смене владельца может быть показан прежний корректный PID. Занятый lock с отсутствующим, нечитаемым или некорректным PID даёт безопасную ошибку наблюдения; status не записывает PID и не ждёт владельца.

## Timing and limits
Один JSON в stdout, без потоковых прогресс-сообщений; exit 0 для ok:true, 1 для ok:false, включая обработанную отмену. Ошибки имеют code/message/details. Принудительное уничтожение процесса не обещает JSON-ответ. Числовые транспортные лимиты не добавляются; limit и edge_limit положительны, depth неотрицателен, пустые старты недопустимы. Фильтры и селекторы с пустыми списками эквивалентны отсутствующим, дубли обрабатываются один раз.

Успешные ответы `check` и `status` всегда содержат `result.problems`. В `check` это поле заменяет прежнее `result.errors`. Пустой массив означает отсутствие находок. После фильтрации, сортировки и устранения дублей возвращаются первые 100 диагностик. Находки сохраняют `ok:true` и exit 0. Сбой команды возвращает `ok:false`, exit 1 и поле верхнего уровня `error`.

При различии адресованных байтов в объявленном `source_snapshot` и рабочем дереве возвращается одна диагностика на элемент с `code: "validation_failed"`, сообщением `knowledge source changed` и `details.reason: "source_changed"`. В `details` входят `element_id`, `path` и `targets` со всеми уникальными изменившимися адресами. Сравнивается весь файл либо один и тот же включительный диапазон строк. Причины `source_not_found`, `missing_source_snapshot` и `source_snapshot_unavailable` передаются отдельными диагностиками. Конечный объект неподходящего типа в Git или рабочем дереве даёт `validation_failed` с сообщением `knowledge source is not a regular file`, причиной `not_regular_file` и полями `path`, `element_id`, `target` в `details`. Полный адрес включает диапазон, а совпавшие находки с двух сторон объединяются. Флаг `stale` относится к результатам чтения и сигнализирует, что текущий элемент не удалось сопоставить с индексированной проекцией.

`check.paths` фильтрует находки по пути файла-владельца при обновлении кэша всего корпуса. Отсутствие `paths` или пустой массив запускает полный аудит замыканий снимков. `status` наблюдает привязки последней публикации и текущие файлы источников без обновления кэша ([D-95](../decisions.md#D-95)).

Каждый вызов search/traverse/inspect/check/diff перед ответом обнаруживает изменённые файлы и публикует их валидные изменения в graph/FTS ([D-93](../decisions.md#D-93)). `index --full` ждёт graph/FTS. Векторы не ожидаются. Первый search при отсутствии индекса дожидается graph/FTS. До конфигурации модели работа через FTS разрешена. Прогретая секунда — цель, не отсечка; search не обрезается по времени. SIGINT отменяет свой процесс search/traverse/inspect/check/diff/`index --full`, не чужие ([D-94](../decisions.md#D-94)); незавершённая перестройка не заменяет прежний кэш. Отмена обрабатывается (D-96): поток `signal-hook` принимает SIGINT, печатает единственный ответ ok:false/cancelled (once-guard на stdout: если результат уже напечатан, второй JSON не печатается) и завершает процесс с exit 1 в любой точке — SQL-шаг, ожидание flock, git-подпроцесс, HTTP. Незафиксированная транзакция SQLite откатывается как после сбоя (WAL), flock снимает ядро, оставленные git-объекты безвредны и чистятся как после сбоя; зафиксированная публикация остаётся. InterruptHandle не используется. Для `embed` действует стандартная обработка сигнала без JSON-ответа. Сохранённые попытки остаются в embed_failures. Отмены чужого процесса нет ([D-95](../decisions.md#D-95)).

Согласование ответа с кодом выхода подтверждено [TK-6](../checks/TK-6/review.md): если первым напечатан `ok:false/cancelled`, завершение всегда имеет exit 1; обычный путь, проигравший stdout once-guard, не может завершить процесс с exit 0. Если успешный JSON уже напечатан, последующий обработанный SIGINT может завершить процесс с exit 1 без второго JSON; завершённый до обработки сигнала вызов сохраняет exit 0. Проверка всего CLI при SQL/flock/git остаётся TK-29.

## Errors and retry
Каталог: invalid_request, not_found, validation_failed, embedding_failed, internal_error, cancelled; conflict исключён вместе с base_hash ([D-93](../decisions.md#D-93)). Все ошибки проходят общий JSON-формат. Ошибки разметки и целостности — validation_failed; отсутствующий запрошенный ID/допустимый Git OID — not_found. Неверный формат/тип snapshot — invalid_request. Подробные условия сохраняются в [контрактах](../contracts.md).

Команд записи корпуса нет: правки делает агент, check и индексация идемпотентны. Повтор `index --full` перестраивает граф/FTS заново; векторы неизменных текстов переиспользуются. В схеме x-idempotency у каждой команды указан явно.

Сбой модели исключает только семантический список соответствующей строки. Текстовые совпадения и успешные семантические списки сохраняются без нового предупреждения. После поиска при неизменной identity записывается одна безопасная диагностика `query_error` последнего сбоя в порядке строк с фактическим временем ошибки. Её показывает `status`. Успех всех вычислений удаляет прежнюю запись. При отсутствии попыток или незавершённых вычислениях без сбоя запись сохраняется. Последующая ошибка чтения не отменяет публикацию известного сбоя или полного успеха вычислений. При одновременных ошибках поиска и записи диагностики возвращается ошибка поиска.

Сбой отдельного вызова `embed` не меняет результат завершённого `index --full`. Публикации сериализуются flock на index.lock; читатели используют снимки SQLite. Текст документов/источников не возвращается через search/inspect/traverse; агент читает Git/Markdown самостоятельно.

## Реализованные search filters TK-22 — 2026-10-25

[Результаты проверки](../checks/TK-22/report.md): `needs_recheck`, `sources` и
`source_revisions` принимаются строгим CLI и применяются совместно по AND; внутри
списков OR, дубли не меняют ответ, пустые/отсутствующие списки не ограничивают.
`needs_recheck:true` требует любой текущий X-1 flag, `false` — ни одного; отсутствие
flags не подтверждает истинность/remote availability. Source — точный canonical URI;
whole-file и range различны. Revision — полный Git tree OID. При обоих списках
source identity и равенство адресованных bytes должны совпасть в одной binding.
Все requested revisions проверяются до inference и пустых candidate exits:
missing tree — not_found, wrong type/format — invalid_request, corruption — internal_error.
Фильтры применяются к полным спискам до назначения рангов. При отсутствии модели или несовместимой размерности остаются отфильтрованные текстовые совпадения.

## Runtime-проверки сверх JSON Schema
Приложение проверяет bytes/hash, доступность и тип объектов Git, границы строк end>=start, ссылки, уникальность якорей в файле, наличие created_at, includes DAG и принадлежность путей корню с учётом symlink. Schema не может доказать состояние файлов или аварийный протокол.

## Допущения до реализации
URI base_url включает API-префикс; его локальная проверка и построение запроса определены X-2. Состав status — по FR-32 и [D-95](../decisions.md#D-95), проверяется контрактными примерами. Алгоритм обхода, обнаружение изменений и блокировки — mechanics. Секреты не попадают в JSON или диагностику. Все приведённые примеры являются синтетическими примерами формы.

## Область согласованного чтения — 2026-10-19

Согласованное чтение нескольких документов выполняется по одному неизменяемому Git-снимку (существующий snapshot из inspect), [D-77](../decisions.md#D-77). Обычные чтения живых Markdown-файлов разрешены, но могут пересекать правки агентов и не получают межфайловой гарантии. Границы чтения SQLite для search и traverse определяет [I-8](I-8-read-view.md). Они не распространяются автоматически на последующее чтение файлов. Протокол reader locks не вводится. CLI не возвращает содержимое документов; агент читает его самостоятельно. Состав JSON-ответов и перечень команд не меняются.

2026-10-19, [D-78](../decisions.md#D-78): max_retries обязателен в полном объекте конфигурации и его ответе; 0 означает только первую попытку, 3 — до четырёх попыток всего. Параметр не является частью HTTP-body провайдера. До настройки конфигурация остаётся null. Изменение любого настроенного поля, в том числе только этого, меняет identity и сбрасывает векторы и попытки; `enabled` и корневая обёртка в identity не входят ([D-95](../decisions.md#D-95), [D-104](../decisions.md#D-104)).

## Уточнение traverse TK-23 — 2026-10-26

`traverse` выполняет metadata-only BFS без query embedding, vector ranking и загрузки URL. Все старты валидируются до обхода; они исключены из результата, depth=0 возвращает пустой результат, includes занимает один шаг. Соседи обеих направлений объединяются по (тип, достигнутый ID, исходная тройка); incoming сохраняет ориентацию объявления. Node limit прекращает новые переходы сразу, edge_limit независимо ограничивает только реально рассмотренные рёбра, включая альтернативные пути и back edges; induced graph не строится. Строгий transport отклоняет неизвестные поля, malformed адреса и нецелые/отрицательные/переполненные числа до открытия storage.

После refresh/readiness один read view закрепляет membership, metadata, coordinates, source bindings, basis и revision. Bindings наблюдаются страницами не более 32; live flags не обещают атомарности между файлами. Поздняя storage/source/provenance ошибка возвращает один безопасный error без partial links и освобождает reader. Missing config и невалидные embedding settings разрешены при валидном discovery; malformed/unsafe discovery inputs останавливают refresh (issue #97). [Проверки реализации и ограничения](../checks/TK-23/report.md): host PASS и новый Linux arm64 native/standalone PASS на741930e; исходный Docker FAIL сохранён исторически; Task4 independent review и I1 rereview пройдены; final whole-branch review завершён: Critical/Important product findings нет, code quality approved with M1/M2 documentation corrections; M1/M2 documentation corrections approved by scoped re-review; no open code or documentation finding.

## Index command — issue #94

`index` accepts the command name followed by `--verify` and `--full` in any order, each at most once; `--full` implies verification. Every other indexing argv form is `invalid_request`; `index --help` is the plain-text help form described above. Its stdin is `{}` or `{"paths":["letopis/architecture"]}` without a command wrapper. Nonempty paths select the named owner file or descendants at a directory boundary. Rows and removals outside the scope are untouched; valid unmatched selectors contribute nothing. An unchanged incremental corpus reports `published:false` and keeps its revision. Full mode always publishes and increments the revision, including for unchanged corpus. The `check.paths` input only filters findings and never scopes refresh. The former `reindex` command is removed; use `index --full`.

## Discovery configuration — issue #97, 2026-11-06

The full file requires `embedding_model` and optionally accepts
`"discovery":{"respect_gitignore":true}`. The object/member defaults to true
when absent; wrong types, null, duplicates and unknown root/discovery fields are
invalid. The config response always includes effective discovery defaults when a
file exists; a missing file still produces null. Init includes the default in new
config, preserves existing valid bytes, and leaves an absent ignore file absent.

False disables all standard Git exclusions, including nested `.gitignore`,
`info/exclude` and explicit/default global excludes. `.letopis/ignore` filters
tracked and untracked candidates using Gitignore patterns based at repository
root; child negation cannot bypass an excluded parent. Hard protected components,
extension filters and no-follow checks remain effective. Exclusions remove owner
projections at refresh; explicit external source bindings remain readable.

Search/check/diff/traverse/inspect and every index mode share this policy. Scoped index
leaves outside owners untouched; check paths select findings only. Config/status/
init/embed do not refresh membership. Discovery does not enter embedding identity.

Discovery-only validation tolerates invalid/missing embedding settings in a known-
key, otherwise valid JSON root. Missing config defaults; malformed JSON or invalid
root/discovery input fails refresh with `invalid_request` and safe command context.
Unsafe/unreadable config/ignore observations fail with `internal_error`. Neither
failure publishes a partial index. Full config/init validation preserves the
existing `embedding_failed` envelope and legacy migration behavior; status uses
`validation_failed` with `details.reason:"invalid_embedding_config"`. Changes during
publication or inspection cause safe failure/retry. See the
[design](../../../superpowers/specs/2026-11-06-issue-97-ignore-config-design.md)
and [verification report](../checks/issue-97/report.md).

### Поиск по нескольким строкам (2026-12-27, #123)

```json
{"queries":["retry policy","PublishEvent"],"limit":10}
```

Для одной строки достаточно `{"queries":["retry"]}`. Поле `queries` обязательно
и содержит непустой массив строк. Пустая строка, строка только из символов Unicode `White_Space`, другой тип,
повтор ключа, `query`, `paths` или другое неизвестное поле приводят к
`invalid_request` до обновления индекса. Точные дубли после декодирования JSON
учитываются один раз. Регистр, пробелы, пунктуация и Unicode сохраняются.
Число строк отдельно не ограничено.

Один вызов обновляет индекс один раз и проверяет все запрошенные ревизии.
Все ссылки относятся к одной ревизии знаний. Каждая строка имеет отдельное
[чтение SQLite](I-8-read-view.md) и может увидеть новые векторы параллельного
вызова `embed`. Если очередное чтение обнаруживает другую ревизию знаний,
команда возвращает `internal_error` без частичной выдачи.
Вклады строк суммируются в порядке Rust `str::Ord` независимо от времени
завершения задач. Для каждой учитывается сначала полный текстовый
список по BM25 и ID, затем доступный семантический по косинусному расстоянию и ID.
Ограничение SQL-выборки из D-108 отменено. Положительный целочисленный `limit`
по умолчанию равен 100, значения выше 100 приводятся к 100. Ноль, `null`
и неверные типы недопустимы. Лимит применяется один раз к итоговому списку
уникальных ссылок без квот по строкам. Для чтения текста используйте путь
и диапазон строк ссылки.

### Поиск по любому токену и Weighted RRF ([D-109](../decisions.md#D-109))

FTS5 ищет хотя бы один литеральный токен из букв и цифр Unicode. Пунктуация
разделяет токены, AND, OR и NEAR считаются словами. Строка без токенов пропускается
без MATCH и вызова провайдера. Если таких строк весь массив, после предварительных
проверок ответ пуст. Остальные строки передаются
доступному провайдеру в исходном виде.

После фильтрации в каждом канале остаётся лучшая позиция каждого ID.
Ранги назначаются заново с единицы. Для каждого ID по всем строкам суммируются вклады
`0.425 / (5 + rank_fts)` и `(1 - 0.425) / (5 + rank_semantic)` при наличии
соответствующей позиции. Ссылки идут по убыванию оценки, при точном равенстве
`f64` — по возрастанию ID. Оценка в ответ не включается.
