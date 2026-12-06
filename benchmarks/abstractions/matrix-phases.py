"""Time the allocation, initialization and dot-product phases of the native matrix benchmark."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(HERE.parent / "native"))
from materialize import materialize


def timed_source(size):
    original = (HERE.parent / "native/matmul/main.vita").read_text()
    code = materialize("matmul", size, original)
    edits = {
        "#stdlib::{io, process};": "#stdlib::{io, process, time};",
        "    $a = matrix();": "    $start = time::monotonic_ns();\n    $a = matrix();",
        "    $left: f64": "    $ready = time::monotonic_ns();\n    $left: f64",
        "    $checksum: f64": "    $filled = time::monotonic_ns();\n    $checksum: f64",
        "    // The checksum": "    $finished = time::monotonic_ns();\n    // The checksum",
        "    io::writeln(value);": """    io::writeln(value);
    print(ready - start);
    print(filled - ready);
    print(finished - filled);""",
    }
    for marker, replacement in edits.items():
        if code.count(marker) != 1:
            raise ValueError(f"matrix benchmark changed at {marker!r}")
        code = code.replace(marker, replacement)
    return code


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for label in ("before", "after"):
        parser.add_argument("--" + label, type=Path, required=True)
    parser.add_argument("--size", type=int, default=256)
    parser.add_argument("--runs", type=int, default=10)
    parser.add_argument("--cpu", type=int, required=True)
    args = parser.parse_args()
    if args.runs < 2:
        parser.error("use at least two runs")
    os.sched_setaffinity(0, {args.cpu})
    with tempfile.TemporaryDirectory() as scratch:
        work = Path(scratch)
        source = work / "matrix.vita"
        source.write_text(timed_source(args.size))
        order = ["before", "after"]
        for label in order:
            ir = work / (label + ".ll")
            subprocess.run([getattr(args, label).resolve(), "emit-llvm", source, "-o", ir], check=True)
            subprocess.run(["clang", "-O2", ir, "-lm", "-o", work / label], check=True)
        checksum = None
        samples = {label: [] for label in order}
        for i in range(args.runs + 2):
            for label in order if i % 2 == 0 else reversed(order):
                values = subprocess.check_output([work / label, str(args.size)]).split()
                actual, setup, fill, multiply = map(int, values)
                if checksum is None:
                    checksum = actual
                if actual != checksum:
                    raise ValueError("checksum mismatch")
                if i >= 2:
                    samples[label].append(dict(setup=setup, fill=fill, multiply=multiply))
        print(json.dumps(dict(cpu=args.cpu, size=args.size, checksum=checksum, nanoseconds=samples), indent=2))


if __name__ == "__main__":
    main()
