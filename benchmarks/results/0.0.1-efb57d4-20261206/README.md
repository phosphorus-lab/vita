# Local strings and packed compound updates

Compared 0898b9a with efb57d4 on an AMD Ryzen 7 5700U running x86-64 Linux and clang version 23.1.4. Both compilers used identical source and stdlib. Times include process startup and are medians of eight alternating runs of native binaries built at `-O2`. Three preceding RSS measurements warmed each executable. Sequential runs used CPU 12. The parallel case used CPUs 12 and 14. Output matched between compilers for all cases. All counted cases had matching malloc and non-null free counts.

| Workload | Before (ms) | After (ms) | Change | Malloc calls before → after | User instructions, millions before → after |
|---|---:|---:|---:|---:|---:|
| tree | 132.28 | 133.93 | +1.3% | 1,310,731 → 1,310,731 | 560.9 → 560.9 |
| list | 130.15 | 127.63 | -1.9% | 1,000,016 → 1,000,016 | 584.3 → 584.3 |
| matmul | 72.96 | 73.37 | +0.6% | 272,105 → 272,105 | 269.3 → 269.3 |
| quicksort | 251.15 | 251.09 | <0.1% | 987,174 → 987,174 | 2181.5 → 2181.5 |
| alias | 7.82 | 7.78 | -0.5% | 100,013 → 80,013 | 60.7 → 58.8 |
| row-detach | 1.04 | 1.08 | +3.2% | 1,097 → 1,097 | 2.9 → 2.9 |
| mixed-rows | 1.23 | 1.19 | -2.9% | 784 → 784 | 2.9 → 2.9 |
| row-scan | 4.32 | 4.28 | -0.9% | 2,186 → 2,186 | 36.9 → 36.9 |
| packed-row | 1.23 | 1.16 | -6.4% | 10 → 10 | 2.7 → 2.7 |
| repeat-small | 0.85 | 0.82 | -3.2% | 10 → 10 | 0.2 → 0.2 |
| repeat-large | 0.85 | 0.83 | -2.9% | 10 → 10 | 0.2 → 0.2 |
| read-literal | 4.44 | 4.34 | -2.4% | 16 → 16 | 52.6 → 52.6 |
| read-repeat | 3.82 | 3.83 | +0.1% | 13 → 13 | 43.8 → 43.8 |
| read-sparse | 8.21 | 8.14 | -0.8% | 19 → 19 | 105.3 → 105.3 |
| format | 17.24 | 12.81 | -25.7% | 1,000,007 → 500,007 | 227.9 → 169.9 |
| replace | 21.84 | 21.51 | -1.5% | 600,010 → 600,010 | 287.2 → 287.2 |
| slice | 20.89 | 20.57 | -1.5% | 1,000,010 → 1,000,010 | 287.4 → 287.4 |
| write | 10.00 | 9.96 | -0.4% | 46,884 → 46,884 | 30.4 → 30.4 |
| compound | 61.89 | 9.84 | -84.1% | 671,890 → 46,890 | 451.9 → 36.6 |
| compound-shared | 61.23 | 61.41 | +0.3% | 671,887 → 671,887 | 444.8 → 441.3 |
| write-sparse | 3.86 | 3.69 | -4.4% | 46,884 → 46,884 | 21.2 → 21.2 |
| parallel | 7.56 | 8.01 | +6.0% | — | 2.1 → 2.1 |
| map-fold | 9.79 | 9.74 | -0.4% | 15 → 15 | 123.2 → 123.2 |

The compound cases perform 500,000 checked additions. Both capture the first element before writing. The ordinary case prints 2 for the captured binding, and the shared case prints 5. The format case uses 500,000 newly formatted local strings. Retaining the cell for a shared binding and releasing the string buffer at the last use are both part of the correctness checks.

The ordinary compound loop ran 6.29 times as fast. The string format loop requested 34,000,217 bytes, down from 50,000,217. The slice and replace programs kept their original allocation counts. The parallel case took 6.0% longer in the full suite. Repeating that case alone for 30 alternating pairs gave medians of 7.70 and 7.60 ms, so the slowdown did not reproduce. [Parallel repeat samples](parallel-repeat.json)

## Nested row scan

We isolated the earlier row-scan instruction increase using native executables built directly from emitted LLVM IR with `clang -O2 -fno-pie -no-pie`. Each executable scanned the same ordinary row 4,096 times and printed 5,252,096. Counts are the mean of five executions per variant with `taskset -c 12 perf stat -r 5 -e instructions:u,cycles:u`.

| Variant | User instructions (million) | User cycles (million) |
|---|---:|---:|
| cd1da7d | 28.03 | 13.47 |
| 0898b9a | 36.94 | 13.53 |
| 0898b9a, unroll the ordinary contiguous inner loop twice | 30.47 | 13.36 |
| 0898b9a, always use the generic scan span | 27.98 | 13.41 |

In the disassembly the older ordinary-row loop adds two elements per back edge. The newer loop adds one. For the third row we attached LLVM loop metadata `llvm.loop.unroll.count = 2` to that inner loop. This recovered 6.47 million of the 8.91 million additional instructions while preserving the order of floating-point addition. For the fourth row we made `__vita_packed_scan_span` return a null raw pointer, zero stride and the remaining leaf length at every call. This let Clang simplify the consumer as well as removing dispatch. These probes apply only to the diagnostic binaries. The small cycle differences do not establish a speedup across layouts.

[Raw paired samples](samples.json) · [Baseline list and tree allocation profiles](allocation-sites.md)

## Reproduce

```sh
python3 benchmarks/abstractions/run.py --before "$BEFORE/target/release/vitac" --before-stdlib "$BEFORE/planets" \
    --after "$AFTER/target/release/vitac" --after-stdlib "$AFTER/planets" \
    --cpu 12 --parallel-cpus 12,14 --runs 8 --perf --output samples.json
```
