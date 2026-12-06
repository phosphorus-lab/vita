# Packed writes, array scans, string ranges and nested traversal

Compared `cd1da7d` with `3e9a745` on an AMD Ryzen 7 5700U, x86-64 Linux, using clang version 23.1.4. Each pair used identical Vita sources and stdlib. Clang compiled native executables at `-O2`. Times below are medians of eight alternating runs, including process startup, after three warmups per binary. Sequential workloads ran on CPU 12 and parallel workloads on CPUs 12 and 14. Each hardware counter sample came from a separate run with Linux perf. Output checksums matched for every pair. The allocation tracer counted matching allocations and frees on every single-thread case.

| Workload | Before (ms) | After (ms) | Time change | Malloc calls before → after | Million user instructions before → after |
|---|---:|---:|---:|---:|---:|
| tree | 136.75 | 135.63 | -0.8% | 1,310,731 → 1,310,731 | 560.1 → 560.9 |
| list | 133.50 | 133.99 | +0.4% | 1,000,016 → 1,000,016 | 583.3 → 584.3 |
| matmul | 75.11 | 77.67 | +3.4% | 272,105 → 272,105 | 267.1 → 269.3 |
| quicksort | 261.54 | 265.30 | +1.4% | 987,174 → 987,174 | 2197.1 → 2181.5 |
| alias | 9.46 | 8.34 | -11.8% | 100,013 → 100,013 | 111.3 → 60.7 |
| row-detach | 1.07 | 1.02 | -4.5% | 1,097 → 1,097 | 2.9 → 2.9 |
| mixed-rows | 2.73 | 1.27 | -53.4% | 784 → 784 | 18.4 → 2.9 |
| row-scan | 4.42 | 4.48 | +1.3% | 2,186 → 2,186 | 28.0 → 36.9 |
| packed-row | 2.70 | 1.29 | -52.4% | 10 → 10 | 18.2 → 2.7 |
| repeat-small | 0.86 | 0.83 | -4.2% | 10 → 10 | 0.2 → 0.2 |
| repeat-large | 0.82 | 0.84 | +2.6% | 10 → 10 | 0.2 → 0.2 |
| read-literal | 9.85 | 4.62 | -53.1% | 16 → 16 | 112.4 → 52.6 |
| read-repeat | 8.30 | 4.10 | -50.6% | 13 → 13 | 106.3 → 43.8 |
| read-sparse | 22.43 | 8.54 | -61.9% | 20 → 19 | 235.7 → 105.3 |
| format | 17.73 | 17.58 | -0.8% | 1,000,007 → 1,000,007 | 227.9 → 227.9 |
| replace | 24.25 | 22.58 | -6.9% | 600,010 → 600,010 | 287.2 → 287.2 |
| slice | 21.25 | 21.50 | +1.2% | 1,000,010 → 1,000,010 | 284.4 → 287.4 |
| write | 36.05 | 10.50 | -70.9% | 546,882 → 46,884 | 204.0 → 30.4 |
| write-sparse | 5.14 | 3.91 | -24.0% | 62,509 → 46,884 | 26.8 → 21.2 |
| parallel | 7.84 | 7.60 | -3.1% | — | 2.1 → 2.1 |
| map-fold | 10.10 | 10.00 | -1.0% | 15 → 15 | 121.7 → 123.2 |

The largest repeatable instruction increase in these samples was the nested row-scan workload, from 28.0 million to 36.9 million. Its median wall time increased by 1.3%. Matrix multiplication took 3.4% longer on this machine. The gains from reading packed spans depend on which storage representation reaches the scan.

The write workloads initialize a repeat of 500,000 elements. The sequential loop overwrites 499,998 elements. The sparse loop overwrites one element every 32 positions. Values previously captured through an element reference keep their identity across a subsequent ordinary write. The direct packed read cases sum 64 elements 100,000 times. They exercise a literal with consecutive numeric values, a pristine repeat, and a literal with one detached write and one shared write.

The format control produces the same formatted text as the slice workload on each iteration. It consumes the formatted byte length directly. At 500,000 iterations the requested bytes for the slice workload changed from 103,000,387 to 50,000,281. The format-only case changed from 103,000,270 to 50,000,217. The older compiler already consumed these temporary slices without a separate slice allocation. Both profiles still allocate the formatted result and its cell. The small fixed difference between workloads includes command-line setup.

## Scan condition

The alias workload with 100,000 outer iterations returned 514348. Both forms run the verified leaf scan. The local variant caches the array length in the Vita source.

| Compiler and bound | Median (ms) | Million instructions | Million cycles |
|---|---:|---:|---:|
| before-inline | 44.92 | 556.0 | 153.9 |
| before-local | 44.61 | 556.0 | 154.1 |
| after-inline | 37.71 | 302.8 | 137.5 |
| after-local | 36.91 | 302.8 | 137.9 |

## Quicksort phases

For 1,000,000 items each native executable produced checksum 449461445. The program timed its setup/fill, sort and checksum loops using the monotonic clock. These in-process timings exclude process startup and final printing.

| Phase | Before (ms) | After (ms) |
|---|---:|---:|
| setup_fill | 92.38 | 101.87 |
| sort | 1053.38 | 1026.76 |
| checksum | 36.15 | 35.59 |

[All timing, allocation, RSS and hardware counter samples](samples.json) · [Scan-bound comparisons](bounds.json) · [In-process sort phases](quicksort.json)

## Reproduce

Build both revisions with `cargo build --release --offline --bin vitac`. Set BEFORE and AFTER to the respective checkout roots. Choose CPU IDs available on the host. Hardware counters require perf access. Omit `--perf` from the first command for wall time and the allocation measurements alone.

```sh
python3 benchmarks/abstractions/run.py \
    --before "$BEFORE/target/release/vitac" --before-stdlib "$BEFORE/planets" \
    --after "$AFTER/target/release/vitac" --after-stdlib "$AFTER/planets" \
    --runs 8 --perf --cpu 12 --parallel-cpus 12,14 --output /tmp/packed.json
python3 benchmarks/abstractions/scan-bounds.py \
    --before "$BEFORE/target/release/vitac" --before-stdlib "$BEFORE/planets" \
    --after "$AFTER/target/release/vitac" --after-stdlib "$AFTER/planets" \
    --cpu 12 --runs 8 --output /tmp/scan.json
python3 benchmarks/native/quicksort-phases.py \
    --baseline-vitac "$BEFORE/target/release/vitac" --vitac "$AFTER/target/release/vitac" \
    --size 1000000 --warmups 2 --runs 9 --cpu 12
```
