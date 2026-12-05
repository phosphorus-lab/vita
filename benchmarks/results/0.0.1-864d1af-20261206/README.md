# Parallel ranges for the odd-only Vita sieve

On an AMD Ryzen 7 5700U, counting primes through 100,000,000 produced **5,761,455** in every timed run. The original tuned serial sieve took **34.11 ms**. Medians below cover 15 native executions per configuration in shuffled order following three warmup rounds. Range widths were balanced across distinct physical cores and each inner segment held 32,768 odd candidates.

| Threads including caller | Partitioned sieve, ms |
|---:|---:|
| 1 | 36.04 |
| 2 | 20.40 |
| 4 | 11.16 |
| 8 | 8.16 |

Eight threads gave a **4.42×** speedup over one thread of the partitioned kernel and **4.18×** over the original serial program on this host. These times include startup and the scoped joins.

The experimental benchmark explicitly partitions the range with a C pthread launcher and a native Vita sieve kernel. Each worker initializes its own small base-prime table, crossing positions and segment buffer. Automatic read-only array counts are a separate compiler feature. The small dense count inside this benchmark retains its sequential vectorizable lowering.

[Source and reproduction](https://github.com/phosphorus-lab/vita/tree/864d1af/benchmarks/auto-parallel/sieve) · [Raw times in seconds](sieve-ranges.json)
