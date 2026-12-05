# Independent range count on one and two cores

Compiler revision `6429a68`. Each binary counted indices in `0..100,000,000` satisfying `(i*i+i) % 32749 < 1234`. Every invocation printed `3945151`, verified against a separate calculation using the period of the predicate.

| Native executable | 1 CPU, elapsed ms | 2 CPUs, elapsed ms | 2 CPUs, total CPU ms |
|---|---:|---:|---:|
| Vita, default | 751.1 | 752.7 | 750.1 |
| Vita, auto-parallel | 750.3 | 384.0 | 739.9 |
| C, sequential | 735.3 | 741.2 | 738.0 |
| Rust, sequential | 737.8 | 739.2 | 736.0 |
| C, explicit pthread | — | 384.5 | 740.8 |
| Rust, explicit scoped thread | — | 384.3 | 740.9 |

Medians of 15 samples per configuration following 3 warmup rounds, with shuffled order. The single-CPU run used logical CPU 4. The two-CPU run allowed 4 and 8, on separate physical cores of a AMD Ryzen 7 5700U with Radeon Graphics. CPU time sums user and system time across all threads. Compilation was outside the measurements.

Under the two-core budget, the same Vita source ran **1.96× faster** with the experimental flag. The default C and Rust rows show the timing obtained from ordinary sequential source under the same affinity. The explicit parallel rows compare all three with one extra worker and the same midpoint split. These measurements cover the range-count workload only.

[Reproduction commands and sources](../../auto-parallel/README.md) · [Raw wall and CPU time samples, compiler flags and machine details](range-count.json)
