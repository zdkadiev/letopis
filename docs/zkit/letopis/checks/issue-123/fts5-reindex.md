# Как повторная запись в FTS5 влияет на порядок BM25

На SQLite 3.53.2 из сборки Letopis повторная запись тех же десяти строк
в [текстовый индекс](../../../../../src/storage/cache.sql#L61-L62) меняет
порядок выдачи. Второй результат опускается на пятое место. При K = 2
он выбывает из выдачи. Это важно при сравнении recall двух запусков.

Воспроизведено на `main` (`f877e798`) и в PR #124 (`a5fb24a8`) при
повторном `index --full` и поиске одной строки `apple berry` без модели.
Пары `uri` и `search_hash` всех узлов оставались прежними. Пример ниже
воспроизводит изменение порядка непосредственно в SQLite без слияния рангов.

## Проверка на пустой базе в памяти

Выполните блок в одной сессии SQLite с поддержкой FTS5. Проверьте версию
через `sqlite_version()`. Системный `sqlite3` может отличаться от библиотеки
Letopis. Для контроля повторите блок в новой базе, заменив аргументы
`fts5(text, content='', contentless_delete=1)` на `fts5(text)`.

```sql
select sqlite_version();
create virtual table idx using fts5(text, content='', contentless_delete=1);
create table corpus(id integer primary key, text);
insert into corpus values
    (1, 'apple'), (2, 'apple apple apple apple tree tree tree tree tree tree'),
    (3, 'berry'), (4, 'berry berry'), (5, 'berry berry berry'),
    (6, 'berry berry berry berry'), (7, 'word'), (8, 'word'), (9, 'word'), (10, 'word');

create view observation as
select (select count(*) from idx) as live,
       (select hex(block) from idx_data where id = 1) as totals,
       group_concat(rowid) as ranking
from (
    select rowid from idx where idx match 'apple OR berry'
    order by bm25(idx), rowid
);

insert or replace into idx(rowid, text) select id, text from corpus;
select * from observation;
insert or replace into idx(rowid, text) select id, text from corpus;
select * from observation;
insert or replace into idx(rowid, text) select id, text from corpus;
select * from observation;
insert or replace into idx(rowid, text) select id, text from corpus;
select * from observation;
```

| Запись | Активных строк | Блок статистики FTS5 | Порядок rowid |
| --- | ---: | --- | --- |
| Первая | 10 | 0A19 | 1,2,6,5,4,3 |
| Повтор 1 | 10 | 1432 | 1,2,6,5,4,3 |
| Повтор 2 | 10 | 1E4B | 1,6,2,5,4,3 |
| Повтор 3 | 10 | 2864 | 1,6,5,4,2,3 |

В контрольном варианте с `fts5(text)` все четыре наблюдения совпали
с первой строкой. В примере блок статистики нужен только для диагностики.
Формат внутренних таблиц не входит в контракт Letopis.

## Как сравнивать поиск

Для каждой стороны берите отдельную копию одного исходного индекса либо
стройте оба индекса с нуля на одном корпусе. Перед сравнением итоговой
выдачи проверьте порядок исходных текстовых совпадений. Опыт показывает
один возможный источник расхождений. Он не устанавливает причину различий
в [исторических замерах](report.md) и не меняет политику хранения.
