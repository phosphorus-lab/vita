"""Measure native elapsed and process CPU time under one to eight CPUs."""
import argparse
import json
import os
from pathlib import Path
import platform
import random
import resource
import statistics
import subprocess
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpus", required=True, help="up to eight available CPU IDs on different physical cores")
    parser.add_argument("--end", type=int, default=100_000_000)
    parser.add_argument("--modulus", type=int, default=32749)
    parser.add_argument("--runs", type=int, default=15)
    parser.add_argument("--warmup", type=int, default=3)
    parser.add_argument("--vitac", type=Path, default=ROOT / "target/release/vitac")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    cpus = [int(x) for x in args.cpus.split(",")]
    if not 1 <= len(cpus) <= 8 or len(set(cpus)) != len(cpus) or not set(cpus) <= os.sched_getaffinity(0):
        parser.error("select 1 to 8 distinct CPUs available to this process")
    topology = [(Path(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list")
                 .read_text().strip()) for cpu in cpus]
    if len(set(topology)) != len(cpus):
        parser.error("choose CPUs on distinct physical cores")
    if not (0 <= args.end <= 2**32 - 1 and 0 < args.modulus <= 2**64 - 1
            and args.runs >= 1 and args.warmup >= 0):
        parser.error("invalid input or repetition count")

    # The polynomial modulo m repeats every m indices.
    cycles, tail = divmod(args.end, args.modulus)
    def partial(n):
        return sum((i*i+i) % args.modulus < 1234 for i in range(n))
    checksum = (cycles * partial(args.modulus) if cycles else 0) + partial(tail)
    vita = [str(args.vitac.resolve()), "-O2", str(HERE / "count.vita")]
    clang = ["clang", "-std=c11", "-O2", "-pthread", str(HERE / "count.c")]
    rust = ["rustc", "-C", "opt-level=2", "-C", "overflow-checks=yes", str(HERE / "count.rs")]
    builds = {"vita": vita, "vita-auto": vita + ["--experimental-auto-parallel"],
              "c": clang, "rust": rust, "c-manual": clang + ["-DMANUAL_THREADS"],
              "rust-manual": rust + ["--cfg", "manual_threads"]}
    def read(*cmd):
        return subprocess.check_output(cmd, text=True, cwd=ROOT).strip()
    report = dict(revision=read("git", "rev-parse", "HEAD"), kernel=platform.release(),
                  cpu=next(s.split(":", 1)[1].strip() for s in Path("/proc/cpuinfo").read_text().splitlines()
                           if s.startswith("model name")), cpus=cpus, siblings=topology,
                  clang=read("clang", "--version").splitlines()[0], rustc=read("rustc", "--version"),
                  vitac=read(str(args.vitac.resolve()), "--version"),
                  end=args.end, modulus=args.modulus, checksum=checksum, warmup=args.warmup,
                  runs=args.runs, flags=builds, samples={})
    budgets = sorted({n for n in (1, 2, 4, 8, len(cpus)) if n <= len(cpus)})
    order = [(name, n) for name in builds for n in budgets if n > 1 or "manual" not in name]
    rng = random.Random(42)
    with tempfile.TemporaryDirectory(prefix="vita-range-count-") as temp:
        for name, flags in builds.items():
            subprocess.run([*flags, "-o", Path(temp) / name], check=True)
        allowed = os.sched_getaffinity(0)
        try:
            for iteration in range(-args.warmup, args.runs):
                rng.shuffle(order)
                for name, n in order:
                    os.sched_setaffinity(0, cpus[:n])
                    command = [Path(temp) / name, str(args.end), str(args.modulus)]
                    if "manual" in name:
                        command.append(str(n))
                    before = resource.getrusage(resource.RUSAGE_CHILDREN)
                    start = time.perf_counter()
                    output = subprocess.check_output(command)
                    elapsed = time.perf_counter() - start
                    after = resource.getrusage(resource.RUSAGE_CHILDREN)
                    cpu = after.ru_utime-before.ru_utime + after.ru_stime-before.ru_stime
                    if int(output) != checksum:
                        raise ValueError(f"{name}: expected {checksum}, got {output!r}")
                    if iteration >= 0:
                        report["samples"].setdefault(f"{name}/{n}", []).append([elapsed, cpu])
        finally:
            os.sched_setaffinity(0, allowed)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    for name, samples in sorted(report["samples"].items()):
        wall, cpu = map(statistics.median, zip(*samples))
        print(f"{name:16s} {wall*1000:8.1f} ms elapsed  {cpu*1000:8.1f} ms CPU")


if __name__ == "__main__":
    main()
