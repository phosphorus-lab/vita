"""Measure the original and explicitly partitioned odd-only Vita sieves."""
import argparse
import json
import math
import os
from pathlib import Path
import random
import statistics
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
NATIVE = HERE.parents[1] / "native"
ROOT = HERE.parents[2]
sys.path.insert(0, str(NATIVE))
from materialize import materialize


def prime_count(limit):
    primes = bytearray([1]) * (limit + 1)
    primes[:2] = bytes(2)
    for p in range(2, math.isqrt(limit) + 1):
        if primes[p]:
            primes[p*p::p] = bytes((limit-p*p)//p + 1)
    return sum(primes)


def build(directory, vitac):
    for name, template in [("original", NATIVE / "sieve-odd/main.vita"),
                           ("chunk", HERE / "chunk.vita")]:
        src = directory / f"{name}.vita"
        src.write_text(materialize("sieve-odd", 100_000_000, template.read_text(), odd_segment=32768))
        args = ["-c", "-o", directory / "chunk.o"] if name == "chunk" else ["-o", directory / name]
        subprocess.run([vitac, "-O2", "--experimental-auto-parallel", src, *args], check=True)
    # Give the compiled Vita entry a symbol the pthread harness can call.
    subprocess.run(["objcopy", "--redefine-sym", "main=vita_sieve_chunk", directory / "chunk.o"], check=True)
    subprocess.run(["clang", "-O2", "-pthread", HERE / "threads.c", directory / "chunk.o", "-lm",
                    "-o", directory / "partitioned"], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpus", required=True, help="up to eight distinct physical cores, specified as logical CPU IDs")
    parser.add_argument("--runs", type=int, default=15)
    parser.add_argument("--warmup", type=int, default=3)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    allowed = os.sched_getaffinity(0)
    cpus = list(map(int, args.cpus.split(",")))
    if not 1 <= len(cpus) <= 8 or not set(cpus) <= allowed or args.runs < 1 or args.warmup < 0:
        parser.error("invalid CPU list or repetitions")
    siblings = [Path(f"/sys/devices/system/cpu/cpu{i}/topology/thread_siblings_list").read_text().strip() for i in cpus]
    if len(set(siblings)) != len(cpus):
        parser.error("select CPUs on different physical cores")
    budgets = sorted({n for n in [1, 2, 4, 8, len(cpus)] if n <= len(cpus)})
    order = [("partitioned", n) for n in budgets] + [("original", 1)]
    samples = {f"{name}/{n}": [] for name, n in order}
    limit = 100_000_000
    vitac = ROOT / "target/release/vitac"
    with tempfile.TemporaryDirectory(prefix="vita-sieve-") as temp:
        directory = Path(temp)
        build(directory, vitac)
        # Empty ranges, prime squares, segment and partition edges.
        for small in (1, 2, 3, 4, 9, 25, 49, 121, 65535, 65536, 65537, 131077):
            expected = prime_count(small)
            for n in budgets:
                actual = int(subprocess.check_output([directory / "partitioned", str(small), str(n)]))
                if actual != expected:
                    raise ValueError((small, n, expected, actual))
        rng = random.Random(1729)
        try:
            for iteration in range(-args.warmup, args.runs):
                rng.shuffle(order)
                for name, n in order:
                    os.sched_setaffinity(0, cpus[:n])
                    cmd = [directory / name, str(limit)]
                    if name == "partitioned":
                        cmd.append(str(n))
                    start = time.perf_counter()
                    output = subprocess.check_output(cmd)
                    elapsed = time.perf_counter() - start
                    if int(output) != 5_761_455:
                        raise ValueError((name, n, output))
                    if iteration >= 0:
                        samples[f"{name}/{n}"].append(elapsed)
        finally:
            os.sched_setaffinity(0, allowed)
    report = dict(limit=limit, segment=32768, checksum=5_761_455, cpus=cpus,
                  siblings=siblings, runs=args.runs, warmup=args.warmup, samples_seconds=samples,
                  revision=subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT,text=True).strip(),
                  cpu=next(s.split(":",1)[1].strip() for s in Path("/proc/cpuinfo").read_text().splitlines()
                           if s.startswith("model name")))
    args.output.write_text(json.dumps(report,indent=2) + "\n")
    for case, times in samples.items():
        print(f"{case}: {statistics.median(times)*1000:.2f} ms")


if __name__ == "__main__":
    main()
