# Counting primes through 100,000,000

Vita at `58e6490` counted 5,761,455 primes in **55.54 ms** on average. The same odd-only segmented algorithm took 74.97 ms in Clang C and 147.86 ms in Rust with checked integer overflow. Every executable used 32,768 candidate positions per segment, ran on one logical CPU, accepted the limit at runtime and printed its count. The standard benchmark used five warmups, 30 timed invocations, three peak-RSS measurements and ten perf repetitions. [Timing, memory and CPU counters](sieve/README.md)

The compiler stores private integer arrays densely, narrows flag storage when it proves the values fit, and hoists checks out of eligible counting and strided writing loops. Runtime guards send unproven inputs down the original checked path. The sources in all three languages store one flag per odd candidate. The C and Rust source flag types are 32-bit integers.

## Additional compiler and representation comparisons

A second run used logical CPU 4, shuffled execution order within each round, and timed 30 whole-process invocations after five warmup rounds. The explicit byte/grouped variants also give C and Rust one-byte flags and group four stores in their source. Rust with unchecked overflow keeps safe array indexing. All cases printed 5,761,455. Individual times, compiler versions, flags and source diffs are in [controls.json](controls.json).

| Toolchain and source | Mean (ms) | Median (ms) |
|---|---:|---:|
| Vita | 48.06 | 46.94 |
| Clang | 66.12 | 66.95 |
| GCC | 78.60 | 76.92 |
| Rust checked | 159.85 | 155.34 |
| Rust unchecked overflow | 56.47 | 55.24 |
| Clang byte flags + grouped stores | 56.10 | 54.11 |
| GCC byte flags + grouped stores | 52.90 | 51.29 |
| Rust byte flags + grouped stores | 117.15 | 115.53 |

Timings are specific to the Ryzen 7 5700U workstation, compiler settings and input. The machine was in use during the measurements. Different run orders and logical cores produced different absolute timings. The suite also measures the original full-candidate sieve, which uses 4,096 flags, scans even numbers and recalculates crossing positions per segment. On that original algorithm, the 30-run means were 652.96 ms for Vita, 499.08 ms for C, and 734.33 ms for checked Rust.

## Reproduce the primary run

```sh
cargo build --release --offline --bin vitac
python3 benchmarks/native/run.py --case sieve-odd=100000000 --odd-segment 32768 \
    --case sieve=100000000 --cpu 8 --output /tmp/vita-sieve-results
```
