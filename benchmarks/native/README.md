# Native Vita, C and Rust benchmarks

Build vitac once. The runner compiles all selected executables before timing and compares their printed integer checksums on the measured input. Hyperfine invokes the binaries directly, including startup, allocation, computation, result printing and process exit. Compilation is outside the measured process.

```sh
cargo build --release --offline --bin vitac
python3 benchmarks/native/run.py --verify-only
python3 benchmarks/native/run.py --case string --case alias --cpu 12 \
    --output benchmarks/results/my-toolchain/sharing
```

Pass `--baseline-vitac /path/to/previous/vitac` to compile the identical Vita input with a second compiler. The runner checks its output alongside Vita, C and Rust, and records its binary hash, timings, counters and peak RSS.

See the [eight-workload baseline](../results/0.0.1-69cc840-20261205/README.md), the [100-million prime-count comparison](../results/0.0.1-58e6490-20261205/README.md), and the [follow-up paired measurements](../results/0.0.1-c100676-20261205/README.md) for recorded runs.

Choose a logical CPU available on your machine, or omit `--cpu`. Timing needs Python 3.10+, Hyperfine, Clang, rustc and GNU time on x86-64 Linux. Perf is optional. A restricted counter is recorded as unavailable. The default is five warmups and 30 measurements per executable, three separate peak RSS readings with GNU time, and ten perf repetitions. Set `--perf-runs 0` to skip counters. The runner creates a new output directory for each snapshot and stores individual wall times, mean hardware counts, checksums, compiler identities, build flags and machine information. Use `--case name=size` to change the common input for all three languages.

| Workload | Input and work |
|---|---|
| string | Format an ASCII record with a changing integer, copy the suffix to owned storage, and hash every byte. The checksum uses a machine-sized unsigned integer. Includes each language’s formatting and string library. |
| alias | Start with 64 integers, share the array, update one rotating position in the alias and checksum both arrays. C uses reference counting and copy-on-write. Rust uses `Rc::make_mut`. Vita can detach the modified element. All three must preserve the original. |
| sieve | Count primes through an inclusive limit using segmented Eratosthenes with 4,096 integer flags per segment. |
| matmul | Compute every dot product in an N×N f64 matrix multiplication. Store the right operand transposed and fold every output into a weighted checksum. Inputs and final sum are exactly representable at the supported sizes. |
| quicksort | Generate integers from a fixed seed, use midpoint-pivot Lomuto partitioning and recurse into the smaller partition first. A position-weighted checksum is sensitive to ordering. |
| tree | Build, traverse and release a complete binary tree of depth D. Depth 19 gives 1,048,575 nodes. Vita uses a recursive enum, C uses malloc/free and Rust uses Box. |
| list | Build a singly linked list of N nodes, then consume it head-first while computing a position-weighted checksum. Vita uses a recursive enum, C uses malloc/free and Rust uses Box. The input range is 1 through 1,000,000. |
| fib | Compute Fibonacci recursively without memoization. The input is read from argv and the result fits i32 through N=46. |
| mandelbrot | Sum escape iterations for a square grid, using double precision and a maximum of 100 iterations per point. |

Vita uses `-O2` and keeps its checked arithmetic and array bounds. C uses Clang `-O2 -ffp-contract=off`, native arrays and the checks in each source. The Fibonacci comparator also uses `-ftrapv` to check signed addition and subtraction. Rust uses `-C opt-level=2 -C overflow-checks=yes` and safe indexing. Compilers may optimize operations that have no observable effect. Array layout, allocation strategy and standard-library costs are part of what these tests measure. For a narrower look at detachment costs and malloc counts, use the [packed-array microbenchmark](../packed-array-sharing.py).

Vita’s current array syntax requires literals to initialize the numeric workspaces. Before compilation, `materialize.py` expands the fixed-size sieve buffers, independent matrix rows and quicksort pages of 64 independent 256-element blocks. Each binary still initializes its working data at runtime. Rebuild for each matrix dimension or quicksort capacity.

An additional `--case sieve-odd=100000000` comparison stores only odd candidates and carries each prime’s next crossing position between segments. Its C, Rust and Vita sources use the same algorithm. Compare its times within that variant; the original `sieve` also scans even candidates. Use `--odd-segment 32768` to compare the same larger segment capacity in all three implementations. The optional `--case sieve-wheel` uses a repeating mask for 3, 5, 7 and 11 and carries an eight-step marking wheel between segments.

For large-input checks without collecting repeated timings:

```sh
python3 benchmarks/native/run.py --verify-only \
    --case sieve=100000000 --case matmul=1024 --case quicksort=10000000 --case tree=19 --case list=1000000
```

The default repeated measurements use smaller numeric inputs to keep a full suite practical. Inspect the actual durations before comparing ratios, especially when a fast binary runs for only a few milliseconds. Read IPC together with instruction count and wall time. Hardware cache events and multiplexing depend on the CPU and kernel.

[Recursive scalar allocation and calling convention benchmark](../results/0.0.1-7708b97-20261206/README.md)

[Six-workload storage and loop optimization comparison](../results/0.0.1-9deb904-20261206/README.md)

[Eleven-workload abstraction costs, allocations and peak memory](../results/0.0.1-31f6daa-20261206/README.md)

[Array layout, closure and formatting comparison, including matrix phase timings](../results/0.0.1-2e3ac01-20261206/README.md)

[Native array and scalar loop benchmarks, including scan hardware counters](../results/0.0.1-966a173-20261206/README.md)

Use the quicksort phase runner to compare two Vita compilers on the same input.
It measures allocation and fill, sorting, and checksum separately using
`time::monotonic_ns()` inside the Vita process. Compilation and result printing
are outside the measured sections. Runs alternate the compiler order and check
that all executions print the same checksum.

```sh
python3 benchmarks/native/quicksort-phases.py --size 1000000 --cpu 12 \
    --baseline-vitac /path/to/baseline/vitac --vitac /path/to/candidate/vitac
```

[Packed array writes and scans, string formatting and quicksort phases](../results/0.0.1-3e9a745-20261206/README.md)

[Local strings, packed compound updates and allocation sites](../results/0.0.1-efb57d4-20261206/README.md)

[Scalar updates after record construction](../results/0.0.1-2f441f2-20261206/README.md)


The tree phase runner measures construction, a checksum traversal and release inside the native process. An identity check keeps the original tree live until the read timestamp. Pass its depth with `--size`.

```sh
python3 benchmarks/native/phases.py --case tree --size 19 --cpu 12 \
    --baseline-vitac /path/to/baseline/vitac --vitac /path/to/candidate/vitac
```

[Tree construction, traversal and release measurements](../results/0.0.1-b78d5e1-20261206/README.md)
