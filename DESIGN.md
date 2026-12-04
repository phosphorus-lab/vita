# Vita: Proof-Directed Ahead-of-Time Compilation

**Status** Both source frontends target Checked IR. The interpreter, LLVM emitter, proof checkers and foundation observation runtime are implemented. See the [README](README.md) for supported commands and the [redesign implementation plan](docs/redesign-implementation.md) for the newer frontend.

**Date:** 2026-11-10.

**Language baseline:** [Vita Language Semantics v0.0.1](LANGUAGE.md). The architecture extends beyond this initial language foundation; later milestones are not claims of implemented support.

**Context:** Vita is a systems language intended for applications and eventual SolitaOS kernel development. All language and compiler design and implementation belong in `vita/`; `solitaos/` is for OS-specific work. A small semantic Checked IR precedes LLVM IR, which remains the selected optimization and code-generation IR. Syntax, commands, and component names below remain proposals.

> Learn where to optimize during development. Establish why the transformation is valid at build time. Ship native code without the analysis runtime.

## 1. Decision and scope

Build a **proof-directed ahead-of-time compiler with an optional analysis runtime**.

The runtime does not replace the compiler, infer the meaning of the program, or enumerate every possible execution. It records evidence that helps an offline analyzer propose transformations. The compiler accepts those transformations only when it can establish their correctness, either unconditionally or behind a verified guard with an ordinary compiled fallback.

The v0.0.1 foundation is a baseline compiler and reference interpreter. The first proof milestone follows with one redundant bounds-check rule; specialization and analysis-driven discovery come later. The eventual synthesis scope is **specializations and redundant-check elimination**, not arbitrary replacement algorithms. Ownership, lifetimes, and resource cleanup come from the language and compiler, never from frequency statistics.

| Decision | Consequence |
|---|---|
| Small semantic Checked IR before LLVM IR | The interpreter and initial proof checker share a limited semantic model; LLVM handles subsequent optimization and code generation. |
| Profiles are optional and untrusted | A never-executed program can still compile safely. |
| Debug and release share language semantics | Release does not silently disable overflow, bounds, or lifetime requirements. |
| Proofs authorize transformations | Ten million successful tests do not justify removing a check. |
| Guards must also be verified | A likely condition alone is insufficient for generating a fast path. |
| Unknown means retain baseline behavior | Timeout, missing evidence, or unsupported reasoning does not become an assumption. |
| No production analysis runtime | Release may still contain small checks, failure handlers, and explicit support routines. |

This combines existing ideas from PGO, abstract interpretation, partial evaluation, invariant inference, and translation validation. The proposed contribution is their integration with ownership, effects, and an auditable release pipeline—not a claim that bounds-check elimination or profiling is new.

## 2. Architecture

```mermaid
graph LR
    Source[Source] --> Frontend[Types, ownership, effects]
    Frontend --> IR[Semantic Checked IR]
    IR --> Interpreter[Reference interpreter]
    IR --> Validate[Proof and guard validation]
    Validate --> Accepted[Verified or unchanged Checked IR]
    Accepted --> Lowering[LLVM IR]
    Lowering --> Backend[LLVM optimization and codegen]
    Backend --> Release[Release executable]
    IR --> Debug[Instrumented debug executable]
    Debug --> Candidates[Observations and candidate generation]
    Candidates -. Untrusted hints .-> Validate
```

**The authoritative inputs are language semantics and semantic Checked IR, not a trace.** Profiles never replace source semantics. The reference interpreter and initial proof checker operate before LLVM lowering.

1. Parse and type-check source; validate ownership, borrowing, and declared effects.
2. Construct canonical semantic Checked IR with explicit checks, cleanup/failure paths, and frontend-validated ownership, lifetime, and resource facts. It can be interpreted directly or lowered to LLVM IR.
3. For an optional analysis build, insert probes at stable Checked IR sites, lower through LLVM, and link the independently enabled diagnostic runtime.
4. Run tests, fuzzers, integration workloads, and optionally bounded symbolic exploration.
5. Analyze observations offline and produce a bounded set of candidate transformations.
6. In a release build, regenerate semantic Checked IR and match compatible candidates to it.
7. Validate each candidate; accept a proof, build a verified guarded variant, or leave the original IR unchanged.
8. Lower validated Checked IR to LLVM IR, then optimize and generate native code through LLVM. Lowering, ordinary LLVM optimization passes, and the backend remain trusted. Emit an optimization report and optional proof sidecar.

