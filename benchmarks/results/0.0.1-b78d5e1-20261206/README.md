# Enum and record allocation in return expressions

Compared 353158d and b78d5e1 on an AMD Ryzen 7 5700U with x86-64 Linux and clang version 23.1.4. Both compilers used the same Vita source and stdlib. In the recursive constructor the old LLVM IR allocated the record and then the variant after evaluating the arm. In the candidate IR the constructor emits `__vita_enum_record_new(3)` after evaluating the fields. Its map and payload have independent identities and release counts. A separately held payload continues to use its existing allocation.

## Tree phases at depth 19

The medians below are from 12 alternating native executions per compiler after three warmups on CPU 12. Timestamps come from the program's monotonic clock. The read phase computes the same checksum of 549755289600 on 1,048,575 nodes. A final use of the tree after the read timestamp keeps its storage alive until the release phase.

| Phase | Before (ms) | After (ms) | Time change |
|---|---:|---:|---:|
| Build | 227.17 | 217.77 | -4.1% |
| Read | 122.69 | 117.26 | -4.4% |
| Release | 154.85 | 147.76 | -4.6% |

In a separate instrumented run we wrapped the four monotonic clock reads and counted allocations and frees between them. The baseline and candidate both made five non-null frees between the second and third timestamps. They made 4,194,306 and 3,145,731 non-null frees respectively between the third and fourth, confirming where the tree was released. Timing samples use ordinary executables without counter wrappers. [Clock-window counter used for validation](phase-counts.c)

The original, uninstrumented depth-19 benchmark made 5,242,891 allocations before and 4,194,316 after. Requested bytes **increased** from 343,933,142 to 352,321,742. The joint allocation carries an eight-byte lifetime counter for each of the 1,048,575 pairs. Both runs freed every allocation. Requested bytes measure allocator traffic over the process lifetime. Median peak RSS over five alternating runs of the uninstrumented executable was 338.2 MiB before and 338.2 MiB after. [Peak RSS samples](peak-rss.json)

## Native suite

The tree workload in this suite uses depth 17. Times are medians of eight alternating paired runs of native `-O2` executables, including startup, after three warmups. Output matched in all 24 workloads. Each single-thread case balanced allocations and frees. Sequential workloads ran on CPU 12, and the parallel case used CPUs 12 and 14.

| Workload | Before (ms) | After (ms) | Time change | Malloc calls before → after |
|---|---:|---:|---:|---:|
| tree | 132.25 | 124.13 | -6.1% | 1,310,731 → 1,048,588 |
| list | 91.66 | 91.59 | -0.1% | 500,017 → 500,017 |
| matmul | 68.57 | 70.77 | +3.2% | 272,105 → 272,105 |
| quicksort | 252.61 | 247.84 | -1.9% | 987,174 → 987,174 |
| alias | 8.11 | 8.01 | -1.2% | 80,013 → 80,013 |
| record-capture | 20.08 | 20.17 | +0.4% | 1,000,008 → 1,000,008 |
| row-detach | 1.04 | 1.10 | +5.4% | 1,097 → 1,097 |
| mixed-rows | 1.23 | 1.23 | +0.2% | 784 → 784 |
| row-scan | 4.39 | 4.33 | -1.2% | 2,186 → 2,186 |
| packed-row | 1.22 | 1.16 | -4.8% | 10 → 10 |
| repeat-small | 0.79 | 0.78 | -1.1% | 10 → 10 |
| repeat-large | 0.79 | 0.78 | -1.1% | 10 → 10 |
| read-literal | 4.54 | 4.49 | -1.2% | 16 → 16 |
| read-repeat | 3.94 | 3.97 | +0.9% | 13 → 13 |
| read-sparse | 8.72 | 8.48 | -2.8% | 19 → 19 |
| format | 12.69 | 12.55 | -1.1% | 500,007 → 500,007 |
| replace | 21.71 | 21.90 | +0.9% | 600,010 → 600,010 |
| slice | 21.05 | 21.66 | +2.9% | 1,000,010 → 1,000,010 |
| write | 9.80 | 9.90 | +1.0% | 46,884 → 46,884 |
| compound | 9.97 | 9.93 | -0.4% | 46,890 → 46,890 |
| compound-shared | 61.63 | 61.79 | +0.3% | 671,887 → 671,887 |
| write-sparse | 3.92 | 3.72 | -5.1% | 46,884 → 46,884 |
| parallel | 7.65 | 7.41 | -3.2% | — |
| map-fold | 9.87 | 9.78 | -0.8% | 15 → 15 |

Matrix multiplication and row-detach took 3.2% and 5.4% longer in this sample. For both controls the compilers emitted byte-for-byte identical LLVM IR.

[Phase samples](phases.json) · [Allocation counts](counts.json) · [Suite timings, hardware counters and peak RSS](samples.json)

## Reproduce

```sh
VITA_STDLIB="$PWD/planets" python3 benchmarks/native/phases.py --case tree \
    --size 19 --runs 12 --warmups 3 --cpu 12 \
    --baseline-vitac "$BEFORE/target/release/vitac" --vitac "$AFTER/target/release/vitac"
python3 benchmarks/abstractions/run.py --before "$BEFORE/target/release/vitac" --before-stdlib "$BEFORE/planets" \
    --after "$AFTER/target/release/vitac" --after-stdlib "$AFTER/planets" \
    --cpu 12 --parallel-cpus 12,14 --runs 8 --perf --output samples.json
```
