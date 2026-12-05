# Native execution results

Vita `vitac 0.0.1` · AMD Ryzen 7 5700U with Radeon Graphics · 2026-12-05T15:59:37.733590+00:00

| Workload | Input | Language | Mean ± SD (ms) | Min–max (ms) | vs C | Peak RSS (KiB) | IPC |
|---|---:|---|---:|---:|---:|---:|---:|
| sieve-odd | 100,000,000 | c | 74.97 ± 5.68 | 68.32–88.38 | 1.00× | 2,576 | 2.55 |
| sieve-odd | 100,000,000 | rust | 147.86 ± 1.83 | 145.15–152.72 | 1.97× | 2,468 | 2.36 |
| sieve-odd | 100,000,000 | vita | 55.54 ± 6.06 | 51.44–78.96 | 0.74× | 1,940 | 2.17 |
| sieve | 100,000,000 | c | 499.08 ± 50.34 | 432.86–610.25 | 1.00× | 2,456 | 2.28 |
| sieve | 100,000,000 | rust | 734.33 ± 30.20 | 694.80–815.95 | 1.47× | 2,340 | 2.52 |
| sieve | 100,000,000 | vita | 652.96 ± 15.08 | 631.41–685.37 | 1.31× | 1,812 | 2.40 |

Time includes process startup. The ratio is mean time divided by C time for the same input. RSS is the highest of three separate GNU time measurements. IPC uses perf’s user-space counts. Checksums, individual timings, counter availability and toolchain details are in [samples.json](samples.json).
