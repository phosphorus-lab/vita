#!/usr/bin/env python3
"""Measure setup/fill, sort and checksum with Vita's process-local monotonic clock."""

import argparse
import hashlib
import json
from pathlib import Path
import statistics
import sys
import subprocess
import tempfile

sys.dont_write_bytecode = True
from materialize import materialize


def instrument(source):
    source = source.replace("#stdlib::{io, process};", "#stdlib::{io, process, time};")
    source = source.replace(
        "    $data: usize[]",
        "    $setup_start = time::monotonic_ns();\n    $data: usize[]",
    )
    source = source.replace(
        "    sort(data, 0, size);",
        "    $sort_start = time::monotonic_ns();\n"
        "    sort(data, 0, size);\n"
        "    $checksum_start = time::monotonic_ns();",
    )
    return source.replace(
        "    io::writeln(checksum);",
        "    $finish = time::monotonic_ns();\n"
        "    io::writeln(checksum);\n"
        "    io::writeln(sort_start - setup_start);\n"
        "    io::writeln(checksum_start - sort_start);\n"
        "    io::writeln(finish - checksum_start);",
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--vitac", type=Path, required=True)
    parser.add_argument("--baseline-vitac", type=Path, required=True)
    parser.add_argument("--size", type=int, default=100_000)
    parser.add_argument("--warmups", type=int, default=2)
    parser.add_argument("--runs", type=int, default=9)
    parser.add_argument("--cpu", type=int)
    options = parser.parse_args()
    if options.runs < 1 or options.warmups < 0:
        parser.error("require a positive run count and a nonnegative warmup count")

    directory = Path(__file__).resolve().parent
    source = materialize(
        "quicksort", options.size, (directory / "quicksort/main.vita").read_text()
    )
    phases = ("setup_fill", "sort", "checksum")
    checksums = set()
    samples = {label: {phase: [] for phase in phases} for label in ("baseline", "candidate")}
    with tempfile.TemporaryDirectory(prefix="vita-quicksort-") as temporary:
        scratch = Path(temporary)
        program = scratch / "main.vita"
        program.write_text(instrument(source))
        compilers = {"baseline": options.baseline_vitac, "candidate": options.vitac}
        for label, vitac in compilers.items():
            subprocess.run(
                [str(vitac.resolve()), "-O2", str(program), "-o", str(scratch / label)],
                check=True,
            )
        for iteration in range(options.warmups + options.runs):
            order = list(compilers) if iteration % 2 == 0 else list(reversed(compilers))
            for label in order:
                command = [str(scratch / label), str(options.size)]
                if options.cpu is not None:
                    command = ["taskset", "-c", str(options.cpu), *command]
                output = subprocess.check_output(command, text=True)
                checksum, *durations = map(int, output.splitlines())
                checksums.add(checksum)
                if len(durations) != len(phases) or any(value < 0 for value in durations):
                    raise ValueError(f"invalid timing output from {label}: {output!r}")
                if iteration >= options.warmups:
                    for phase, duration in zip(phases, durations):
                        samples[label][phase].append(duration)
    if len(checksums) != 1:
        raise ValueError(f"quicksort checksums disagree: {sorted(checksums)}")
    medians = {
        label: {phase: statistics.median(values) for phase, values in timings.items()}
        for label, timings in samples.items()
    }
    print(json.dumps({
        "checksum": checksums.pop(),
        "size": options.size,
        "cpu": options.cpu,
        "runs": options.runs,
        "warmups": options.warmups,
        "compilers": {label: hashlib.sha256(path.read_bytes()).hexdigest()
                      for label, path in compilers.items()},
        "samples_ns": samples,
        "medians_ns": medians,
    }, indent=2))


if __name__ == "__main__":
    main()
