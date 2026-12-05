# Range-count scaling through eight physical cores

Vita compiler `1551f3f`, input range `0..100,000,000`, modulus `32749`. Every native binary returned the independently checked count `3,945,151`.

| Threads | Vita auto, ms | C, ms | Rust, ms | Vita speedup | Vita CPU time, ms |
|---:|---:|---:|---:|---:|---:|
| 1 | 757.6 | 743.1 | 741.5 | 1.00× | 752.5 |
| 2 | 383.0 | 383.2 | 386.5 | 1.98× | 740.4 |
| 4 | 195.3 | 197.3 | 196.1 | 3.88× | 744.2 |
| 8 | 101.3 | 101.1 | 102.5 | 7.48× | 756.8 |

Times are medians of 9 timed runs per configuration after 2 warmup rounds, with shuffled execution order. The same opt-in Vita binary ran in every row. At one CPU it used the checked serial loop. At larger budgets C used pthreads and Rust used scoped threads, including the caller in all three thread counts. CPU time sums user and system time across threads.

Each budget used the first N of logical CPUs 0, 2, 4, 6, 8, 10, 12, 14, on distinct physical cores of the AMD Ryzen 7 5700U with Radeon Graphics. With access to all eight cores, ordinary sequential Vita, C and Rust took 756.7, 741.9 and 742.0 ms respectively. The times describe this workload and host.

Reproduce from the repo root.

```sh
cargo build --offline --release --bin vitac
python3 benchmarks/auto-parallel/run.py --cpus 0,2,4,6,8,10,12,14 --runs 9 --warmup 2 --output /tmp/range-count.json
```

[Benchmark sources and rules](../../auto-parallel/README.md) · [All raw samples and toolchain details](range-count.json)
