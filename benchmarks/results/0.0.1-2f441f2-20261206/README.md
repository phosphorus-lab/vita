# Scalar updates after record construction

An ordinary checked update can detach a previously captured scalar by encoding its old value in the record. This preserves the cell for the updating binding. The native compiler checks the actual field pointer, reference count and representable payload at runtime. The same rule applies to an ordinary record and to the record payload of an enum.

We compared b02e4d9 and the compiler from 2f441f2. Each compiler built the same sources and stdlib at native `-O2`. The machine was an AMD Ryzen 7 5700U with x86-64 Linux and clang version 23.1.4. Reported times are medians from eight alternating measurements including process startup after three warmups. Sequential executables ran on CPU 12 and the parallel workload used CPUs 12 and 14. Each workload produced the same output with both compilers. Every single-thread case freed as many allocations as it made.

| Workload | Before (ms) | After (ms) | Malloc calls before → after | User instructions, millions before → after |
|---|---:|---:|---:|---:|
| tree | 139.50 | 139.47 | 1,310,731 → 1,310,731 | 560.9 → 560.9 |
| list | 138.36 | 96.35 | 1,000,016 → 500,017 | 584.3 → 431.8 |
| matmul | 75.46 | 75.71 | 272,105 → 272,105 | 269.3 → 269.3 |
| quicksort | 262.36 | 263.78 | 987,174 → 987,174 | 2181.5 → 2181.5 |
| alias | 8.18 | 8.21 | 80,013 → 80,013 | 58.8 → 58.8 |
| record-capture | 29.66 | 20.58 | 2,000,008 → 1,000,008 | 339.2 → 263.2 |
| row-detach | 1.18 | 1.27 | 1,097 → 1,097 | 2.9 → 2.9 |
| mixed-rows | 1.31 | 1.25 | 784 → 784 | 2.9 → 2.9 |
| row-scan | 4.55 | 4.48 | 2,186 → 2,186 | 36.9 → 36.9 |
| packed-row | 1.22 | 1.26 | 10 → 10 | 2.7 → 2.7 |
| repeat-small | 0.83 | 0.82 | 10 → 10 | 0.2 → 0.2 |
| repeat-large | 0.82 | 0.84 | 10 → 10 | 0.2 → 0.2 |
| read-literal | 4.65 | 4.60 | 16 → 16 | 52.6 → 52.6 |
| read-repeat | 4.00 | 3.91 | 13 → 13 | 43.8 → 43.8 |
| read-sparse | 8.67 | 8.74 | 19 → 19 | 105.3 → 105.3 |
| format | 13.20 | 13.11 | 500,007 → 500,007 | 169.9 → 169.9 |
| replace | 22.66 | 22.41 | 600,010 → 600,010 | 287.2 → 287.2 |
| slice | 21.14 | 21.03 | 1,000,010 → 1,000,010 | 287.4 → 287.4 |
| write | 10.46 | 10.71 | 46,884 → 46,884 | 30.4 → 30.4 |
| compound | 10.35 | 10.64 | 46,890 → 46,890 | 36.6 → 36.6 |
| compound-shared | 63.67 | 63.41 | 671,887 → 671,887 | 441.3 → 441.3 |
| write-sparse | 4.31 | 3.82 | 46,884 → 46,884 | 21.2 → 21.2 |
| parallel | 7.64 | 7.90 | — | 2.1 → 2.1 |
| map-fold | 9.89 | 9.84 | 15 → 15 | 123.2 → 123.2 |

The list workload builds, traverses and releases 500,000 linked nodes. A separate one-million-node run made 2,000,016 allocations for 216,000,547 requested bytes before this change and 1,000,017 allocations for 184,000,579 bytes after it. Both printed 333333833333500000 and freed all allocations. The record-capture workload creates one million ordinary records, updates the sequence number and reads both fields into a checksum.

The largest relative slowdown in the paired suite was row-detach (1.18 to 1.27 ms). In 30 further alternating measurements its medians were 0.93 and 0.95 ms. [Row-detach repeat measurements](row-repeat.json)

[Raw timing, hardware counter, allocation and peak RSS samples](samples.json)

## Reproduce

Use the two release compilers and their respective stdlib source directories. The new benchmark workload is present from 517f871 onwards.

```sh
python3 benchmarks/abstractions/run.py --before "$BEFORE/target/release/vitac" --before-stdlib "$BEFORE/planets" \
    --after "$AFTER/target/release/vitac" --after-stdlib "$AFTER/planets" \
    --cpu 12 --parallel-cpus 12,14 --runs 8 --perf --output samples.json
```