Static optimization discovery also feeds step 7. Simple invariants must not require a training run merely because the architecture supports profiling.

| Build mode | Included components | Intended use |
|---|---|---|
| Checked | Baseline compiler, language-required checks | Establish correctness without profiles. |
| Analyze | Checked program plus probes and diagnostic support | Discover candidates and reproduce bugs. |
| Release | Baseline checks minus justified removals; optional guarded specializations | Deploy without the analyzer. |

Analyze mode changes timing, memory use, and potentially scheduling. It is not guaranteed to reproduce every release execution, particularly at hardware boundaries.

The modes above describe the target architecture. The first v0.0.1 implementation needs only baseline reference and native execution, without analysis support or learned optimizations.

## 3. Language safety baseline

The concrete proposed core rules, including recoverable errors and destruction order, are specified in [LANGUAGE.md](LANGUAGE.md). The list below includes longer-term requirements such as unsafe and kernel effect boundaries; those are not all part of the v0.0.1 core.

The language needs the following rules before profiling is useful:

- **Ownership:** One owner of a movable resource; no use after move; deterministic destruction on normal scope exit and early return.
- **Borrowing:** Shared references do not permit unsynchronized mutation; exclusive references prevent competing access for the borrow duration. Interior mutability requires an explicit synchronization abstraction.
- **Memory:** Safe references have valid provenance, alignment, extent, initialization, and lifetime. Slice descriptors carry a valid pointer and length; raw construction is checked or explicitly unsafe.
- **Arithmetic:** Fixed-width integers have specified semantics. The proposed default is checked overflow in both debug and release; wrapping and saturating operations are explicit alternatives.
- **Failure:** Bounds errors, division errors, and checked overflow take a specified non-returning failure path. The initial freestanding target uses a non-unwinding handler; it does not promise destructor execution after a fatal failure.
- **Effects:** Allocation, blocking, synchronization, volatile I/O, and unsafe operations are represented explicitly. An annotation such as `no_alloc` or `no_block` is checked transitively, including through indirect-call summaries.
- **Unsafe boundaries:** FFI, raw pointers, assembly, and hardware access require declared contracts. Their correctness is not learned from successful calls.

There is no garbage collector, JIT, or hidden heap allocation requirement. Allocators and support libraries remain explicit dependencies when a program uses them.

This is a safety design for the well-defined safe subset, conditional on correct unsafe contracts, compiler components, and target assumptions. It is not a claim to prove all application properties, prevent deadlock, or guarantee stack capacity. Kernel stack limits and recursion need a separate resource policy.

A programmer-written precondition must be discharged by callers, enforced by a boundary check, or clearly marked as an unsafe obligation. An unproved source-level safety obligation is a compile error—not an optional optimization to skip.

## 4. Semantic Checked IR and LLVM lowering

Use a small semantic Checked IR as the shared execution model for reference interpretation and proof checking. Enforce ownership, borrowing, and lifetime rules in the frontend, then retain the facts and explicit operations needed to preserve them. LLVM IR remains the downstream optimization and code-generation IR.

In this document, **Checked IR** is a distinct semantic representation, not LLVM IR plus metadata and not a new LLVM dialect. Scalars can use typed SSA; addressable storage and resource transitions have explicit initialization, borrowing, and cleanup semantics. Keep its initial instruction set small enough to interpret and audit.

Illustrative semantic operations, not literal LLVM instructions; atomic and volatile operations are reserved for later kernel stages:

```text
slice.load.checked(slice, index) -> value | bounds_failure
int.add.checked(left, right) -> value | overflow_failure
int.div.checked(dividend, divisor) -> value | division_failure
resource.borrow.shared(owner) -> borrow
resource.borrow.exclusive(owner) -> borrow
resource.end_borrow(borrow)
resource.drop(owner)
atomic.load(location, ordering) -> value
volatile.load(location) -> value
```

Lower checked addition through the appropriate LLVM overflow intrinsic and a failure branch. Guard signed division against both zero and the minimum-integer divided by minus-one case before executing `sdiv`. Lower slice access with explicit bounds checks before the load, and introduce `inbounds` pointer assumptions only when justified. Compile-time borrow operations need not emit instructions; observable destruction lowers to effectful calls or control flow.

