# Как измеряли поиск по нескольким формулировкам

[Результаты](report.md) · [Манифест](manifest.json) · [Замеры](summary.csv) · [Сценарий](../../../../../tests/performance/multi_query_search.py)

## Входы и эталон

База сравнения — v0.6.0 (`f877e798`), новый поиск — `33bb4a7d`.
Использовали изолированные копии двух корпусов [#100](../issue-100/method.md).
В каждом 58 реальных знаний на `845edd53` и короткие синтетические заголовки
до 10 000 или 100 000 знаний. В обоих 186 привязок к источникам. Проверили
размеры таблиц, число различных хешей после соединения узлов с ключами и
векторами и отсутствие ошибок и очереди. У 100k изменился SHA-256 файла
vectors.db относительно [#100](../issue-100/manifest.json). У обоих корпусов
SHA-256 последовательности `search_hash` (UTF-8) и 3072 байт вектора каждой
строки в порядке `row_id` совпал с предыдущей полной проверкой содержимого
перед [экспериментом с формулами](../issue-123-rrf/report.md). Хеши приведены
в манифесте. Модель и её digest совпадают с #100.

Заранее выбраны следующие серии.

- Q=1 — каждый из 18 [вопросов](../issue-100/questions.json).
- Q=3 — вопрос и два [уточнения](../issue-123-rrf/focused.json), эталон тот же.
- Q=10 — десять подряд разных вопросов с переходом через конец списка.
  Каждый из 18 вопросов начинает одну группу. Эталон — объединение ID группы.
- Отдельно проверили первые 1, 3, 10 частых словосочетаний `TOPICS` из
  [генератора](../../../../../tests/performance/search_corpus.py), одну и десять
  одинаковых строк `search`. При фильтрации на 100k использовали `search`, K=5,
  без фильтра и с каждым значением `needs_recheck`. Все знания актуальны.

В отдельной сборке сохраняли ID по порядку из каждого полного списка SQLite
перед добавлением его вклада. Для каждого текста есть пара списков, второй
пуст при отключённой модели. По этим спискам Python независимо считает вклад
0.425 / (5 + ранг) для текста, (1 − 0.425) / (5 + ранг) для векторов.
Ранги с единицы. В сумме последовательно добавляем вклады в порядке строк
без повторов, в каждой сначала текст, затем семантика. Максимум берём по
строкам, предварительно сложив два вклада **внутри** каждой строки. При
равенстве выигрывает меньший ID. Для v0.6.0 до сложения берём по K из
каждого канала. Отдельные CLI с новой реализацией получают по одной строке
в порядке входа и K. Поочерёдно берём первый результат каждого, затем второй
и так далее, пропускаем уже выданные ID, останавливаемся при K.

У каждого измеренного вызова проверяем полный порядок ID и revision.
Неуспех команды, предупреждение, обрезанный вывод, дубли или расхождение
с эталоном прерывают измерения. Для контроля модели перед каждым вызовом
вставляем маркер в query_error. В гибридном режиме он должен исчезнуть,
при отключённой модели — сохраниться без изменения. В диагностике дополнительно
проверяем число HTTP-отправок, размер семантических списков и число
различных кандидатов. Для актуальных знаний `needs_recheck: false` сохраняет
выдачу, `true` даёт пустой результат при таком же числе наблюдений.

Recall@k — доля различных эталонных ID в префиксе длины k выдачи при K=100,
затем среднее по 18 группам без взвешивания. У старой версии префикс может
отличаться от вызова с меньшим K из-за отсечения кандидатов. Максимум —
отдельный расчёт по тем же спискам вне CLI. Разметка локальная, группы Q=10
перекрываются, независимой проверки полноты разметки нет.

## Время и ресурсы

Вызываем новый процесс через [measure_process](../../../../../tests/performance/measure.py).
После обновления метаданных клона фиксируем revision. На каждом размере
сначала выключаем модель, потом включаем. Прогреваем обе сборки на обоих K
по отсутствующему слову, требуем ноль или K ссылок соответственно.
На каждом K=5 и 100 выполняем шесть проходов по 18 группам, для каждой
чередуем порядок пары версий или способов вызова. Получаем по 108 наблюдений.
Для частых слов и дублей по шесть, для фильтров по три. Время подготовки,
прогрев, диагностические прогоны, проверки и объединение в Python исключены.

В [CSV](summary.csv) `p50_ms` — медиана времени CLI от запуска до завершения,
включая ожидание HTTP, `p95_ms` — позиция ceil(0.95 n) с единицы при n ≥ 100,
`cpu_ms` — медиана суммы системного и пользовательского времени,
`peak_bytes` — максимальный пик RSS. Для Q отдельных процессов заново
выполняем все Q команд последовательно, складываем оба времени внутри серии,
берём максимум RSS. Счётчики wait4 относятся к CLI с учтёнными ОС потомками.
Ресурсы сервера Ollama в них не входят. Кэш ОС и нагрузка машины не фиксированы.

Для сравнения P используем первую группу Q=3 и Q=10, K=5. После прогрева
четыре раза циклически меняем порядок P=1,2,4,Q. При P=1 работает прямой
путь, при Q=3 для P=4 фактически доступны три потока. `real` использует
Ollama. В `fixed` локальный многопоточный HTTP-сервер воспроизводит заранее
полученный у той же модели вектор каждой строки с задержкой 100 мс.
Только в отдельной копии для `fixed` меняем адрес и SHA-256 канонической
конфигурации без enabled в meta. Требуем те же ID, что и при реальной модели.

Интервал `with_read_tx` из диагностической сборки включает сериализацию
полных списков и запись их в файл. Внутри интервала считаем вызовы проверки
флагов и число переданных привязок. Времена этой сборки отделены от CSV.

## Воспроизведение

Из корня репозитория на macOS с Python 3.12 с поддержкой расширений SQLite,
локальной Ollama с моделью из манифеста, clang и подготовленными зависимостями
Cargo. В этом опыте использовали уже подготовленные копии баз. Ниже приведено
создание новых корпусов по той же методике. Хеши файлов могут отличаться.

```sh
set -eu
mkdir -p .artifacts
work=$(mktemp -d "$PWD/.artifacts/issue-123.XXXXXX")
export CARGO_TARGET_DIR="$work/target"
for name in baseline current p1 p4 p3 p10 diagnostic; do
  revision=33bb4a7d
  if [ "$name" = baseline ]; then revision=f877e798; fi
  src="$work/src-$name"
  mkdir "$src"
  git archive "$revision" Cargo.lock Cargo.toml build.rs rust-toolchain.toml src vendor |
    tar -xf - -C "$src"
  case "$name" in
    p*) sed -i '' "s/const QUERY_PARALLELISM: usize = 2;/const QUERY_PARALLELISM: usize = ${name#p};/" \
          "$src/src/service/embedding.rs" ;;
    diagnostic)
      python3.12 -B - "$src" <<'PY'
from pathlib import Path
import sys
src = Path(sys.argv[1]) / 'src'
search = src / 'service/search.rs'
provider = src / 'embedding/provider.rs'
s = search.read_text()
s = '''use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
static OBS: AtomicUsize = AtomicUsize::new(0);
static BINDINGS: AtomicUsize = AtomicUsize::new(0);
fn channel(ids: Vec<&str>) {
    use std::io::Write;
    let mut out = std::fs::OpenOptions::new().append(true).create(true)
        .open(std::env::var("CHANNELS").unwrap()).unwrap();
    writeln!(out,"{}",serde_json::to_string(&ids).unwrap()).unwrap();
}
''' + s
s = s.replace('let result = self\n            .cache', 'let start = std::time::Instant::now();\n        let result = self\n            .cache')
s = s.replace('        match config {','''        eprintln!("tx {} {} {}",start.elapsed().as_nanos(),OBS.load(Relaxed),BINDINGS.load(Relaxed));
        match config {''')
s = s.replace('        self.observe_new_candidates(','''        channel(matches.iter().map(|hit| hit.id.as_str()).collect());
        self.observe_new_candidates(''')
s = s.replace('        let mut flags = self.current', '''        OBS.fetch_add(1,Relaxed);
        BINDINGS.fetch_add(sources.len(),Relaxed);
        let mut flags = self.current''')
s = s.replace('                ranking.into_links(limit)', '''                eprintln!("unique {}",ranking.candidates_by_id.len());
                ranking.into_links(limit)''')
search.write_text(s)
provider.write_text(provider.read_text().replace('        let mut response = request.send_json', '        eprintln!("http");\n        let mut response = request.send_json'))
PY
      ;;
  esac
  touch "$src/src/service/embedding.rs"
  cargo build --manifest-path "$src/Cargo.toml" --release --locked --offline --bin letopis
  cp "$CARGO_TARGET_DIR/release/letopis" "$work/$name"
done
clang -O3 -DNDEBUG -I/opt/homebrew/opt/sqlite/include -dynamiclib vendor/vec1/vec1.c -o "$work/vec1.so"
python3.12 -B tests/performance/search_corpus.py "$work"
python3.12 -B tests/performance/multi_query_search.py --work "$work" --output "$work/results"
```

При прерывании между измерениями последнюю команду можно повторить с
`--resume`. Завершённые строки последовательности сохраняются. В новом
каталоге результатов остаются входы, хеши, полные каналы, эталонные ранги,
диагностика, журналы и агрегаты `summary.csv` и `recall.json`.
Корпуса и сырые журналы в репозитории не публикуются.
