"""Expand Vita array literals needed by the numeric benchmarks."""

MAX_SIZES = {"sieve": 100_000_000, "sieve-odd": 100_000_000, "matmul": 1024, "quicksort": 10_000_000}


def materialize(case: str, size: int, source: str) -> str:
    """Return Vita source with independent blocks sized for this invocation."""
    if case not in MAX_SIZES:
        return source
    if not 1 <= size <= MAX_SIZES[case]:
        raise ValueError(f"{case} size must be between 1 and {MAX_SIZES[case]}")
    if case == "sieve-odd":
        for name, length in (("base", 5000), ("primes", 1300), ("next", 1300), ("flags", 6144)):
            source = source.replace(f"[0 /* sieve-odd {name} */]", "[" + "0," * length + "]")
        return source
    if case == "sieve":
        # A 10,001-element base sieve covers square roots through 100 million.
        return source.replace("[0 /* base */]", "[" + "0," * 10_001 + "]").replace(
            "[0 /* segment */]", "[" + "0," * 4096 + "]"
        )
    if case == "matmul":
        return source.replace("[0.0 /* row */]", "[" + "0.0," * size + "]").replace(
            "[row() /* rows */]", "[" + "row()," * size + "]"
        )
    return (source.replace("[0 /* block */]", "[" + "0," * 256 + "]")
            .replace("[block() /* page */]", "[" + "block()," * 64 + "]")
            .replace("[page() /* pages */]", "[" + "page()," * ((size + 16383) // 16384) + "]"))