Perform candidate validation and authorized rewrites on Checked IR. Instrumentation is attached to its stable semantic sites and survives lowering as explicit probes. Bind semantic records and proof witnesses to the exact IR and pipeline stage; any pass that changes dependent IR must preserve and remap those facts or invalidate them. Optional LLVM metadata may be dropped and must not be the sole mechanism enforcing safety.

LLVM verification checks IR well-formedness, not language safety or transformation equivalence. In particular, `llvm.assume`, `nsw`, `nuw`, `inbounds`, and pointer attributes must follow established facts, never merely observed behavior. The initial checker proves selected Checked IR rules, not arbitrary LLVM transformations; the lowering implementation must separately respect LLVM poison and undefined behavior. Do not first lower a defined source failure into LLVM undefined behavior and expect a later pass to restore the check.

Required IR information:

| Information | Why it must survive into verification |
|---|---|
| Integer width, signedness, overflow mode | Mathematical-integer proofs are not automatically valid for machine integers. |
| Pointer provenance, region, extent, alignment | An in-range integer does not establish a valid memory access by itself. |
| Ownership and borrow scopes | An access may be in bounds but use dead or concurrently mutable storage. |
| Memory versions and effect summaries | A fact established before a write or call may no longer hold. |
| Failure edges and observable effects | Moving a failure before an earlier write can change program behavior. |
| Target layout and calling convention | Pointer width and ABI assumptions affect generated code. |

An unchecked operation is introduced only with a discharge record tied to its current IR context. Proof-bearing facts are invalidated or re-established when a transformation changes their dependencies.

For example, bounds elimination replaces only the bounds-related failure edge. It does not implicitly remove arithmetic checks, synchronization, or cleanup. Lowering must not invent backend assumptions such as no-overflow flags or unreachable paths without justification.

## 5. Analysis runtime and profile format

### Runtime split

**Hosted programs:** Diagnostic instrumentation can use shadow metadata, allocation tracking, stack information, and detailed error reports within a configurable budget.

**Kernel analysis builds:** Keep target-side probes small. Use preallocated per-CPU buffers with a reentrancy-safe reservation scheme, bounded logging, and no allocation or blocking in interrupt context. Move expensive analysis to a host process or emulator environment. Buffer overflow drops observations and records a loss counter; dropped data reduces opportunity, not safety.

Candidate observations include scalar ranges, branch outcomes, loop shapes, slice lengths, alignment, dynamic dispatch targets, and allocation/escape events. Object identifiers should be allocation-generation identifiers rather than reusable raw addresses. Record synchronization events when supported; wall-clock order alone is not a happens-before relation.

Do not log arbitrary buffers, secrets, or complete memory images by default. Raw traces are optional local diagnostic artifacts, not material that must be shipped.

### Evidence envelope

Each profile records:

- Format version, compiler and LLVM versions, pass-pipeline identity, language-semantics version, and instrumentation version.
- Canonical IR and dependency fingerprints; target triple, data layout, ABI, and target features.
- Relevant configuration, conditional-compilation settings, unsafe contracts, and effect summaries.
- Stable source/IR site identifiers, observation summaries, sample counts, and loss counters.
- Workload identifiers and diagnostic findings, without treating coverage as a proof.

Each candidate records its transformation template, exact IR region, proposed predicate or guard, dependency set, and estimated benefit. Observation records are explicitly marked **observed**, never **proven**.

A proof record is separate: it includes the proposition, proof method and witness, all assumptions, the checker version, and hashes of both the original and replacement IR. A matching hash identifies content; it does not certify correctness.

Version one requires exact profile compatibility. Later versions may remap stale observations as discovery hints, but must generate fresh proofs against current IR. Cached proofs are accepted only after dependency checks and successful replay.

Profiles and certificates are untrusted files: bound sizes and nesting, validate identifiers, reject unsupported schemas, and never execute embedded content. Corrupt or incompatible input yields a visible diagnostic and a baseline build unless the user explicitly requires that artifact.

## 6. Candidate generation

This section describes later milestones; v0.0.1 does not require a candidate generator.

Start with a small, typed transformation language rather than unrestricted code synthesis:

