# Native array and scalar loop benchmarks

Compared `2316cf3` with `966a173` on an AMD Ryzen 7 5700U, x86-64 Linux, clang version 23.1.4. Each pair compiled the same Vita source and stdlib with LLVM at `-O2`. The table shows median process wall time across eight alternating runs after three warmups. Sequential cases ran on CPU 12 and the parallel case used CPUs 12 and 14. Checksums matched at both revisions. The single-thread allocation tracer also verified that every counted allocation had a matching free.

| Workload | Before (ms) | After (ms) | Time change | Malloc calls before → after |
|---|---:|---:|---:|---:|
| tree | 128.53 | 128.03 | -0.4% | 1,310,731 → 1,310,731 |
| list | 123.91 | 125.46 | +1.3% | 1,000,016 → 1,000,016 |
| matmul | 68.90 | 69.40 | +0.7% | 272,105 → 272,105 |
| quicksort | 242.88 | 242.34 | -0.2% | 987,174 → 987,174 |
| alias | 9.66 | 9.19 | -4.9% | 100,013 → 100,013 |
| row-detach | 5.62 | 1.00 | -82.2% | 201,097 → 1,097 |
| mixed-rows | 6.49 | 2.69 | -58.6% | 49,933 → 784 |
| row-scan | 4.32 | 4.33 | +0.2% | 2,186 → 2,186 |
| packed-row | 4.94 | 2.61 | -47.1% | 49,159 → 10 |
| repeat-small | 0.67 | 0.67 | +0.1% | 10 → 10 |
| repeat-large | 6.52 | 0.88 | -86.5% | 98,311 → 10 |
| replace | 22.29 | 22.57 | +1.2% | 600,010 → 600,010 |
| slice | 20.08 | 20.01 | -0.3% | 1,000,010 → 1,000,010 |
| write | 39.28 | 34.63 | -11.8% | 696,613 → 546,882 |
| parallel | 7.96 | 7.70 | -3.3% | — |
| map-fold | 24.49 | 9.74 | -60.2% | 549,163 → 15 |

The repeat workloads create a packed array of runtime length, print its length, and read its final element. At one million elements the requested memory fell from 3,408,135 to 367 bytes. Median peak RSS went from 6,840 to 2,224 KiB. Subsequent lookup and materialization costs depend on how many positions a program subsequently references or writes. Timings include process startup, which accounts for much of the small repeat test.

## Inline and cached array lengths

The alias benchmark takes a shallow copy, changes one position and scans both arrays. This comparison uses 100,000 outer iterations. The local variant evaluates `n = copy.len()` immediately before the inner loop. Each executable ran on CPU 12 and returned checksum 514348. Timing and user-mode hardware counters were sampled separately. The scan column reports whether the compiler emitted its verified leaf traversal.

| Compiler and condition | Leaf scan | Median (ms) | Million instructions | Million cycles |
|---|---|---:|---:|---:|
| before-inline | false | 43.63 | 631.6 | 162.7 |
| before-local | true | 36.14 | 423.3 | 132.7 |
| after-inline | true | 42.12 | 556.0 | 155.0 |
| after-local | true | 42.42 | 556.0 | 154.8 |

Both source forms now enter the leaf scan and retire 556 million user-mode instructions. The inline form previously retired 632 million. The previously hand-cached form retired 423 million and remains faster at the earlier revision. These measurements compare the complete compilers and include the changes to packed reads.

[Full timings, peak RSS, allocation counts and compiler hashes](samples.json) · [Per-run instruction and cycle counts](bounds.json)

## Reproduce

Build each checkout with `cargo build --release --offline --bin vitac`. Set BEFORE and AFTER to their respective repo roots. Select CPU IDs available on the host. The second command requires access to hardware counters through Linux perf.

```sh
python3 benchmarks/abstractions/run.py \
    --before "$BEFORE/target/release/vitac" --before-stdlib "$BEFORE/planets" \
    --after "$AFTER/target/release/vitac" --after-stdlib "$AFTER/planets" \
    --cpu 12 --parallel-cpus 12,14 --runs 8 --output /tmp/vita-allocations.json
python3 benchmarks/abstractions/scan-bounds.py \
    --before "$BEFORE/target/release/vitac" --before-stdlib "$BEFORE/planets" \
    --after "$AFTER/target/release/vitac" --after-stdlib "$AFTER/planets" \
    --cpu 12 --runs 8 --output /tmp/vita-scan-bounds.json
```
