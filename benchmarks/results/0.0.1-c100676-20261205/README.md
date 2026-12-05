# Prime-count performance after segmented indexing and byte-count changes

All binaries computed 5,761,455 primes through 100,000,000. Times are wall-clock means in milliseconds, measured on logical CPU 8 of the same Ryzen 7 5700U. Each of 30 rounds ran all four native binaries in shuffled order after five warmup rounds. The JSON files include every sample, the shuffle seed, build flags, compiler versions and executable hashes.

| Workload | Candidates per segment | Vita before | Vita after | Time saved | Clang C | Rust |
|---|---:|---:|---:|---:|---:|---:|
| [sieve-odd](sieve-odd.json) | 32,768 | 39.94 | 35.66 | 10.7% | 55.49 | 113.55 |
| [sieve](sieve.json) | 4,096 | 655.51 | 521.31 | 20.5% | 469.54 | 742.28 |

The same Vita workload sources and inputs were compiled at `-O2` before and after. The full sieve compares against `9eb5e1d`. Its original loop writes to `segment[multiple - low]`. The compiler now verifies the window before grouping those writes. The odd-only sieve compares against `550822c`, which already included segmented indexing. Its direct marking loop uses an index relative to the start of the segment. Its flag count now uses eight 16-bit lanes on this target when the segment fits. A 65,536-element dense byte array keeps a 32-bit partial count. The program-visible counter remains a checked 64-bit usize.

The new compiler revision is `c100676`. C used Clang `-O2` and Rust used `-C opt-level=2 -C overflow-checks=yes`. Comparison is within each row on this workstation. System load and clock frequency can change absolute times between sessions. The two new binaries were also compared against an independent prime counter on 44 limits, including prime squares and segment boundaries.
