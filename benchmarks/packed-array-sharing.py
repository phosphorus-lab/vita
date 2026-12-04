#!/usr/bin/env python3
"""Measure native Vita packed-array aliasing and detachment on x86-64 Linux."""

import argparse
from pathlib import Path
import re
from statistics import median
import subprocess
from tempfile import TemporaryDirectory


VARIANTS = {
    "baseline": ("", "a", 40),
    "alias": ("$b = a;", "b", 40),
    "alias + write": ("$b = a; b[1] += 1;", "b", 41),
}


def benchmark_module(compiler, directory, size, operations, variant):
    update, receiver, _ = VARIANTS[variant]
    elements = ", ".join(["10", "20", "20"] + ["30"] * (size - 3))
    source = directory / "benchmark.vita"
    emitted = directory / "benchmark.ll"
    source.write_text(f"""\
fn begin_sample() {{}}
fn end_sample() {{}}
$a = [{elements}];
$sum = 0;
$n = {operations};
begin_sample();
* n > 0 {{
    {update}
    sum += a[2] + {receiver}[1];
    n -= 1;
}}
end_sample();
sum + a[1]
""")
    subprocess.run([compiler, "emit-llvm", source, "-o", emitted], check=True)
    llvm = emitted.read_text()
    if f"@__vita_packed_array_new(ptr @.vita.packed.0, i64 {size})" not in llvm:
        raise RuntimeError("expected a packed i32 literal")
    entry = "define internal i32 @__vita_function_0()"
    if llvm.count(entry) != 1:
        raise RuntimeError("benchmark entry signature changed")
    llvm = llvm.replace(entry, "define i32 @vita_benchmark()")
    for index, marker in enumerate(("begin_sample", "end_sample"), start=1):
        function = f"@__vita_function_{index}()"
        definition = f"define internal void {function} {{\nentry:\n  ret void\n}}"
        if llvm.count(definition) != 1 or llvm.count(f"call void {function}") != 1:
            raise RuntimeError(f"benchmark marker changed: {marker}")
        llvm = llvm.replace(definition, f"declare void @{marker}()")
        llvm = llvm.replace(f"call void {function}", f"call void @{marker}()")
    llvm, wrapper_count = re.subn(
        r"^define i32 @main\(\) \{\n[^}]*\n\}\n", "", llvm, flags=re.MULTILINE,
    )
    if wrapper_count != 1:
        raise RuntimeError("expected one hosted entry wrapper")
    emitted.write_text(llvm)
    return emitted


def run_benchmark(compiler, clang, size, iterations, samples, optimization, variant):
    driver = Path(__file__).with_suffix(".c")
    _, _, contribution = VARIANTS[variant]
    expected = iterations * contribution + 20
    with TemporaryDirectory(prefix="vita-packed-bench-") as temporary:
        directory = Path(temporary)
        emitted = benchmark_module(compiler, directory, size, iterations, variant)
        obj = directory / "benchmark.o"
        subprocess.run([
            clang, optimization, "-Wno-override-module", "-c", emitted, "-o", obj,
        ], check=True)

        def run(extra_flags, count):
            exe = directory / "benchmark"
            subprocess.run([
                clang, "-O2", "-std=c11", "-Wall", "-Wextra", "-Werror",
                f"-DSAMPLES={count}", f"-DEXPECTED={expected}", *extra_flags,
                driver, obj, "-o", exe,
            ], check=True)
            return subprocess.check_output([exe], text=True).splitlines()

        counts = run(["-DCOUNT_ALLOCATIONS", "-Wl,--wrap=malloc"], 2)
        if len(counts) != 2 or counts[0] != counts[1]:
            raise RuntimeError("allocation totals changed between samples")
        calls, requested = map(int, counts[0].split())
        timings = [int(line) / iterations for line in run([], samples)]
        print(f"{optimization:3} {size:5} {variant:13} "
              f"{calls:10} {requested:12} "
              f"{median(timings):8.2f} ({min(timings):.2f}–{max(timings):.2f})",
              flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--vitac", type=Path, default=Path("target/debug/vitac"))
    parser.add_argument("--clang", default="clang")
    parser.add_argument("--sizes", type=int, nargs="+", default=[8, 64, 512, 4096])
    parser.add_argument("--iterations", type=int, default=1_000_000)
    parser.add_argument("--samples", type=int, default=7)
    parser.add_argument("--optimization", choices=["O0", "O2"], nargs="+", default=["O2"])
    args = parser.parse_args()
    if min(args.sizes) < 3 or args.samples < 1 or not 1 <= args.iterations <= 52_377_649:
        parser.error("use sizes >= 3, samples >= 1, and 1 through 52,377,649 iterations")
    print("opt  size variant       mallocs/sample  bytes/sample  ns/iteration median (min–max)",
          flush=True)
    for optimization in args.optimization:
        for size in args.sizes:
            for variant in VARIANTS:
                run_benchmark(args.vitac.resolve(), args.clang, size, args.iterations,
                              args.samples, "-" + optimization, variant)


if __name__ == "__main__":
    main()
