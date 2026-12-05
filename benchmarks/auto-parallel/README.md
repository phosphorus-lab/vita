# Experimental automatic parallelization

Compile the same source twice to measure the effect of the flag.

```sh
cargo build --offline --release --bin vitac
target/release/vitac -O2 benchmarks/auto-parallel/count.vita -o /tmp/count-serial
target/release/vitac -O2 --experimental-auto-parallel benchmarks/auto-parallel/count.vita -o /tmp/count-auto
/tmp/count-auto 100000000 32749
```

The proof recognizes this shape in Checked IR after scalar promotion. The promotion pass handles eligible nonescaping locals and preserves parameter and return ABIs. Names, bounds, initial counts, comparison operators and arithmetic expressions can vary.

```vita
* i < end {
    ? (i * i + i) % modulus < 1234 { count += 1; }
    i += 1;
}
```

The index and counter must be distinct private `usize` locals. The bound is a literal or an invariant local. The predicate compares unsigned integer expressions built from the index, literals and invariant locals with checked addition, subtraction, multiplication, division or remainder. Each worker reads only its own index and copied scalars. The loop body can change only the index and count. Calls, reads of the changing counter, shared writes, I/O and early exits fall outside this proof.

For a scalar range count with at least 1,048,576 iterations the generated code checks arithmetic ranges, nonzero divisors and enough space in the counter for every iteration to match. The runtime uses the smallest of eight threads, the calling thread's Linux CPU affinity count and one thread per 524,288 iterations. With two or more threads it splits the range into contiguous chunks whose sizes differ by at most one, and the caller runs the last chunk. It joins all started workers before returning or falling back, adds the counts on success and sets the final index. If a guard fails, affinity cannot be established or thread creation fails, the original sequential loop runs with its usual checks and source-level failure order. Affinity describes permitted CPUs. Container quotas, SMT and competing work can still limit throughput.

Use `vitac emit-llvm count.vita --experimental-auto-parallel` and look for `auto-parallel range-count/v1` to see an eligible loop. The marker identifies a guarded dispatch site. Actual dispatch depends on the input and the calling thread's affinity.

### Read-only i32 arrays

The separate `array-count/v1` rule accepts a comparison such as `flags[i] == 0` or `view[i] < 5` inside the same counting loop. It accepts a direct read from a local managed i32 array or slice and an i32 literal. Before dispatch the compiler checks the logical length and counter headroom. Workers borrow one map until the join, reading through its ordinary side-effect-free value lookup, including detached elements and cached shared cells. A direct write, a write through an alias or a call in the loop prevents this rewrite. The array's existing storage is shared without copying or changing its reference counts.

Managed lookups traverse an index map, so this experiment permits dispatch at 65,536 iterations, with at least 32,768 per thread. The frame-local dense-array reduction keeps its existing vectorizable lowering. The standard odd-only sieve uses such a dense buffer and 32,768 candidates per segment in the tuned benchmark. The [independent-range experiment](sieve/) assigns the entire marking and counting phase for each large range to a worker.

## Reproduce the comparison

On Linux, use `lscpu -e=CPU,CORE,SOCKET` to choose up to eight CPUs on different physical cores. From the repository root run the following, substituting available CPU IDs.

```sh
python3 benchmarks/auto-parallel/run.py --cpus 0,2,4,6,8,10,12,14 --runs 15 --warmup 3 --output /tmp/count-times.json
```

The runner builds all native executables before timing. It supplies the same range and modulus to every binary, passes the thread count to the manual baselines, validates every result against an independent periodic checksum and shuffles execution order each round using a fixed seed. Each sample records wall time and total process CPU time in seconds, including startup. Times in the terminal are medians.

- **One CPU.** Pin the sequential C, Rust and Vita executables and the opt-in Vita executable to the same CPU. This measures performance under a serial resource limit and includes the cost of Vita's fallback.
- **Multiple CPUs, ordinary source.** Give those same four executables the same CPU mask at each budget. This measures elapsed time a user can obtain from the source with each listed compiler configuration.
- **Multiple CPUs, explicit parallel baselines.** Also run C with pthreads and Rust with scoped threads. Both use the same number of threads and balanced chunks as Vita for the default large input. This separates the benefit of scheduling workers from differences in the generated per-iteration code.

All inputs used here fit unsigned 64-bit arithmetic. Rust uses checked overflow, Vita retains its language checks, and C uses unsigned arithmetic. The runner accepts an upper bound through `UINT32_MAX` so all three evaluate the same mathematical expression. The modulus is supplied at runtime. See [count.vita](count.vita), [count.c](count.c) and [count.rs](count.rs).