1. **Range discharge:** Remove a bounds check when control flow, slice validity, and stable borrowing establish it.
2. **Arithmetic discharge:** Remove a checked-operation failure edge when the exact machine arithmetic preconditions hold.
3. **Value specialization:** Optimize a hot scalar parameter under a pure guard, retaining the original implementation as fallback.
4. **Finite dispatch specialization:** Generate a direct-call fast path for a stable discriminant when dispatch and effect equivalence can be established.

The generator may use ordinary static analysis, invariant templates, profiling, or bounded concolic exploration. Its output is always a suggestion. An AI-based generator could eventually suggest the same typed candidates, but it would have no authority to approve them.

Use profiles to prioritize difficult or profitable opportunities, not to encode all observed values into machine code. Limit variants per site, total code growth, proof fuel, and estimated guard cost. Benchmark the resulting release executable: instrumented hotness is only a hypothesis about performance.

Do not synthesize ownership, remove synchronization, move allocations to the stack based only on observed escape behavior, or replace arbitrary algorithms in version one. These require substantially stronger reasoning about resources and observable behavior.

## 7. Verification and acceptance

### Correctness obligation

Let `Original` be the checked IR region, `Replacement` its candidate, and `Assumptions` its established entry facts. For every admitted state, the replacement must preserve the original language-visible behavior: returned values, memory effects, calls, resource transitions, and failures in their specified order. If a transformation changes a loop, termination behavior must also be preserved.

For a guarded specialization, prove all of the following:

1. Evaluating the guard is defined, bounded, side-effect-free, and does not introduce an earlier failure.
2. On states where the guard is true, the specialized region preserves the original behavior.
3. On states where the guard is false, the compiled fallback preserves the original behavior.
4. Values and memory facts used by the guard remain valid through the specialized region.

The guard must use the same captured values consumed by the fast path. Checking a shared value and then reloading it is not generally safe.

The initial verifier supports local sequential regions and treats unknown effects and concurrency operations as barriers. It does not pretend that a sequential proof establishes a concurrent transformation. Extending across those barriers requires an explicit concurrency and memory model.

### Proof mechanisms

Start with only the canonical loop bounds-check rule defined in [LANGUAGE.md](LANGUAGE.md). Replay its exact dominance, value identity, slice validity, and borrow conditions, and accept only the prescribed removal of one redundant check. Do not begin with an arbitrary Original/Replacement equivalence prover.

Later rules may add intervals, affine loop induction, and selected bitvector-aware rewrites. Loop invariants require initialization, preservation, and use-site proofs; successful iterations alone establish none of these universally.

For each rule, specify how it respects overflow and failure edges. Keep memory-lifetime evidence separate from numeric range evidence and require both for memory operations.

An SMT solver may later generate witnesses or discharge more complex obligations. In strict mode, accept only supported results whose proofs can be checked independently. Unsupported proof formats or an unexplained `UNSAT` result do not become certificates. A prototype that trusts solver answers must label the solver as part of its trusted computing base rather than claiming independent proof checking.

### Decision table

| Result | Compiler action |
|---|---|
| Unconditional equivalence established | Apply the transformation; remove only discharged checks. |
| Equivalence established under a verified guard | Emit fast path plus original compiled fallback. |
| Predicate refuted | Discard that candidate or propose a different guarded candidate. |
| Proof unknown, unsupported, or out of budget | Keep original checked IR. |
| Malformed or stale optimization artifact | Warn and ignore it; fail only under an explicit require-artifact policy. |
| Source violates a required static safety rule | Reject compilation. |
| Analysis run reports a memory violation | Report and quarantine the affected profile; do not turn the violation into an assumption. |

A refuted optimization is not necessarily a program bug. Likewise, a diagnostic trace does not prove all other executions safe. CI can separately require clean analysis runs before accepting a release.

### Trusted computing base

The trusted base includes language, Checked IR, and LLVM semantics, the frontend and ownership/effect checker, IR construction, the proof checker, transformation application, Checked IR-to-LLVM lowering, ordinary LLVM optimization passes and backend, linker, and declared hardware/unsafe contracts. The analyzer and candidate generator are outside it. The reference interpreter is an executable semantic oracle for testing, not a proof that native lowering is correct.

Proof-directed optimization does **not** make the entire compiler formally verified. A backend defect can still miscompile validated IR. Keep discharge records bound to exact IR, verify those bindings when applying transformations, and use differential testing of generated code as an additional—not mathematical—defense.

