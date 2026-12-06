#!/usr/bin/env python3
"""Compare two whole-program Vita compilers and their matching stdlib sources."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import statistics
import subprocess
import sys
import tempfile
from time import perf_counter_ns

HERE = Path(__file__).resolve().parent
NATIVE = HERE.parent / "native"
sys.dont_write_bytecode = True
sys.path.insert(0, str(NATIVE))
from materialize import materialize

CASES = {
    "tree": (NATIVE / "tree/main.vita", ["17"]),
    "list": (NATIVE / "list/main.vita", ["500000"]),
    "matmul": (NATIVE / "matmul/main.vita", ["256"]),
    "quicksort": (NATIVE / "quicksort/main.vita", ["250000"]),
    "alias": (NATIVE / "alias/main.vita", ["20000"]),
    "record-capture": (HERE / "record-capture.vita", ["1000000"]),
    "row-detach": (HERE / "row-detach.vita", ["20000"]),
    "mixed-rows": (HERE / "mixed-rows.vita", ["500000"]),
    "row-scan": (HERE / "row-scan.vita", ["4096"]),
    "packed-row": (HERE / "row.vita", ["500000"]),
    "repeat-small": (HERE / "repeat.vita", ["10"]),
    "repeat-large": (HERE / "repeat.vita", ["1000000"]),
    "read-literal": (HERE / "packed-read.vita", ["literal", "100000"]),
    "read-repeat": (HERE / "packed-read.vita", ["repeat", "100000"]),
    "read-sparse": (HERE / "packed-read.vita", ["sparse", "100000"]),
    "format": (HERE / "text-format.vita", ["500000"]),
    "replace": (HERE / "text.vita", ["replace", "100000"]),
    "slice": (HERE / "text.vita", ["slice", "500000"]),
    "write": (HERE / "write.vita", ["500000"]),
    "compound": (HERE / "compound.vita", ["ordinary", "500000"]),
    "compound-shared": (HERE / "compound.vita", ["shared", "500000"]),
    "write-sparse": (HERE / "write-sparse.vita", ["500000"]),
    "parallel": (HERE / "parallel.vita", ["300"]),
    "map-fold": (HERE / "iter.vita", ["500000"]),
}


def build(compiler, planets, source, exe, parallel):
    ir = exe.with_suffix(".ll")
    obj = exe.with_suffix(".o")
    flags = ["--experimental-auto-parallel"] if parallel else []
    subprocess.run([compiler, "emit-llvm", source, *flags, "-o", ir], check=True,
                   env={**os.environ, "VITA_STDLIB": str(planets)})
    subprocess.run(["clang", "-O2", "-c", ir, "-o", obj], check=True)
    subprocess.run(["clang", obj, "-lm", "-o", exe], check=True)
    if parallel:
        return None  # The counter is intended for single-thread executables.
    counter = exe.with_suffix(".count")
    subprocess.run(["clang", "-O2", obj, NATIVE / "count-allocations.c",
                    "-Wl,--wrap=malloc,--wrap=free", "-lm", "-o", counter], check=True)
    return counter


def hardware_counts(command, counters, expected):
    output = subprocess.check_output(
        ["perf", "stat", "--no-big-num", "-x,", "-o", counters,
         "-e", "instructions:u,cycles:u", "--", *command], text=True)
    if output.strip() != expected:
        raise RuntimeError(f"checksum mismatch during perf run: {command}")
    counts = {}
    for line in counters.read_text().splitlines():
        if line and not line.startswith("#"):
            value, _, event, *_ = line.split(",")
            counts[event.removesuffix(":u")] = int(value)
    if counts.keys() != {"instructions", "cycles"}:
        raise RuntimeError(f"missing hardware counter: {counts}")
    return counts


def measure(work, case, tools, runs, perf):
    path, args = CASES[case]
    source = work / "main.vita"
    data = path.read_text()
    if case in {"matmul", "quicksort"}:
        data = materialize(case, int(args[0]), data)
    if case == "parallel":
        data = data.replace("[0 /* parallel output */]", "[" + "0," * 65536 + "]")
    source.write_text(data)
    results = {}
    expected = None
    for version, (compiler, planets) in tools.items():
        exe = work / version
        count = build(compiler, planets, source, exe, case == "parallel")
        sample = subprocess.run([count or exe, *args], check=True, capture_output=True, text=True)
        checksum = sample.stdout.strip()
        if expected is not None and checksum != expected:
            raise RuntimeError(f"{case}: checksum changed: {expected} -> {checksum}")
        expected = checksum
        calls = requested = freed = None
        if count:
            match = re.fullmatch(r"malloc_calls=(\d+) requested_bytes=(\d+) nonnull_frees=(\d+)", sample.stderr.strip())
            if not match:
                raise RuntimeError(f"unexpected allocation report: {sample.stderr}")
            calls, requested, freed = map(int, match.groups())
            if calls != freed:
                raise RuntimeError(f"{case} {version}: {calls} mallocs and {freed} frees")
        rss = []
        for _ in range(3):
            sample = subprocess.run(["/usr/bin/time", "-f", "%M", exe, *args],
                                    capture_output=True, text=True, check=True)
            if sample.stdout.strip() != expected:
                raise RuntimeError(f"{case} {version}: unstable checksum")
            rss.append(int(sample.stderr.strip()))
        results[version] = dict(mallocs=calls, requested_bytes=requested, frees=freed,
                                peak_rss_kib=rss, wall_ms=[])
    for i in range(runs):
        for version in (list(tools) if i % 2 == 0 else reversed(tools)):
            command = [work / version, *args]
            start = perf_counter_ns()
            output = subprocess.check_output(command, text=True)
            results[version]["wall_ms"].append(round((perf_counter_ns() - start) / 1e6, 3))
            if output.strip() != expected:
                raise RuntimeError(f"{case} {version}: unstable checksum")
            if perf:
                for event, count in hardware_counts(command, work / "perf.csv", expected).items():
                    results[version].setdefault(event, []).append(count)
    return dict(args=args, checksum=expected, results=results)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for version in ("before", "after"):
        parser.add_argument("--" + version, required=True, type=Path)
        parser.add_argument("--" + version + "-stdlib", required=True, type=Path)
    parser.add_argument("--cpu", type=int)
    parser.add_argument("--parallel-cpus", help="comma-separated CPU IDs used only for the parallel case")
    parser.add_argument("--perf", action="store_true", help="also measure user-mode instructions and cycles")
    parser.add_argument("--runs", type=int, default=8)
    parser.add_argument("--case", choices=CASES, action="append")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.runs < 2 or args.output.exists():
        parser.error("select at least two runs and a new output file")
    available = os.sched_getaffinity(0)
    tools = {v: (getattr(args, v).resolve(), getattr(args, v + "_stdlib").resolve())
             for v in ("before", "after")}
    report = dict(clang=subprocess.check_output(["clang", "--version"], text=True).splitlines()[0],
                  machine=platform.machine(), cpu=args.cpu, compilers={}, cases={})
    for v, (cc, _) in tools.items():
        report["compilers"][v] = hashlib.sha256(cc.read_bytes()).hexdigest()
    with tempfile.TemporaryDirectory(prefix="vita-abstractions-") as tmp:
        for case in args.case or CASES:
            if case == "parallel":
                cpus = {int(cpu) for cpu in args.parallel_cpus.split(",")} if args.parallel_cpus else available
            else:
                cpus = {args.cpu} if args.cpu is not None else available
            os.sched_setaffinity(0, cpus)
            item = measure(Path(tmp), case, tools, args.runs, args.perf)
            item["cpus"] = sorted(cpus)
            report["cases"][case] = item
            medians = [statistics.median(d["wall_ms"]) for d in item["results"].values()]
            print(f"{case}: {medians[0]:.2f} -> {medians[1]:.2f} ms", flush=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
