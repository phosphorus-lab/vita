# Array layout, closure and formatting benchmarks

Compared `7e3de0c` with `2e3ac01` on an AMD Ryzen 7 5700U, x86-64 Linux, clang version 23.1.4. Both native binaries for each workload used identical Vita source and LLVM compiled at `-O2`. The standard library sources are identical in both revisions.

Wall time is the median of eight alternating runs after three warmups, including process startup. Sequential cases ran on CPU 12. Both parallel binaries had access to CPUs 12 and 14. Every run returned the same checksum as the previous compiler. Allocator counts were collected separately. All counted mallocs had matching frees.

| Workload | Before (ms) | After (ms) | Time change | Malloc calls before → after | Requested MiB before → after |
|---|---:|---:|---:|---:|---:|
| tree | 130.95 | 132.28 | +1.0% | 1,310,731 → 1,310,731 | 82.00 → 82.00 |
| list | 127.57 | 128.40 | +0.6% | 1,500,016 → 1,000,016 | 99.18 → 103.00 |
| matmul | 95.41 | 73.38 | -23.1% | 279,273 → 272,105 | 10.53 → 10.31 |
| quicksort | 253.64 | 254.04 | +0.2% | 987,174 → 987,174 | 34.13 → 34.13 |
| alias | 9.37 | 10.25 | +9.4% | 100,013 → 100,013 | 3.20 → 3.20 |
| row-detach | 5.64 | 6.00 | +6.3% | 201,097 → 201,097 | 15.92 → 15.92 |
| mixed-rows | 46.48 | 7.46 | -83.9% | 533,577 → 49,933 | 23.92 → 1.66 |
| row-scan | 38.29 | 4.77 | -87.5% | 2,188 → 2,186 | 0.10 → 0.10 |
| packed-row | 13.98 | 5.28 | -62.3% | 49,160 → 49,159 | 1.63 → 1.63 |
| replace | 31.78 | 23.55 | -25.9% | 600,010 → 600,010 | 34.79 → 34.79 |
| slice | 59.02 | 20.75 | -64.8% | 1,000,010 → 1,000,010 | 98.23 → 98.23 |
| write | 41.27 | 41.90 | +1.5% | 696,613 → 696,613 | 29.01 → 29.01 |
| parallel | 8.02 | 7.63 | -4.9% | — | — |
| map-fold | 75.99 | 25.10 | -67.0% | 1,696,620 → 549,163 | 59.53 → 16.88 |

The map-fold benchmark performs one transform and one combine per item. At 500,000 items this revision removed 1,147,457 allocations. Both text workloads format fresh input on each iteration, so their wall times include formatting as well as replacement or slicing. The largest measured increases in median time were 9.4% in the alias workload and 6.3% in sparse row detachment, with unchanged allocation counts.

## Matrix phases

An additional pair of binaries measured time inside the process with a monotonic clock. Each of ten alternating runs after two warmups used a 256 × 256 matrix and returned checksum 4227580653. Matrix setup constructs the row trees. Filling assigns their input values. Multiplication includes the dot products and weighted checksum accumulation. The subsequent conversion and printing of the checksum are outside these phase timings.

| Phase | Before (ms) | After (ms) |
|---|---:|---:|
| setup | 6.81 | 6.10 |
| fill | 5.01 | 3.88 |
| multiply | 78.17 | 58.09 |

The mixed-row workload writes a matrix and scans a separately allocated read-only f64 array in the same program. The row-detach workload changes one element per copy of a shared row. The row-scan workload holds its first index invariant across each scan. All three retain live data in their checksum. The list uses an enum containing a fresh record. Each coalesced pair adds an eight-byte lifetime counter, which contributes to the increase in requested bytes.

[Per-run timings, peak RSS, allocation counts and compiler hashes](samples.json) · [Matrix phase samples in nanoseconds](phases.json)

## Reproduce

Build both checkouts with `cargo build --release --offline --bin vitac`. From the current revision, set BEFORE and AFTER to the two checkout roots and select CPU IDs available on your machine.

```sh
python3 benchmarks/abstractions/run.py \
    --before "$BEFORE/target/release/vitac" --before-stdlib "$BEFORE/planets" \
    --after "$AFTER/target/release/vitac" --after-stdlib "$AFTER/planets" \
    --cpu 12 --parallel-cpus 12,14 --runs 8 --output /tmp/vita-abstractions-round2.json
python3 benchmarks/abstractions/matrix-phases.py \
    --before "$BEFORE/target/release/vitac" --after "$AFTER/target/release/vitac" \
    --cpu 12 --size 256 --runs 10
```
