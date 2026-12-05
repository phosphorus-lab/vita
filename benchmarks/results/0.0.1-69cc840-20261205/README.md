# Vita 0.0.1 native baseline

Vita compiler source `69cc840`, x86-64 Linux, AMD Ryzen 7 5700U. All measurements use native release executables on the developer workstation. Wall time includes startup. The repeated measurements use logical CPU 12, five warmups, 30 Hyperfine runs per language, and ten separate perf repetitions. See the [timing table](repeated/README.md) and [individual timings and counters](repeated/samples.json). The checked-in compiler-version record includes the binary SHA-256. The working checkout renamed the Cargo CLI package locally. After an interruption, measurement resumed with the same compiled executables, completed Hyperfine samples, CPU binding and repetition counts.

## Large-input checks

| Workload | Input | Checksum in all three binaries | Vita | Clang C | Rust |
|---|---:|---:|---:|---:|---:|
| Segmented sieve | 100,000,000 | 5,761,455 | 41.84 s | 0.37 s | 0.62 s |
| f64 matrix multiplication | 1,024 × 1,024 | 270,581,656,701 | 39.15 s | 0.89 s | 1.10 s |
| Quicksort | 10,000,000 | 383,609,100 | 36.36 s | 1.36 s | 1.33 s |

These are single GNU time observations, so they have no estimated variance. The [stress samples](stress.json) include peak RSS. Depth 19 in the repeated tree benchmark builds 1,048,575 nodes. The large quicksort run used CPU 8 and the two-level page layout from benchmark revision `33a7c38`. The repeated quicksort binary uses the 256-element blocks from benchmark revision `601444b`.

## Sieve profile

A separate `perf record -F 997 -e cycles:u` run on the five-million-element sieve attributed 51.96% of sampled user cycles to `__vita_map_unique_at` and 16.03% to `__vita_rt_memory_cell_release`. This was a single diagnostic profile. These percentages include inlined work. The [map update path](../../../crates/codegen/src/cell_map.ll) selects an independently writable array element. This workload repeatedly marks the same segment and never exposes an element reference. The cost of ordinary indexed mutation is therefore a concrete place to investigate.
