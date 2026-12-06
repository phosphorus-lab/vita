# Native abstraction costs

Compared `4d95b0a` with `31f6daa` on an AMD Ryzen 7 5700U, x86-64 Linux and clang version 23.1.4. Each binary ran the same Vita source with its compiler's matching standard library. Both binaries used whole-program LLVM IR compiled at `-O2`. PGO and LTO were disabled.

Times are medians of eight alternating runs, including process startup. The three GNU time processes before timing supplied the RSS readings and warmed each binary. Sequential runs were pinned to CPU 12. The parallel case enabled the experimental dispatcher in both compilers and used CPUs 12 and 14. All timed and instrumented runs returned the same checksum for each workload across both revisions.

| Workload | Input | Previous (ms) | Current (ms) | Change in time | Previous → current malloc calls | Previous → current peak RSS (KiB) |
|---|---|---:|---:|---:|---:|---:|
| tree | 17 | 163.26 | 140.72 | -13.8% | 1,835,018 → 1,310,731 | 112,960 → 88,264 |
| list | 500000 | 164.17 | 133.05 | -19.0% | 2,000,017 → 1,500,016 | 142,896 → 119,496 |
| matmul | 256 | 103.06 | 110.27 | +7.0% | 279,273 → 279,273 | 10,944 → 10,824 |
| quicksort | 250000 | 260.31 | 262.23 | +0.7% | 987,174 → 987,174 | 19,400 → 19,520 |
| alias | 20000 | 9.92 | 10.04 | +1.2% | 100,013 → 100,013 | 2,336 → 2,248 |
| packed-row | 500000 | 55.73 | 14.23 | -74.5% | 532,776 → 49,160 | 34,824 → 4,236 |
| replace | replace 100000 | 378.60 | 31.05 | -91.8% | 16,855,570 → 600,010 | 2,248 → 2,248 |
| slice | slice 500000 | 63.98 | 58.56 | -8.5% | 2,000,010 → 1,000,010 | 2,248 → 2,248 |
| write | 500000 | 96.74 | 42.39 | -56.2% | 1,049,155 → 696,613 | 51,212 → 36,296 |
| parallel | 300 | 12.17 | 9.35 | -23.2% | — | 2,572 → 2,572 |
| map-fold | 500000 | 133.01 | 79.05 | -40.6% | 2,549,165 → 1,696,620 | 51,528 → 36,552 |

Calls are counted in a separate single-threaded executable linked with malloc/free wrappers. All counted allocations had matching frees. The parallel case uses uninstrumented binaries. RSS is the largest of three observations. [Individual samples and checksums](samples.json) include requested bytes, CPU affinity and compiler hashes.

The repeated-row test scans a runtime-sized f64 array. The matrix test fills rows via nested writes before doing the dot products. These exercise different layout choices. The write test assigns fresh scalar values across an array, and the parallel test fills a private dense destination. The text workloads include formatting the input on each iteration. The tree and list keep the original shared scalar bindings.

The largest time reduction was in string replacement. The largest peak RSS reduction was in the repeated f64 row, from 34,824 to 4,236 KiB. The median matrix multiplication time increased by 7.0% with the same allocation count. Quicksort and alias medians increased by 0.7% and 1.2%. These figures describe this CPU and input size.

## Reproduce

Build both revisions in separate checkouts with `cargo build --release --offline --bin vitac`. From the current checkout run the following, setting the shell variables to those two checkout roots and selecting CPU IDs available on your machine.

```sh
python3 benchmarks/abstractions/run.py \
    --before "$BEFORE/target/release/vitac" --before-stdlib "$BEFORE/planets" \
    --after "$AFTER/target/release/vitac" --after-stdlib "$AFTER/planets" \
    --cpu 12 --parallel-cpus 12,14 --runs 8 --output /tmp/vita-abstractions.json
```
