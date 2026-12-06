# Native execution results

## Compiler comparison

Compared clean release builds of `a64cb32` and `9deb904` on a Ryzen 7 5700U pinned to logical CPU 12. Both compiled the same input at `-O2` with sequential execution, using LLVM's normal native optimization pipeline. LTO and PGO were disabled. Each workload produced the same checksum across both Vita compilers, C and Rust.

The two-compiler run alternated execution order in ten pairs after two warmups per binary. Timings below are medians in milliseconds. The instruction counts come from two separate perf repetitions in the four-way run.

| Workload | Input | Prior Vita (ms) | Current Vita (ms) | Change in time | Change in user instructions |
|---|---:|---:|---:|---:|---:|
| fib | 38 | 192.89 | 172.75 | -10.4% | -0.8% |
| tree | 17 | 179.68 | 175.49 | -2.3% | -2.0% |
| matmul | 256 | 251.63 | 182.75 | -27.4% | -31.2% |
| mandelbrot | 768 | 30.00 | 29.87 | -0.4% | -0.1% |
| string | 2,000,000 | 394.02 | 277.89 | -29.5% | -31.1% |
| quicksort | 250,000 | 358.83 | 239.52 | -33.3% | -38.7% |

The largest instruction reductions occur in quicksort, matrix multiplication, and string processing. Peak RSS for the binary tree remains 124,768 KiB for both Vita builds. Mandelbrot timings differ between the grouped and alternating runs, with a 0.1% difference in user instructions. The measurements include process startup. Individual alternating samples are in [paired.json](paired.json).

## Four-way native run

Hyperfine recorded ten runs per binary after three warmups. The Rust tree series included a 31.56 ms outlier. All samples are retained below. To repeat the run with the same inputs, build each compiler from a clean checkout and run the following from the current repository root.

```sh
python3 benchmarks/native/run.py --cpu 12 --runs 10 --warmup 3 --perf-runs 2 \
    --vitac target/release/vitac --baseline-vitac /path/to/previous/vitac \
    --case fib=38 --case tree=17 --case matmul=256 --case mandelbrot=768 \
    --case string=2000000 --case quicksort=250000 --output /tmp/vita-native-results
```

Vita `vitac 0.0.1` · AMD Ryzen 7 5700U with Radeon Graphics · 2026-12-06T05:24:55.827734+00:00

| Workload | Input | Language | Mean ± SD (ms) | Min–max (ms) | vs C | Peak RSS (KiB) | IPC |
|---|---:|---|---:|---:|---:|---:|---:|
| fib | 38 | c | 195.71 ± 2.18 | 192.30–200.27 | 1.00× | 2,392 | 1.93 |
| fib | 38 | rust | 207.53 ± 5.87 | 196.91–213.84 | 1.06× | 2,340 | 2.49 |
| fib | 38 | vita | 191.51 ± 8.23 | 185.38–213.65 | 0.98× | 1,888 | 2.65 |
| fib | 38 | vita_baseline | 212.09 ± 11.73 | 198.54–238.03 | 1.08× | 1,888 | 1.89 |
| tree | 17 | c | 13.90 ± 0.35 | 13.36–14.50 | 1.00× | 10,592 | 3.15 |
| tree | 17 | rust | 18.20 ± 4.72 | 15.92–31.56 | 1.31× | 10,552 | 2.87 |
| tree | 17 | vita | 188.92 ± 4.52 | 182.71–196.87 | 13.59× | 124,768 | 2.13 |
| tree | 17 | vita_baseline | 198.34 ± 9.27 | 181.16–213.44 | 14.27× | 124,768 | 2.04 |
| matmul | 256 | c | 14.85 ± 1.94 | 13.83–20.07 | 1.00× | 3,372 | 1.42 |
| matmul | 256 | rust | 19.84 ± 4.17 | 16.20–26.59 | 1.34× | 3,384 | 4.32 |
| matmul | 256 | vita | 210.09 ± 28.60 | 182.48–281.36 | 14.15× | 10,464 | 2.25 |
| matmul | 256 | vita_baseline | 337.75 ± 49.07 | 264.04–413.95 | 22.75× | 10,464 | 2.68 |
| mandelbrot | 768 | c | 30.96 ± 0.19 | 30.68–31.32 | 1.00× | 2,392 | 1.53 |
| mandelbrot | 768 | rust | 31.01 ± 0.24 | 30.60–31.46 | 1.00× | 2,356 | 1.52 |
| mandelbrot | 768 | vita | 35.83 ± 1.50 | 33.01–37.05 | 1.16× | 1,952 | 1.53 |
| mandelbrot | 768 | vita_baseline | 30.72 ± 0.19 | 30.48–31.00 | 0.99× | 1,888 | 1.55 |
| string | 2,000,000 | c | 210.61 ± 5.56 | 203.35–222.49 | 1.00× | 2,368 | 2.42 |
| string | 2,000,000 | rust | 222.43 ± 7.55 | 215.58–241.84 | 1.06× | 2,312 | 2.32 |
| string | 2,000,000 | vita | 293.94 ± 2.86 | 290.56–297.94 | 1.40× | 1,888 | 2.99 |
| string | 2,000,000 | vita_baseline | 404.85 ± 2.66 | 401.46–407.64 | 1.92× | 1,888 | 3.11 |
| quicksort | 250,000 | c | 22.58 ± 0.89 | 21.97–24.87 | 1.00× | 4,408 | 1.54 |
| quicksort | 250,000 | rust | 23.38 ± 0.72 | 22.68–24.71 | 1.04× | 4,404 | 1.96 |
| quicksort | 250,000 | vita | 246.16 ± 5.81 | 239.59–257.15 | 10.90× | 19,040 | 2.47 |
| quicksort | 250,000 | vita_baseline | 364.85 ± 4.58 | 360.49–372.87 | 16.16× | 19,040 | 2.64 |

Time includes process startup. The ratio is mean time divided by C time for the same input. RSS is the highest of three separate GNU time measurements. IPC uses perf’s user-space counts. Checksums, individual timings, counter availability and toolchain details are in [samples.json](samples.json).
