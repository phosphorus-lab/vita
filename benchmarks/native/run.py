#!/usr/bin/env python3
"""Compare directly executed Vita, C and Rust binaries on x86-64 Linux."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shlex
import shutil
import statistics
import subprocess
import tempfile
import sys
from datetime import datetime, timezone

sys.dont_write_bytecode = True

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SIZES = {"string": 12_000_000, "alias": 4_000_000, "fib": 38, "tree": 19, "list": 1_000_000,
         "mandelbrot": 1280, "sieve": 5_000_000, "matmul": 384, "quicksort": 500_000}
SMALL = {"string": 1000, "alias": 1000, "fib": 12, "tree": 6, "list": 10_000,
         "mandelbrot": 16, "sieve": 100, "matmul": 8, "quicksort": 32}
# Schedule the numerator and denominator together when the PMU multiplexes counters.
EXTRA = {"sieve-odd": 100_000_000, "sieve-wheel": 100_000_000}
EVENTS = "{cycles:u,instructions:u},{cache-references:u,cache-misses:u},{branches:u,branch-misses:u},page-faults"
C_FLAGS = ["-std=c11", "-O2", "-ffp-contract=off"]
RUST_FLAGS = ["--edition=2021", "-C", "opt-level=2", "-C", "overflow-checks=yes"]


def capture(*cmd):
    return subprocess.check_output(cmd, text=True).strip()


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def c_flags(case):
    return C_FLAGS + (["-ftrapv"] if case == "fib" else [])


def compile_case(work, case, n, args):
    src = HERE / case
    work.mkdir()
    vita_source = src / "main.vita"
    c_source = src / "main.c"
    rust_source = src / "main.rs"
    if case == "sieve-odd" and args.odd_segment != 6144:
        # Keep the checked-in comparators independently runnable at their default.
        # Change the same array dimension and loop bound in all three programs.
        for original in (c_source, rust_source):
            code = original.read_text()
            if code.count("6144") != 1:
                raise ValueError(f"expected one segment constant in {original}")
            (work / original.name).write_text(code.replace("6144", str(args.odd_segment)))
        c_source = work / c_source.name
        rust_source = work / rust_source.name
    if case in ("matmul", "sieve", "sieve-odd", "sieve-wheel", "quicksort"):
        from materialize import materialize
        vita_source = work / "main.vita"
        vita_source.write_text(materialize(case, n, (src / "main.vita").read_text(), odd_segment=args.odd_segment))
    binaries = {lang: work / lang for lang in ("c", "rust", "vita")}
    commands = [[args.cc, *c_flags(case), c_source, "-lm", "-o", binaries["c"]],
                [args.rustc, *RUST_FLAGS, rust_source, "-o", binaries["rust"]],
                [args.vitac, "-O2", vita_source, "-o", binaries["vita"]]]
    if args.baseline_vitac:
        binaries["vita_baseline"] = work / "vita_baseline"
        commands.append([args.baseline_vitac, "-O2", vita_source, "-o", binaries["vita_baseline"]])
    for command in commands:
        subprocess.run(command, check=True)
    return binaries


def verify(binaries, n):
    values = {lang: capture(exe, str(n)) for lang, exe in binaries.items()}
    if len(set(values.values())) != 1 or not next(iter(values.values())).lstrip("-").isdigit():
        raise RuntimeError(f"checksum disagreement or unexpected output at {n}: {values}")
    return values["vita"]


def wall_times(work, binaries, size, args):
    export = work / "hyperfine.json"
    commands = [shlex.join([str(exe), str(size)]) for exe in binaries.values()]
    subprocess.run([args.hyperfine, "--shell=none", "--style", "none", "--warmup",
                    str(args.warmup), "--runs", str(args.runs), "--export-json", export,
                    *commands], check=True)
    times = {}
    for lang, row in zip(binaries, json.loads(export.read_text())["results"], strict=True):
        if "times" in row:  # Hyperfine 1.x
            samples = row["times"]
        else:  # Hyperfine 2.x
            samples = [m["time_wall_clock"]["value"] for m in row["measurements"]]
            if any(m["time_wall_clock"]["unit"] != "second" for m in row["measurements"]):
                raise RuntimeError("unexpected Hyperfine time unit")
        if len(samples) != args.runs:
            raise RuntimeError("incomplete timing sample")
        times[lang] = samples
    return times


def counters(exe, n, args, work):
    if args.perf_runs == 0:
        return {"status": "disabled"}
    if not shutil.which(args.perf):
        return {"status": "perf executable unavailable"}
    output = work / (exe.name + ".perf.csv")
    result = subprocess.run([args.perf, "stat", "--no-big-num", "-x", ";", "-r",
                             str(args.perf_runs), "-e", EVENTS, "-o", output, "--",
                             exe, str(n)], stdout=subprocess.DEVNULL,
                            stderr=subprocess.PIPE, text=True)
    raw = output.read_text() if output.exists() else ""
    if result.returncode:
        return {"status": "failed", "detail": (result.stderr + raw).strip()}
    counts = {}
    for line in raw.splitlines():
        fields = line.strip().split(";")
        if len(fields) >= 3:
            try:
                counts[fields[2].removesuffix(":u")] = float(fields[0])
            except ValueError:  # perf labels unsupported or unscheduled events
                continue
    return {"status": "ok" if len(counts) == len(EVENTS.split(",")) else "partial",
            "mean_counts": counts, "raw_csv": raw}


def peak_rss(exe, n, work):
    output = work / "rss.txt"
    subprocess.run(["/usr/bin/time", "-f", "%M", "-o", output, exe, str(n)],
                   stdout=subprocess.DEVNULL, check=True)
    return int(output.read_text().strip())


def markdown(report):
    rows = ["# Native execution results", "",
            f"Vita `{report['versions']['vita']}` · {report['cpu_model']} · {report['date_utc']}",
            "", "| Workload | Input | Language | Mean ± SD (ms) | Min–max (ms) | vs C | Peak RSS (KiB) | IPC |",
            "|---|---:|---|---:|---:|---:|---:|---:|"]
    for case, item in report["cases"].items():
        baseline = statistics.mean(item["languages"]["c"]["seconds"])
        for lang, data in item["languages"].items():
            times = [s * 1000 for s in data["seconds"]]
            counts = data["perf"].get("mean_counts", {})
            ipc = counts.get("instructions", 0) / counts["cycles"] if counts.get("cycles") and "instructions" in counts else None
            ipc_text = f"{ipc:.2f}" if ipc is not None else "—"
            mean = statistics.mean(times)
            rows.append(f"| {case} | {item['input']:,} | {lang} | {mean:.2f} ± {statistics.stdev(times):.2f} | "
                        f"{min(times):.2f}–{max(times):.2f} | {mean / 1000 / baseline:.2f}× | "
                        f"{max(data['peak_rss_kib']):,} | {ipc_text} |")
    rows.extend(["", "Time includes process startup. The ratio is mean time divided by C time for the same input. "
                 "RSS is the highest of three separate GNU time measurements. IPC uses perf’s user-space counts. "
                 "Checksums, individual timings, counter availability and toolchain details are in [samples.json](samples.json)."])
    return "\n".join(rows) + "\n"


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--case", action="append", metavar="NAME[=SIZE]", help=", ".join([*SIZES, *EXTRA]))
    p.add_argument("--odd-segment", type=int, default=6144, metavar="ELEMENTS",
                   help="segment capacity in all three sieve-odd implementations (default 6144)")
    p.add_argument("--verify-only", action="store_true", help="compile and compare checksums at small sizes by default")
    p.add_argument("--output", type=Path, help="new directory for versioned results (required for timing)")
    p.add_argument("--vitac", default=str(ROOT / "target/release/vitac"))
    p.add_argument("--baseline-vitac", help="also build and measure with a previous vitac binary")
    p.add_argument("--cc", default="clang")
    p.add_argument("--rustc", default="rustc")
    p.add_argument("--hyperfine", default="hyperfine")
    p.add_argument("--perf", default="perf")
    p.add_argument("--runs", type=int, default=30)
    p.add_argument("--warmup", type=int, default=5)
    p.add_argument("--perf-runs", type=int, default=10)
    p.add_argument("--cpu", type=int, help="pin runner and child processes to this logical CPU")
    args = p.parse_args()
    if not 1 <= args.odd_segment <= 65536:
        p.error("odd segment must contain 1 to 65536 elements")
    if args.runs < 2 or args.warmup < 0 or args.perf_runs < 0:
        p.error("need at least two runs and nonnegative warmup/perf counts")
    if args.verify_only and args.output:
        p.error("--verify-only does not write timing results")
    if not args.verify_only and (not args.output or args.output.exists()):
        p.error("select a fresh results directory with --output")
    sizes = {}
    for spec in args.case or SIZES:
        case, sep, raw = spec.partition("=")
        if case not in (SIZES | EXTRA) or case in sizes or (sep and not raw.isdecimal()):
            p.error(f"invalid or duplicate workload: {spec}")
        sizes[case] = int(raw) if raw else ((SMALL | {key: 1000 for key in EXTRA}) if args.verify_only else (SIZES | EXTRA))[case]
        if sizes[case] < 1:
            p.error("size must be positive")
    if args.odd_segment != 6144 and "sieve-odd" not in sizes:
        p.error("--odd-segment requires --case sieve-odd")
    os.environ["LC_ALL"] = "C"
    if args.cpu is not None:
        os.sched_setaffinity(0, {args.cpu})
    versions = {
        "vita": capture(args.vitac, "--version"),
        "c": capture(args.cc, "--version").splitlines()[0],
        "rust": capture(args.rustc, "-Vv"),
        "llvm_backend": capture("clang", "--version").splitlines()[0],
    }
    if args.baseline_vitac:
        versions["vita_baseline"] = capture(args.baseline_vitac, "--version")
    cpuinfo = Path("/proc/cpuinfo").read_text().splitlines()
    cpu_model = next(line.split(":", 1)[1].strip() for line in cpuinfo if line.startswith("model name"))
    report = {
        "date_utc": datetime.now(timezone.utc).isoformat(), "versions": versions,
        "repo_head": capture("git", "-C", ROOT, "rev-parse", "HEAD"),
        "working_tree": capture("git", "-C", ROOT, "status", "--short"),
        "vitac_sha256": digest(Path(shutil.which(args.vitac)).resolve()),
        "platform": platform.platform(), "cpu_model": cpu_model,
        "logical_cpus": sorted(os.sched_getaffinity(0)),
        "warmup": args.warmup, "runs": args.runs, "perf_runs": args.perf_runs,
        "flags": {"vita": ["-O2"], "c": C_FLAGS, "rust": RUST_FLAGS}, "cases": {},
    }
    if args.baseline_vitac:
        report["baseline_vitac_sha256"] = digest(Path(shutil.which(args.baseline_vitac)).resolve())
        report["flags"]["vita_baseline"] = ["-O2"]
    if args.cpu is not None:
        sysfs = Path(f"/sys/devices/system/cpu/cpu{args.cpu}/cpufreq")
        for field in ["scaling_governor", "energy_performance_preference"]:
            if (sysfs / field).exists():
                report[field] = (sysfs / field).read_text().strip()
    if not args.verify_only:
        versions["hyperfine"] = capture(args.hyperfine, "--version")
        if args.perf_runs and shutil.which(args.perf):
            versions["perf"] = capture(args.perf, "--version")
    with tempfile.TemporaryDirectory(prefix="vita-native-") as tmp:
        work = Path(tmp)
        compiled = {}
        for case, size in sizes.items():
            print(f"Building {case} ({size})", flush=True)
            binaries = compile_case(work / case, case, size, args)
            checksum = verify(binaries, size)
            print(f"  checksum {checksum} agrees", flush=True)
            compiled[case] = binaries
            report["cases"][case] = {
                "input": size, "checksum": checksum, "c_flags": c_flags(case),
                "sources_sha256": {p.name: digest(p) for p in sorted((HERE / case).glob("main.*"))},
                "languages": {},
            }
            if case == "sieve-odd":
                report["cases"][case]["segment_elements"] = args.odd_segment
        if args.verify_only:
            return
        args.output.mkdir(parents=True, exist_ok=False)
        for case, binaries in compiled.items():
            size = sizes[case]
            print(f"Measuring {case} ({size})", flush=True)
            times = wall_times(work / case, binaries, size, args)
            for lang, exe in binaries.items():
                report["cases"][case]["languages"][lang] = {
                    "seconds": times[lang], "peak_rss_kib": [peak_rss(exe, size, work) for _ in range(3)],
                    "perf": counters(exe, size, args, work)}
            (args.output / "samples.json").write_text(json.dumps(report, indent=2) + "\n")
        (args.output / "README.md").write_text(markdown(report))


if __name__ == "__main__":
    main()
