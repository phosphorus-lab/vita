# Recursive scalar calls on x86-64 Linux

All three native executables computed `fib(40) = 102334155` with the same recursive algorithm and checked signed addition. Six timed runs per binary followed one warmup each. Each round used a different permutation of the three binaries on logical CPU 12. The timings include process startup, parsing the argument, and printing the answer. [Individual samples, run order, executable hashes and hardware counters](samples.json).

| Compiler | Median wall time | Min–max |
| --- | ---: | ---: |
| Vita 1d852d6 | 5.738 s | 5.638–5.843 s |
| Vita 7708b97 | 0.509 s | 0.497–0.599 s |
| Clang 23.1.4 with checked overflow | 0.484 s | 0.478–0.492 s |

On this workload the change gave an 11.27× speedup over the previous compiler. The new Vita executable took 5.3% longer than checked C by median wall time. The machine was an AMD Ryzen 7 5700U running Linux 7.2.15-arch1-1 with the powersave governor and balance_performance energy preference.

## Assembly and allocation

In the linked executable, the new 61-byte recursive function receives its argument in `%edi`, returns through `%eax`, and calls itself twice. The sum lowers to `add` followed by `jo` to the Vita error path. The function contains no allocator or cell ownership calls. The previous 566-byte managed function called both `malloc` and `__vita_cell_release`. The 49-byte checked C function also contains two recursive calls and an overflow branch to a trap.

Separate binaries linked with GNU ld's `--wrap=malloc` and `--wrap=free` counted calls from the linked objects over the whole process. The counts exclude allocations internal to shared libraries. Free counts include calls with a null pointer.

| Input | Previous malloc / free | New malloc / free |
| --- | ---: | ---: |
| 24 | 225087 / 225088 | 15 / 16 |
| 28 | 1542699 / 1542700 | 15 / 16 |

## Reproduction

Build release compilers from both revisions. From the Vita repository root, set `old_vitac` and `new_vitac` to their executable paths, then run the following commands in a fresh output directory by setting `out` to its absolute path.

```sh
"$old_vitac" -O2 --incremental "$out/old-cache" benchmarks/native/fib/main.vita -o "$out/old"
"$new_vitac" -O2 --incremental "$out/new-cache" benchmarks/native/fib/main.vita -o "$out/new"
clang -std=c11 -O2 -ffp-contract=off -ftrapv benchmarks/native/fib/main.c -o "$out/c"
for binary in old new c; do taskset -c 12 "$out/$binary" 40; done
nm -S --defined-only "$out/new" | grep fib
```

Use `objdump -d --disassemble=<symbol>` on each executable to inspect its recursive body. The hardware counters in the sample file come from one separate `perf stat -e cycles:u,instructions:u` run per timed binary.
