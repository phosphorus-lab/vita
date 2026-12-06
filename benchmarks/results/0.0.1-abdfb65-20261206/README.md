# Native aggregate allocation and array traversal

Compared clean builds of Vita at `1714820` and `abdfb65` with Clang 23.1.4 on a Ryzen 7 5700U pinned to logical CPU 12. All executables used one thread, the same source input within each language, and `-O2`. Vita used whole-program LLVM emission with its normal arithmetic and bounds checks. C used the suite implementation with `-ffp-contract=off`. All three checksums matched per workload.

| Workload | Input | Previous Vita | Current Vita | C | Change in Vita time |
|---|---:|---:|---:|---:|---:|
| Binary tree | Depth 17 | 172.03 ms | 141.90 ms | 12.74 ms | −17.5% |
| Linked list | 500,000 nodes | 173.28 ms | 141.01 ms | 19.04 ms | −18.6% |
| Matrix multiplication | 256 × 256 | 181.25 ms | 92.68 ms | 12.70 ms | −48.9% |

Times are medians of nine runs, including process startup. Each binary ran three times beforehand for peak RSS. Within each group of timed runs the execution order rotated across implementations. Allocation counters ran separately. Individual timings, checksums, counts and RSS readings are in [samples.json](samples.json).

| Workload | Previous → current malloc calls | Previous → current peak RSS (KiB) | C malloc calls | C peak RSS (KiB) |
|---|---:|---:|---:|---:|
| Binary tree | 2,621,448 → 1,835,018 | 125,128 → 112,960 | 262,143 | 10,600 |
| Linked list | 3,000,018 → 2,000,017 | 158,656 → 142,920 | 500,000 | 18,040 |
| Matrix multiplication | 279,273 → 279,273 | 10,824 → 10,944 | 2 | 3,400 |

The tree and list requested the same total bytes from malloc in both Vita builds. Combining a map and its first leaf removed one allocator call per eligible construction. Each instrumented executable made one non-null free per counted malloc over its lifetime. Peak RSS is the highest of three measurements of the uninstrumented binary. The matrix loop traversed chunks of the two rows in order, retaining scalar multiplication and addition. The C tree and list use one allocation per node.

## Reproduce

Run the following from the repository root using each compiler in turn. The separate instrumented link counts calls originating in the linked object. Functions inside shared system libraries are outside the counter's scope.

```sh
vitac emit-llvm benchmarks/native/tree/main.vita -o tree.ll
clang -O2 -c tree.ll -o tree.o
clang tree.o -lm -o tree
clang tree.o benchmarks/native/count-allocations.c -Wl,--wrap=malloc,--wrap=free -lm -o tree-count
./tree-count 17
/usr/bin/time -f '%M KiB' ./tree 17
```

For the list, use `benchmarks/native/list/main.vita` and argument `500000`. For the C comparator, compile the corresponding `main.c` with `clang -O2 -ffp-contract=off -c` and repeat the two links. The [native runner](../../native/README.md) materializes the matrix source and also checks Rust against the same inputs.

```sh
python3 benchmarks/native/run.py --cpu 12 --case tree=17 --case list=500000 --case matmul=256 \
    --vitac /path/to/current/vitac --baseline-vitac /path/to/previous/vitac \
    --runs 9 --warmup 3 --perf-runs 0 --output /tmp/vita-native-comparison
```

The runner builds through the native CLI and groups timings per executable. The table above used alternating standalone executables built from whole-program IR. In a separate incremental build, the emitted IR enabled compact layout for the entry planet of the tree and list workloads. An executable exchanging a record with a separately compiled planet retained the public layout. Relinking the old and current objects in both directions produced the same shared-update observations as the interpreter.