## 8. Worked examples

All code in this section is pseudocode, not an established Vita syntax.

### A. Checked division

```text
fn divide(dividend: i32, divisor: i32) -> i32 {
    return dividend / divisor
}
```

With the proposed arithmetic rules, both division by zero and `I32_MIN / -1` fail. Seeing only `divide(10, 2)`, `divide(20, 4)`, and `divide(30, 6)` proves neither that division is always valid nor that the result is always five.

A legal guarded lowering is:

```text
if divisor != 0 && !(dividend == I32_MIN && divisor == -1) {
    return native_signed_divide(dividend, divisor)
} else {
    return original_checked_divide(dividend, divisor)
}
```

This illustrates correctness, not a guaranteed speedup: the guard may cost as much as the original checks, so the cost model may retain the original code. Removing the guard requires proof of both exceptional cases being impossible. A `NonZero<i32>` type alone does not rule out the signed overflow case.

### B. Loop bounds elimination

```text
fn sum(data: SharedSlice<u32>) -> u64 {
    let mut total: u64 = 0
    for index in 0..data.len() {
        total = checked_add(total, widen_u64(data[index]))
    }
    return total
}
```

Required facts are:

- The slice is valid and remains alive under a shared borrow.
- Its descriptor and backing storage cannot be invalidated during the loop.
- `index` starts at zero, advances without overflow, and reaches the load only while `index < data.len()`.
- No unsafe alias or hardware actor violates the declared borrow contract.

The compiler can remove the element bounds check, including for an empty slice because the body is then unreachable. It must retain `checked_add` unless it separately proves that accumulation fits in `u64`. A wider accumulator is not a universal overflow proof on a target with sufficiently large addressable slices.

This example should normally succeed through static discovery alone. Profiles are not a prerequisite for basic optimization.

### C. Profile-proposed specialization

Suppose a hot call repeatedly passes the scalar parameter `stride = 1` into a pure, valid indexed-processing routine. The analyzer proposes a contiguous specialization:

```text
if stride == 1 {
    return verified_contiguous_variant(data, count)
} else {
    return original_checked_variant(data, count, stride)
}
```

The verifier still has to account for indexing arithmetic, bounds, aliasing, and failure behavior for **every** admitted `count` on the fast path—not just observed counts. Additional preconditions belong in a defined guard, or the relevant checks stay inside the fast path.

If the routine writes output before a later invalid access, unconditionally hoisting that access failure before those writes changes behavior. A legal design can guard a fully valid fast path and send all other inputs to the original routine, preserving its effect and failure order.

## 9. Kernel execution boundaries

Kernel support is a later stage, not a reason to weaken the safety model.

| Boundary | Required policy |
|---|---|
| Interrupts and reentrancy | Handler entry has an explicit effect/context contract. Probes must tolerate nesting. Never infer non-interruption from a trace. |
| SMP shared memory | Use ownership, atomics, or synchronization abstractions with validated contracts. Do not infer race freedom from observed schedules. |
| Atomic operations | Preserve required ordering and observable operations. A cached value does not justify removing future loads or fences. |
| MMIO and volatile accesses | Preserve access count, order, width, and target-required semantics. Guards cannot speculatively read devices. |
| DMA | CPU-access permission is unavailable while a device owns a buffer; reacquisition requires actual device completion and platform coherence/barrier actions. |
| FFI and assembly | Require explicit ABI and effect summaries. Unknown effects form optimization barriers. |
| Interrupt-critical code | Enforce no-allocation/no-blocking contracts and a separate stack/resource policy. |

Model DMA as a resource-state transition:

```text
CpuOwned<Buffer>
    -- submit, consuming CPU access --> DeviceOwned<Buffer>
    -- verified completion protocol --> CpuOwned<Buffer>
```

The type system can prevent safe CPU references during device ownership. It cannot prove that arbitrary hardware actually obeys a driver contract. Completion, address mapping, IOMMU configuration where applicable, and cache maintenance remain explicit platform obligations. Reacquisition must not be triggered merely by a timeout or an observed typical transfer duration.

A shared borrow alone is insufficient if DMA or unsafe code can still write the storage. Safe APIs must prevent that situation. Similarly, disabling local interrupts does not exclude another CPU or a DMA engine.

