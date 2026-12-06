#!/usr/bin/env python3
"""Run from Vita checkout. Pass vitac and optionally the output JSON path."""
import json
import os
from pathlib import Path
import re
from subprocess import check_output, run
import sys
import tempfile

HERE = Path(__file__).resolve().parent
REBASE = re.compile(r"^([0-9a-f]+) <(.+)>:$")
INSN = re.compile(r"^\s*([0-9a-f]+):\t([0-9a-f ]+?)\s*\t(.+)$")


def profile(vitac, scratch, case, sizes):
    object_path = scratch / f"{case}.o"
    traced = scratch / f"{case}-trace"
    counted = scratch / f"{case}-count"
    source = Path("benchmarks/native")
    run([vitac, "-O2", "-c", source / case / "main.vita", "-o", object_path], check=True)
    for wrapper, target in [(HERE / "trace.c", traced), (source / "count-allocations.c", counted)]:
        run(["clang", "-O2", "-no-pie", object_path, wrapper,
             "-Wl,--wrap=malloc,--wrap=free", "-lm", "-o", target], check=True)

    disasm = check_output(["objdump", "-d", traced], text=True)
    site_by_pc = {}
    for line in disasm.splitlines():
        if label := REBASE.match(line):
            base, symbol = int(label[1], 16), label[2]
        if insn := INSN.match(line):
            operation = re.search(r"\bcall\s+\w+ <__wrap_(malloc|free)>$", insn[3])
            if re.match(r"call\b", insn[3]):
                pc = int(insn[1], 16) + len(insn[2].split())
                site_by_pc[pc] = (operation[1] if operation else "indirect",
                                  f"{symbol}+{pc - base:#x}")

    environment = os.environ.copy()
    if case == "list":
        for pc, (operation, site) in site_by_pc.items():
            if operation == "malloc" and site.startswith("__vita_cell_update+"):
                environment["VITA_CELL_UPDATE_ALLOCATION_PC"] = f"{pc:x}"

    profiles = {}
    for size in sizes:
        trace = run([traced, str(size)], check=True, text=True, capture_output=True, env=environment)
        count = run([counted, str(size)], check=True, text=True, capture_output=True)
        calls = bytes_ = frees = 0
        allocations, free_sites, callers = {}, {}, {}
        for line in trace.stderr.splitlines():
            operation, addr, number, requested = line.split()
            site_operation, site = site_by_pc[int(addr, 16)]
            assert operation == "caller" or site_operation == operation or (site_operation == "indirect" and operation == "free")
            number, requested = int(number), int(requested)
            if operation == "malloc":
                calls += number
                bytes_ += requested
                allocations[site] = {"calls": number, "requested_bytes": requested}
            elif operation == "caller":
                callers[site] = {"calls": number, "requested_bytes": requested}
            else:
                frees += number
                free_sites[site] = number
        assert trace.stdout == count.stdout
        assert count.stderr.strip() == f"malloc_calls={calls} requested_bytes={bytes_} nonnull_frees={frees}"
        profiles[size] = {"checksum": count.stdout.strip(), "malloc_calls": calls,
                          "requested_bytes": bytes_, "nonnull_frees": frees,
                          "allocation_sites": allocations, "free_sites": free_sites}
        if case == "list":
            for key in ("calls", "requested_bytes"):
                total = sum(site[key] for label, site in allocations.items()
                            if label.startswith("__vita_cell_update+"))
                assert sum(caller[key] for caller in callers.values()) == total
            profiles[size]["cell_update_callers"] = callers
    return profiles


with tempfile.TemporaryDirectory(prefix="vita-site-trace-") as tmp:
    vitac = Path(sys.argv[1]).resolve()
    results = {case: profile(vitac, Path(tmp), case, sizes)
               for case, sizes in [("list", [1, 2, 10_000, 1_000_000]), ("tree", [0, 1, 6, 19])]}
    output = json.dumps(results, indent=2, sort_keys=True) + "\n"
    if len(sys.argv) > 2:
        Path(sys.argv[2]).write_text(output)
    else:
        print(output, end="")
