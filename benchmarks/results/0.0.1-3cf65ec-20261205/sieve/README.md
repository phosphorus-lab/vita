# Native execution results

Vita `vitac 0.0.1` · AMD Ryzen 7 5700U with Radeon Graphics · 2026-12-05T15:51:13.533732+00:00

| Workload | Input | Language | Mean ± SD (ms) | Min–max (ms) | vs C | Peak RSS (KiB) | IPC |
|---|---:|---|---:|---:|---:|---:|---:|
| sieve-odd | 100,000,000 | c | 73.39 ± 6.31 | 65.08–82.69 | 1.00× | 2,628 | 2.62 |
| sieve-odd | 100,000,000 | rust | 150.90 ± 8.84 | 136.05–173.20 | 2.06× | 2,612 | 2.37 |
| sieve-odd | 100,000,000 | vita | 98.50 ± 43.04 | 78.21–230.08 | 1.34× | 1,956 | 1.96 |
| sieve-wheel | 100,000,000 | c | 85.43 ± 8.94 | 76.23–113.39 | 1.00× | 2,524 | 2.20 |
| sieve-wheel | 100,000,000 | rust | 175.38 ± 9.96 | 160.92–204.93 | 2.05× | 2,468 | 1.42 |
| sieve-wheel | 100,000,000 | vita | 103.97 ± 6.27 | 94.16–120.17 | 1.22× | 1,956 | 2.07 |
| sieve | 100,000,000 | c | 585.98 ± 55.99 | 490.81–699.18 | 1.00× | 2,396 | 2.24 |
| sieve | 100,000,000 | rust | 905.04 ± 101.60 | 823.90–1244.27 | 1.54× | 2,032 | 2.55 |
| sieve | 100,000,000 | vita | 830.97 ± 210.12 | 696.40–1804.12 | 1.42× | 1,812 | 2.42 |

Time includes process startup. The ratio is mean time divided by C time for the same input. RSS is the highest of three separate GNU time measurements. IPC uses perf’s user-space counts. Checksums, individual timings, counter availability and toolchain details are in [samples.json](samples.json).
