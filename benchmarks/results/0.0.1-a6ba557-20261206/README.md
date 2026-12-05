# Prime-count timing with Vita worker groups

The same Vita binary counted the 5,761,455 primes through 100,000,000 in every run. Its entry passes an i64 slice to `thread::parallel` and sums the counts in Vita. Each worker marks and counts a private range of odd candidates. The experiment uses explicit parallelism.

| Threads including caller | Median elapsed time |
|---:|---:|
| 1 | 36.04 ms |
| 2 | 19.63 ms |
| 4 | 10.88 ms |
| 8 | 9.55 ms |

The original serial sieve took 36.46 ms in the same session. The eight-thread binary took 3.77× less elapsed time than its own one-thread configuration. The measurements cover process startup, snapshotting inputs, thread creation, the sieve, joins and output. Each configuration ran 15 measured iterations after three warmup rounds in shuffled order on distinct physical cores of a Ryzen 7 5700U. Every checksum was checked. The earlier 8.16 ms measurement used the C launcher in a different session.

[Benchmark source and reproduction](../../auto-parallel/sieve/) · [Raw samples](sieve-ranges.json) · [Earlier C launcher experiment](../0.0.1-864d1af-20261206/)