Ordinary semantic equivalence does not prove constant-time behavior, worst-case latency, power use, or microarchitectural security. Disable profile-driven branching in regions with a constant-time policy unless a dedicated analysis approves it. Deadline-critical code requires separate timing validation on the target.

## 10. Release artifact and build policy

The release executable contains native program code, required language checks, verified guards and fallbacks, and explicitly permitted support routines. It contains no trace recorder, shadow-analysis heap, invariant miner, solver, or JIT. A fallback is normal ahead-of-time-compiled code, not deoptimization into an interpreter.

Removing the analyzer does not imply removing all runtime work. Bounds failures, compiler arithmetic helpers, memory primitives, allocators, or platform failure hooks may remain where required. Define a target-specific allowlist and inspect the linker map and imported symbols rather than claiming a literally runtime-free binary.

Certificates and optimization reports are build artifacts; they need not be embedded in the executable or checked at boot.

Proposed developer workflow, with command names still provisional:

```text
vita build --mode checked
vita build --mode analyze
vita test --record build/workload.profile
vita analyze build/workload.profile --out build/candidates
vita build --mode release --candidates build/candidates --report build/optimization-report.json
vita build --mode release
```

The final command intentionally uses no profile and must remain supported. These commands are not available in this repository yet.

For reproducibility, release inputs include an explicit profile/candidate digest, compiler and target configuration, deterministic candidate ordering, and deterministic proof-fuel and code-size budgets. Do not silently select the newest profile from a mutable directory. A wall-clock timeout may abort the build, but should not silently choose a different optimized artifact under a deterministic-build policy.

The report records each source site, transformation, proof assumptions, retained checks, guard/fallback choice, and rejection reason. It should distinguish `proven`, `guarded`, `retained`, and `rejected`; no status may be derived from a confidence percentage alone.

## 11. Implementation roadmap

**IR pipeline:** A small semantic Checked IR for reference interpretation and initial proof checking, followed by LLVM IR for optimization and native code generation. This separates the limited proof model from the full LLVM execution model.

**Recommended implementation language:** Rust. This remains a proposed engineering choice; LLVM IR is the confirmed direction.

Logical components:

| Component | Responsibility |
|---|---|
| Frontend | Syntax, types, borrowing, contracts, effects. |
| Semantic Checked IR | Explicit checks, initialization/cleanup/failure edges, stable sites, and frontend memory/resource facts. |
| Reference interpreter | Execute the supported Checked IR semantics with target-aware arithmetic and ordered observable effects. |
| LLVM lowering | Translate Checked IR without introducing undefined behavior for defined source operations. |
| Instrumentation passes and analysis runtime | Bounded observations and diagnostics; hosted and freestanding configurations. |
| Offline analyzer | Profile parsing, candidate generation, profitability estimates. |
| Proof checker | Replay approved proof rules against exact IR. |
| Verified Checked IR transformation passes | Apply only authorized rewrites; retain original fallback regions. |
| LLVM optimizer and native backend | Preserve explicitly lowered semantics; remain part of the trusted computing base. |
| Reporting and artifact validation | Explain decisions and audit release dependencies. |

### Milestone 1 — v0.0.1 foundation: semantics before learning

Use [LANGUAGE.md](LANGUAGE.md) as the proposed semantic contract. Implement a small sequential hosted subset, semantic Checked IR, its reference interpreter, and baseline native compilation through LLVM. Expand ownership, cleanup, and restricted generics incrementally with explicit unsupported-feature diagnostics. Require zero-profile tests before adding instrumentation; no analysis runtime or general synthesis engine is needed for this foundation.

### Milestone 2 — One end-to-end proved optimization

Implement only the canonical loop bounds-check rule with replayable witnesses and an exact rewrite shape. Demonstrate removal of a redundant check without removing independent overflow checks or changing effect order. Validate generated code against the reference interpreter before expanding the proof vocabulary.

### Milestone 3 — Optional observations

Add bounded trace collection, artifact compatibility checks, an offline candidate generator, and an explainable decision report. Demonstrate that deleting, corrupting, or changing a profile affects opportunity or diagnostics, not language safety.

### Milestone 4 — Verified guarded specialization

Add a single parameter-specialization template, a pure guard checker, and an original-code fallback. Exercise both branches and all failure conditions. Measure release speed and code size, including guard miss costs; ship no specialization without evidence of benefit under the chosen policy.

