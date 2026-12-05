# Experimental automatic parallelization

Compile the same source twice to measure the effect of the flag.

```sh
cargo build --offline --release --bin vitac
target/release/vitac -O2 benchmarks/auto-parallel/count.vita -o /tmp/count-serial
target/release/vitac -O2 --experimental-auto-parallel benchmarks/auto-parallel/count.vita -o /tmp/count-auto
/tmp/count-auto 100000000 32749
```

The proof recognizes this shape in Checked IR after scalar promotion. The current promotion pass handles entry-function locals. Names, bounds, initial counts, comparison operators and arithmetic expressions can vary.

```vita
* i < end {
    ? (i * i + i) % modulus < 1234 { count += 1; }
    i += 1;
}
```

The index and counter must be distinct private `usize` locals. The bound is a literal or an invariant local. The predicate compares unsigned integer expressions built from the index, literals and invariant locals with checked addition, subtraction, multiplication, division or remainder. Each worker reads only its own index and copied scalars. The loop body can change only the index and count. Calls, reads of the changing counter, array access, shared writes, I/O and early exits fall outside this proof.

For at least 1,048,576 iterations the generated code checks arithmetic ranges, nonzero divisors and enough space in the counter for every iteration to match. With at least two logical CPUs in the caller's Linux affinity mask, a scoped POSIX thread handles the first half while the caller handles the second. The caller joins the worker, adds the counts and sets the final index. If a guard fails, affinity cannot be established or thread creation fails, the original sequential loop runs with its usual checks and source-level failure order. Affinity describes permitted CPUs. Container quotas, SMT and competing work can still limit throughput.

Use `vitac emit-llvm count.vita --experimental-auto-parallel` and look for `auto-parallel range-count/v1` to see an eligible loop. The marker identifies a guarded dispatch site. Actual dispatch depends on the input and the calling thread's affinity.

## Reproduce the comparison

On Linux, use `lscpu -e=CPU,CORE,SOCKET` to choose CPUs on different physical cores. From the repository root run the following, substituting available CPU IDs.

```sh
python3 benchmarks/auto-parallel/run.py --cpus 4,8 --runs 15 --warmup 3 --output /tmp/count-times.json
```

The runner builds all native executables before timing. It measures each with the same two runtime arguments, validates every result against an independent periodic checksum and shuffles execution order each round using a fixed seed. Each sample records wall time and total process CPU time in seconds, including startup. Times in the terminal are medians.

- **One CPU.** Pin the sequential C, Rust and Vita executables and the opt-in Vita executable to the same CPU. This measures performance under a serial resource limit and includes the cost of Vita's fallback.
- **Two CPUs, ordinary source.** Give those same four executables the same pair of CPUs. This measures elapsed time a user can obtain from the source with each listed compiler configuration.
- **Two CPUs, explicit parallel baselines.** Also run C with pthreads and Rust with scoped threads. Both use the same midpoint split and join as Vita. This separates the benefit of scheduling two workers from differences in the generated per-iteration code.

All inputs used here fit unsigned 64-bit arithmetic. Rust uses checked overflow, Vita retains its language checks, and C uses unsigned arithmetic. The runner accepts an upper bound through `UINT32_MAX` so all three evaluate the same mathematical expression. The modulus is supplied at runtime. See [count.vita](count.vita), [count.c](count.c) and [count.rs](count.rs).
