# Independent ranges for the odd-only sieve

This experiment gives each thread a contiguous range of odd candidates. The Vita kernel computes the small base-prime table and the first crossing for its range, then reuses a private 32,768-candidate buffer across segments. Each worker counts odd primes. The launcher adds the prime 2 once. The original sieve carries crossing positions between all segments and serves as the serial control.

The executable is written entirely in Vita. Its entry passes a slice of jobs to `thread::parallel(count_chunk, jobs[0..n])` and sums the ordered results. The same binary handles one through eight threads in this experiment. Each i64 job encodes the limit, group size and lane. The compiler's automatic read-only array rule applies separately.

Use Linux logical CPU IDs on different physical cores. The runner requires vitac, Clang and Python. It builds before timing, checks small limits against a reference implementation, runs the same 100-million input in shuffled order, verifies every output and records end-to-end wall time including thread startup.

```sh
cargo build --offline --release --bin vitac
python3 -B benchmarks/auto-parallel/sieve/run.py --cpus 0,2,4,6,8,10,12,14 --output /tmp/sieve-times.json
```
