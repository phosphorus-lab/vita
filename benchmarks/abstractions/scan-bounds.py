#!/usr/bin/env python3
"""Measure the same native scan with the array length inline and bound to a local."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
from time import perf_counter_ns

from run import NATIVE


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for version in ("before", "after"):
        parser.add_argument("--" + version, required=True, type=Path)
        parser.add_argument("--" + version + "-stdlib", required=True, type=Path)
    parser.add_argument("--cpu", required=True, type=int)
    parser.add_argument("--runs", type=int, default=8)
    parser.add_argument("--rounds", type=int, default=100_000)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    if args.runs < 2 or args.rounds < 1 or args.output.exists():
        parser.error("select at least two runs, a positive round count and a new output file")
    os.sched_setaffinity(0, {args.cpu})
    source = (NATIVE / "alias/main.vita").read_text()
    pattern = "* index < copy.len() {"
    if source.count(pattern) != 1:
        raise ValueError("expected one direct length bound in the alias benchmark")
    sources = {"inline": source, "local": source.replace(pattern, "$n = copy.len(); * index < n {")}
    result = {}
    checksum = None
    with tempfile.TemporaryDirectory() as work:
        directory = Path(work)
        for version in ("before", "after"):
            env = {**os.environ, "VITA_STDLIB": str(getattr(args, version + "_stdlib").resolve())}
            for variant, text in sources.items():
                name = f"{version}-{variant}"
                path = directory / (name + ".vita")
                path.write_text(text)
                ir = path.with_suffix(".ll")
                subprocess.run([getattr(args, version).resolve(), "emit-llvm", path, "-o", ir],
                               check=True, env=env)
                subprocess.run(["clang", "-O2", ir, "-lm", "-o", directory / name], check=True)
                result[name] = {"leaf_scan": "; array leaf scan/v1" in ir.read_text(),
                                "wall_ms": [], "instructions": [], "cycles": []}
                out = subprocess.check_output([directory / name, str(args.rounds)], text=True)
                if checksum is None:
                    checksum = out
                if out != checksum:
                    raise ValueError(f"checksum mismatch for {name}")
        for i in range(args.runs):
            names = list(result) if i % 2 == 0 else list(reversed(result))
            for name in names:
                command = [directory / name, str(args.rounds)]
                start = perf_counter_ns()
                out = subprocess.check_output(command, text=True)
                result[name]["wall_ms"].append(round((perf_counter_ns() - start) / 1e6, 3))
                counters = directory / "counters.csv"
                observed = subprocess.check_output(
                    ["perf", "stat", "--no-big-num", "-x,", "-o", counters,
                     "-e", "instructions:u,cycles:u", "--", *command], text=True)
                if out != checksum or observed != checksum:
                    raise ValueError(f"checksum mismatch for {name}")
                for line in counters.read_text().splitlines():
                    if not line or line.startswith("#"):
                        continue
                    value, _, event, *_ = line.split(",")
                    result[name][event.removesuffix(":u")].append(int(value))
    args.output.write_text(json.dumps(dict(cpu=args.cpu, rounds=args.rounds,
                                          checksum=checksum.strip(), cases=result), indent=2) + "\n")


if __name__ == "__main__":
    main()
