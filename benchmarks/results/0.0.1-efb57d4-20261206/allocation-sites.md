# List and tree allocation sites at 0898b9a

Run from the repository root on x86-64 GNU/Linux with the baseline vitac and its stdlib.

```sh
python3 benchmarks/native/allocation-sites/trace.py /path/to/baseline/vitac trace.json
```

For each benchmark, the script compiles the unchanged source once with `vitac -O2 -c`, then links that same object separately against the site wrapper and against `benchmarks/native/count-allocations.c`. The site wrapper groups allocation requests by return address, resolved with linked `objdump` disassembly. For list's COW allocation it also unwinds one more frame to distinguish its build and walk callers. The script checks checksum, malloc call count, requested bytes, and non-null free count against the existing counter for every input. The free addresses can identify a caller of a tail-called release routine. They are not used for phase attribution.

Counts below use the default native benchmark sizes. Site offsets identify return addresses after calls.

| Case | Family | Sites | Requests | Requested bytes |
|---|---|---|---:|---:|
| List 1,000,000 | Build, combined Link and Node storage | main+0x85b | 1,000,000 | 184,000,000 |
| List 1,000,000 | Build, scalar loop-index COW | __vita_cell_update+0x71, called only from main+0x928 | 1,000,000 | 32,000,000 |
| List 1,000,000 | Build, initial Empty | main+0x79c | 1 | 72 |
| List 1,000,000 | Checksum, zero-initialized scalar cell before traversal loop | main+0x9a0 | 1 | 32 |
| List 1,000,000 | Input/runtime setup | remaining | 14 | 443 |
| **List total** | | | **2,000,016** | **216,000,547** |
| Tree 19 | Build, scalar value argument cells for children | __vita_function_22+0x4c, +0xca, main+0x94a, +0x9dc | 2,097,150 | 67,108,800 |
| Tree 19 | Build, scalar value argument cell for root | main+0x8ba | 1 | 32 |
| Tree 19 | Build, Node aggregates | __vita_function_22+0x13a, main+0xa4e | 1,048,575 | 109,051,800 |
| Tree 19 | Build, Branch aggregates | __vita_function_22+0x192, main+0xabc | 1,048,575 | 92,274,600 |
| Tree 19 | Build, Empty aggregates | __vita_function_22+0x1e5 | 1,048,576 | 75,497,472 |
| Tree 19 | Input/runtime setup | remaining | 14 | 438 |
| **Tree total** | | | **5,242,891** | **343,933,142** |

The list's second call to the same update routine, in the checksum loop at main+0xa80, never allocated for any profiled size. The tree's sum traversal had zero observed malloc calls. There were no cleanup malloc calls for either case. The two runs reported 2,000,016 and 5,242,891 non-null frees respectively. The trace measures requested allocation traffic. It cannot determine elapsed phase time, allocator overhead, RSS, or how frees and retains affect phase cost. Calls internal to shared libraries are outside the linker's wrapping scope.

[Raw allocation sites and caller counts](sites.json)