### Milestone 5 — Freestanding execution

Choose one ISA and ABI; audit failure hooks, support symbols, stack policy, atomics, MMIO, and driver contracts. Run hosted differential tests and emulator integration tests before hardware tests. Do not extend sequential proof rules across device or concurrency boundaries.

### Milestone 6 — Broader proofs, separately justified

Consider proof-producing SMT, cross-function contracts, resource-lifetime optimizations, and constrained algorithm substitutions. Each new transformation family gets its own semantics, proof rules, counterexamples, and validation suite.

The v0.0.1 foundation is milestone 1. Milestone 2 establishes the first proof-directed optimization; milestones 3–4 extend that baseline into an analysis-guided demonstration. These later capabilities must not be prerequisites for a safe baseline compiler.

## 12. Validation and acceptance criteria

The design is ready to become an implementation only when its tests make the trust boundary observable.

| Test | Required result |
|---|---|
| Compile with no profile | Working checked native executable. |
| Train only on nonzero divisors; run with zero | Defined division failure remains. |
| Run `I32_MIN / -1` after ordinary training inputs | Defined overflow failure remains. |
| Exercise zero-length slices and boundary indices | Correct results or specified bounds failure; no invalid access. |
| Remove loop bounds checks but force accumulator overflow | Overflow behavior remains unchanged. |
| Refute a candidate or exhaust proof fuel | Candidate rejected; original implementation retained. |
| Supply corrupt, unsupported, or stale evidence | Clear diagnostic; no stale optimization is accepted. |
| Modify a certificate, replacement IR, dependency, or ABI | Certificate replay or compatibility validation fails. |
| Force a guard miss | Original compiled fallback produces the correct behavior. |
| Fail after observable writes | Baseline and optimized versions agree on effect and failure order. |
| Saturate instrumentation buffers | Explicit loss accounting; no new semantic assumptions. |
| Introduce an intervening unknown effect | Dependent facts invalidated; unsafe hoisting rejected. |
| Audit the release linker map and dependencies | No analysis-runtime component is linked. |
| Repeat a pinned build | Identical output under the defined reproducibility policy. |

Use property-based generation of small well-typed programs and compare reference, checked-native, and optimized-native results, including observable effect traces. Exhaustively test reduced-width integer versions of rewrite rules where feasible, then separately test actual target widths and backend lowering. Fuzz parsers, the candidate checker, and artifact compatibility paths.

Test the checker with deliberately invalid witnesses, not only proofs produced by the analyzer. Track check removal, proof cost, guard hit/miss rates, binary growth, and release performance. Test success is evidence of implementation quality, not a substitute for the proof obligations.

For kernel stages, include adversarial scheduling and device simulation, then target-specific testing. Absence of failures in those runs is not proof of race freedom or hardware correctness.

## 13. Limits and open decisions

- **All paths:** Exhaustively analyzing arbitrary programs is impossible in general. Unbounded loops, input spaces, concurrency, and undecidable properties prevent the debug runtime from being a universal verifier.
- **General synthesis:** Inventing a replacement algorithm is a different problem from verifying a bounded rewrite. Keep it outside version one; later candidates still require a precise specification and equivalence argument.
- **Safety versus performance:** Zero analysis-runtime dependency is achievable by architecture. Zero checks or universal speedups are not requirements and cannot be promised.
- **Formal claims:** Checkable optimization proofs are the initial goal; whole-compiler verification and complete kernel correctness are not implied.
- **Project boundary:** Vita language/compiler work belongs in `vita/`; SolitaOS-specific integration belongs in `solitaos/`. The experimental subset and current CLI are documented in [README.md](README.md); future workflow examples do not imply broader implemented support.

Before implementation, confirm the first hosted target and failure-reporting interface, and review the proposed v0.0.1 rules in [LANGUAGE.md](LANGUAGE.md). That draft selects checked arithmetic, explicit recoverable results, deterministic ordinary cleanup, and non-unwinding fatal failures. Kernel targets, unsafe/FFI interfaces, and their failure policies remain later decisions; no profile-driven lifetime or synchronization changes are permitted.

**Bottom line:** The debug runtime is a discovery instrument. The compiler remains the authority on semantics. Release code contains only the transformations that can be justified, along with whatever checks are still necessary.
