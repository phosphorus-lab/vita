# Independent ranges for the odd-only sieve

This experiment gives each thread a contiguous range of odd candidates. The Vita kernel computes the small base-prime table and the first crossing for its range, then reuses a private 32,768-candidate buffer across segments. Each worker counts odd primes. The launcher adds the prime 2 once. The original sieve carries crossing positions between all segments and serves as the serial control.

Vita's public thread API currently takes two i64 arguments for a pair of workers. To measure the same native Vita kernel at one, two, four and eight threads, the benchmark uses a small C pthread launcher. The launcher passes the range through a thread-local FFI buffer, joins the workers and adds their counts. Splitting the sieve into independent ranges is explicit in this experiment. The compiler's read-only array count rule applies separately.

Use Linux logical CPU IDs on different physical cores. The runner requires Clang, GNU objcopy and Python. It builds before timing, checks small limits against a reference implementation, runs the same 100-million input in shuffled order, verifies every output and records end-to-end wall time including thread startup.

```sh
cargo build --offline --release --bin vitac
python3 -B benchmarks/auto-parallel/sieve/run.py --cpus 0,2,4,6,8,10,12,14 --output /tmp/sieve-times.json
```
