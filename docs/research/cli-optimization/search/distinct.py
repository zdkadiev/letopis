"""Compare indexed enumeration of repeated roots at several cardinalities."""

import os
import sqlite3
import statistics
import time


ORDERED = "select distinct source_snapshot from nodes where source_snapshot is not null order by source_snapshot"
UNORDERED = "select distinct source_snapshot from nodes where source_snapshot is not null"
SEEKS = """
    with recursive roots(r) as (
        select min(source_snapshot) from nodes where source_snapshot is not null
        union all
        select (select min(source_snapshot) from nodes where source_snapshot > roots.r)
        from roots where r is not null
    )
    select r from roots where r is not null
"""


def compare(roots):
    with sqlite3.connect(":memory:") as database:
        database.executescript(
            "create table nodes(source_snapshot text);"
            "create index nodes_source_snapshot on nodes(source_snapshot) where source_snapshot is not null;"
        )
        database.executemany("insert into nodes values (?)", ((f"{i % roots:040x}",) for i in range(100000)))
        queries = (ORDERED, UNORDERED, SEEKS)
        timings = [[] for query in queries]
        for _ in range(9):
            for query, runs in zip(queries, timings):
                started = time.perf_counter()
                rows = database.execute(query).fetchall()
                runs.append(1000 * (time.perf_counter() - started))
                assert len(rows) == roots
        print(sqlite3.sqlite_version, roots, *(round(statistics.median(runs), 3) for runs in timings))


if __name__ == "__main__":
    os.sched_setaffinity(0, {7})
    for count in (1, 10, 1000, 100000):
        compare(count)
