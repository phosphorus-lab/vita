# Vita Language Semantics v0.0.1

**Status:** Draft target specification. A smaller executable compiler/interpreter slice now exists; see [README.md](README.md) for implemented features and limits. Full conformance is not claimed.

The redesigned source language accepted by `vitac` is specified in the [shared bindings draft](docs/superpowers/specs/2026-12-03-vita-shared-bindings-design.md). The foundation syntax described here remains available through the `vita` binary.

**Date:** 2026-11-10.

**Scope:** Proposed semantics for a small, sequential systems-language core. This version identifies the specification, not a released toolchain. Syntax examples are illustrative; a complete grammar and ABI specification are separate work.

**Companion:** [Compiler architecture](DESIGN.md). This document defines the proposed source-language contract; the architecture document describes how to preserve and optimize it.

## 1. Core scope and priorities

The first implementation must execute small programs through both a reference interpreter and LLVM without profiles or an analysis runtime. It must reject unsupported constructs explicitly rather than silently weaken their semantics.

The proposed core includes integers, booleans, unit, functions, structured control flow, fixed-size arrays, tuples, structs, enums, shared/exclusive references, borrowed slices, explicit results, deterministic destruction, and a restricted form of generics. Implement these incrementally; an early compiler may support a clearly documented subset, but must not claim full conformance to this draft until that subset is complete.

The core excludes concurrency, atomics, MMIO, DMA, raw-pointer operations, user FFI/assembly, async functions, closures, trait objects, general operator overloading, implicit allocation, garbage collection, exception unwinding, and general algorithm synthesis. Kernel interfaces and a user-facing heap allocator require later specifications. General recursion is deferred until the target stack/resource policy is specified.

Fundamental safety must come from language rules, static checks, and explicit runtime checks. A successful debug run is never a premise of the type system or ownership checker.

## 2. Values, evaluation, and control flow

### Value model

- Integer types have explicit widths and signedness: `i8` through `i64`, `u8` through `u64`, and target-width `isize`/`usize`. Wider integers can be added later.
- Integer literals must fit their contextual type; unconstrained literals are a type error rather than an implicit target-dependent conversion.
- Array lengths are nonnegative compile-time constants representable as `usize`. No implicit array growth or allocation occurs.
- Structs and enums are nominal types. Only the active enum variant owns initialized payload fields.
- References are non-null, aligned, initialized, and valid for their statically established lifetime. Reference identity is not exposed as an integer in the core.
- A slice is a borrowed, valid contiguous region plus a length. Empty slices are legal but do not permit element access. Constructing arbitrary descriptors from raw addresses is outside the core.
- All values are initialized before use. A representation-level bit pattern that is invalid for a type cannot be created by safe core operations.

### Evaluation order

Except for the assignment rule below, operands, tuple/array elements, constructor fields, and call arguments evaluate left to right. Constructor expressions list fields in declaration order. Boolean `&&` and `||` short-circuit. An `if` evaluates only its selected branch; matches are exhaustive and select exactly one arm.

Each completed argument or constructor field is temporarily owned until transferred into the call or completed aggregate. If a later expression propagates a recoverable error, already initialized temporaries are cleaned up in reverse construction order. A fatal failure instead follows the abort policy in section 7.

An assignment first evaluates its right-hand expression into an owned temporary, then evaluates the target place, including any index check. On success it drops the old value if that place is still initialized, then installs the new value. If target evaluation propagates a recoverable error, the temporary is cleaned up. A move during right-hand evaluation updates initialization state; assignment must not drop a value that has already moved. Borrowing rules apply throughout evaluation, with no implicit two-phase borrowing in this version.

Returning evaluates and transfers the return value before cleaning up remaining callee-owned locals. A returned reference must not refer to storage destroyed by that cleanup. Function arguments become callee-owned on entry; parameters not moved out are cleaned up after body locals, in reverse parameter order.

Loop ranges are half-open. `for index in 0..length` evaluates and captures `length` once, visits increasing `usize` indices, and performs no iterations when the bound is zero. Ordinary block exit, `break`, and `continue` clean up the scopes they leave.

## 3. Arithmetic, checks, and observable behavior

Checked integer arithmetic is the default in every build mode. Debug and release must agree on defined results and failures.

| Operation | Proposed semantics |
|---|---|
| Integer addition, subtraction, multiplication, negation | Fail if the mathematical result is outside the destination type. |
| Signed division | Truncate toward zero; fail on zero divisor or minimum signed value divided by minus one. |
| Signed remainder | Follow truncating division and the dividend sign; fail on the same exceptional operands as signed division. |
| Unsigned division/remainder | Fail on zero divisor. |
| Bitwise operations | Operate on the specified fixed-width representation. |
| Shifts | Fail for a negative count or a count at least the width; left shift is checked multiplication by a power of two; signed right shift sign-extends. |
| Integer conversion | Widen only when value-preserving; narrowing or sign-changing conversions require an explicit range-checked operation. No implicit truncation. |
| Slice/array indexing | Require a `usize` index strictly below length, plus valid storage and borrowing. |

Explicit wrapping and saturating arithmetic can be supplied as distinct intrinsics; neither is the default. A fallible arithmetic API may return `Result` instead of aborting, but that is a distinct operation with distinct failure behavior.

A runtime check that fails terminates through a defined, non-returning failure handler. It does not become undefined behavior and is not automatically converted into a recoverable `Err`.

An optimization must preserve returned values, relevant memory effects, calls, resource transitions, and the order of defined failures relative to earlier observable effects. Removing a redundant check does not authorize removing another check, moving a destructor, or changing an error into an abort. Timing, binary size, and allocation addresses are not equivalence guarantees; timing/security policies require separate specifications.

## 4. Ownership and inference

### Moves and copies

Values are moved by default when passed by value, returned, or assigned into another owning place. A move transfers responsibility for destruction and leaves the source place unavailable until reinitialized. There is no implicit cloning, reference counting, or allocation.

The built-in `Copy` constraint permits duplication without ownership transfer. Integers, booleans, unit, and shared references are `Copy`; exclusive references are not. Arrays and tuples are `Copy` when their elements are. A user-defined aggregate may opt in only if every field is `Copy` and it has no custom destructor.

A mutable binding permits replacement and exclusive borrowing; immutability does not prevent moving ownership out of the binding. Mutation through an exclusive reference requires a valid exclusive loan, not mutable access to unrelated aliases.

### What is inferred

The compiler infers local value types where constraints determine them, move/copy decisions from those types, and borrow extents from control-flow uses. It does not infer ownership from runtime history or from how frequently a path executes.

Function parameter and return types declare the boundary contract:

- `value: Resource` consumes a non-`Copy` value.
- `value: &Resource` borrows shared access.
- `value: &mut Resource` borrows exclusive access.

At control-flow joins, a use is allowed only if the place is definitely initialized and available on every incoming path. Cleanup may use compiler-generated drop flags for values initialized or moved on only some paths. Loop analysis must reach a conservative static fixed point; profile evidence cannot resolve an ambiguous ownership state.

### Restricted aggregate moves

The core permits whole-value moves. Copying a `Copy` field is also allowed. Moving a non-`Copy` field out of an existing aggregate or indexed place is rejected in this initial model, avoiding general user-visible partially moved aggregates.

A consuming match may destructure a whole value without a custom destructor and transfer its active payloads to new owners. Values with custom destructors cannot be destructured by moving out their fields. Constructor temporaries and conditional local initialization still require precise internal cleanup state.

Disjoint-field borrow inference and more flexible partial moves are later extensions, not assumptions that the first checker needs to make.

## 5. Borrowing across function boundaries

### Borrow rules

- A shared borrow permits reads and compatible shared borrows, but prohibits mutation or invalidation of its referent. Interior mutability is outside this core.
- An exclusive borrow permits reads and writes and excludes conflicting access through the owner or other references.
- Reborrowing an exclusive reference suspends the conflicting permissions of its parent reference until the child loan ends. A shared reborrow can temporarily restrict an exclusive reference to shared access.
- Borrow duration follows possible uses, including uses through stored references, return values, and destructors. It is not merely the last direct expression naming the reference.
- An owner cannot move, be replaced, or be destroyed while doing so would invalidate a live borrow.
- The first implementation may conservatively treat projections of one aggregate as overlapping rather than accept unproved disjoint access.

Borrowing checks are static and have no required production tracking runtime. The interpreter may assert their invariants for implementation testing, but those assertions do not replace compile-time checks.

### Function signatures

Lifetime relationships are explicit when a function returns or stores borrowed access. Input-only reference lifetimes may be implicit fresh parameters; a returned borrow must identify the input lifetime it depends on. Named lifetime parameters do not extend the life of an owner and are erased before native code generation.

Illustrative syntax:

```text
enum AccessError {
    Empty
}

fn first<'data, Element>(data: &'data [Element]) -> Result<&'data Element, AccessError> {
    if data.len() == 0 {
        return Err(AccessError.Empty)
    }
    return Ok(&data[0])
}
```

The result cannot outlive the borrow of `data`. Returning a reference to a local array is rejected. A function selecting between references to two inputs must declare a result lifetime compatible with both inputs; callers may supply shorter borrows of longer-lived owners.

A non-`Copy` element cannot be moved through a shared or exclusive slice reference merely by indexing. Use a borrowed element, or an explicitly specified replacement operation that leaves the storage initialized.

Generic type parameters are invariant in this initial model. Checked lifetime shortening through reborrowing is supported; automatic variance inference, higher-ranked lifetime abstractions, and escaping closures are deferred. Structs or enums containing references must name and carry the associated lifetime requirements.

## 6. Restricted generics

Generic functions and aggregates are checked against their declared constraints, then instantiated ahead of time for concrete types. No runtime type lookup, dictionary passing, or dynamic dispatch is implied.

```text
fn identity<Value>(value: Value) -> Value {
    return value
}

fn duplicate<Value: Copy>(value: Value) -> (Value, Value) {
    return (value, value)
}
```

`identity` works for movable values without duplicating them. `duplicate` requires `Copy`; removing that constraint makes its body invalid for arbitrary `Value`.

The initial constraint vocabulary is deliberately small: built-in `Copy` plus the lifetime relationships needed for references. `Drop` is a reserved destruction protocol, not a general user-defined trait system. An unconstrained generic cannot perform integer arithmetic or invoke unknown methods. General traits, specialization, generic numeric operators, and user-defined operator overloading are deferred.

All reachable type instantiations must be finite. Polymorphic recursion and unbounded type-instantiation chains are rejected rather than handed to a runtime. Lifetimes are compile-time information and do not produce distinct runtime representations by themselves.

Each concrete instantiation lowers to Checked IR with its resolved types, effects, and layout dependencies. Later deduplication or inlining must preserve the same semantics; profiles never decide whether a generic body is well typed.

## 7. Recoverable errors and deterministic destruction

### Explicit errors

`Result<Value, ErrorType>` is an ordinary owning enum with `Ok(Value)` and `Err(ErrorType)` variants. It is not an exception channel. Pattern matching consumes or borrows the result according to ordinary ownership rules.

The propagation operator `?` is shorthand for a match: extract the success value, or transfer the error into the enclosing function result after cleaning up the scopes being exited. Initially, the error type must match exactly; no hidden conversion trait is required. The enclosing function must return a compatible `Result`.

For illustration, these functions return an owned `Output`:

```text
fn run(input: Input) -> Result<Output, Error> {
    let first = acquire_first()?
    let second = acquire_second()?
    let output = process(&first, &second, input)?
    return Ok(output)
}
```

If acquiring `second` returns `Err`, `second` was never initialized; `first` is destroyed, then the still-owned `input`, before the error leaves the function. If `process` returns `Err`, it has consumed `input`; the caller destroys `second` and then `first`, without dropping `input` again.

### Destruction order

1. On ordinary scope exit or recoverable propagation, destroy initialized, still-owned locals in reverse declaration order. Temporaries at the exit point are destroyed in reverse construction order before earlier locals.
2. Moved-out values are not destroyed at their former location. A value transferred into a return result is owned by the caller.
3. For an aggregate, invoke its custom destructor while its fields are valid, then destroy remaining owned fields in reverse declaration order. Arrays use reverse element order; tuples use reverse position order; enums destroy only the active payload.
4. The compiler prevents moving fields out of a custom destructor receiver and prevents recursively invoking destruction on that same receiver. Borrowing rules also apply to destructor bodies.
5. A destructor returns unit and cannot propagate a recoverable error to an implicit scope exit. It may handle a fallible operation internally; any fatal check failure follows the abort policy.

The compiler must ensure this destruction order is compatible with borrowed resources; it may reject a conflicting declaration/lifetime pattern rather than silently reorder destruction. Cleanup paths are generated from ownership and initialization state, never learned from observed exits.

Fallible finalization is explicit, for example `try_close(&mut resource) -> Result<(), CloseError>`. The caller handles failure while retaining ownership. A successful close updates the resource state so later destruction does not close it twice. The destructor is not a channel for reporting a hidden close error.

### Fatal failures

Bounds errors, default checked-arithmetic failures, and explicit abort terminate without unwinding. No destructor execution after a fatal failure is guaranteed; required earlier observable effects remain ordered before the failure. A destructor that aborts can prevent all later cleanup.

Recoverable errors therefore perform deterministic cleanup; fatal failures do not promise cleanup. Debug and release must preserve that distinction. External process termination and hardware failures are outside the language cleanup guarantee.

## 8. Checked IR, reference interpretation, and LLVM

Use a small **semantic Checked IR** between the frontend and LLVM IR. This is an intentional separation: LLVM remains the optimization and code-generation infrastructure, but is not the only representation in the compiler.

Checked IR retains resolved types, explicit checked arithmetic and bounds operations, ownership/resource transitions, initialization state, branch/loop structure, and cleanup/failure edges. Scalars may use SSA; addressable values use typed storage slots with specified initialization and lifetime semantics.

`?` lowers to ordinary branches, moves, cleanup, and return. It introduces no hidden exception mechanism. Compiler-generated cleanup must be visible to the reference interpreter before LLVM lowering.

The reference interpreter executes this semantic IR using logical storage identities and explicit checks, not unrestricted native pointers. It must use the selected target integer widths and layout constraints even when running on a different host. Its observable output includes return/failure results and ordered test-visible effects such as destruction events.

LLVM lowering expands checked operations into appropriate intrinsics, comparisons, branches, loads/stores, calls, and terminal failure handling. It must guard exceptional division operands before executing a potentially undefined LLVM instruction and preserve observable cleanup/failure order. Borrowing facts justify accesses; they do not become unproved `noalias`, `inbounds`, or overflow promises.

The initial proof checker works on a small whitelist of Checked IR rules, not the full LLVM semantics. LLVM lowering, ordinary LLVM optimizations, and native code generation remain trusted components. LLVM module verification checks structural validity, not semantic preservation. Interpreter/native differential tests can reveal defects but do not prove the entire backend correct.

Any later analysis runtime is independently optional. Its observations attach to stable Checked IR sites and propose transformations; neither the interpreter nor a baseline native build requires it.

## 9. First proof rule: a redundant loop bounds check

Do not start with a general-purpose equivalence prover. Start with one replayable rule for a canonical half-open array/slice loop.

The checker reconstructs all required facts from current Checked IR:

- A valid, live slice and its length are captured for the loop, with borrowing that prevents invalidation.
- The index has type `usize`; the true branch of `index < length` dominates the access.
- The load uses that exact index value and that exact slice/length version, not a later reload or a different expression.
- No intervening call or effect can invalidate the required storage or descriptor facts. Unknown effects cause rejection of this rule.
- The replacement removes only that redundant bounds-failure branch, preserving the load, surrounding effects, cleanup, other checks, and loop control flow.

The canonical zero-to-length loop is the first accepted shape. More elaborate induction, arithmetic discharge, loop rewrites, and guarded specialization need additional rules; they are not implied by this one.

A proof record identifies the rule, relevant control-flow/value/borrow facts, original IR, and expected replacement. The checker verifies the precise rewrite shape rather than accepting an arbitrary replacement program with a plausible range predicate. Unknown or malformed evidence retains the original check. No profile is needed to discover or justify this rule.

An accumulator overflow check remains unless a separate supported rule discharges it. The reference interpreter and native executable must also agree for zero-length inputs and all boundary cases.

## 10. Implementation sequence and conformance cases

The **v0.0.1 foundation** is a baseline compiler and reference interpreter, not the complete proof-guided research pipeline:

1. Specify and implement an executable slice: fixed-width values, functions, control flow, arrays, and shared borrows; emit Checked IR and native code through LLVM.
2. Add the ownership, exclusive-borrow, aggregate, result/cleanup, and restricted-generic rules in small tested increments. Identify unsupported features explicitly until implemented.
3. Establish agreement between reference interpretation and zero-profile native execution, including checked failures and destruction order.
4. As the first optimization milestone, add only the bounds-check rule from section 9.
5. Only after that baseline and rule are validated, add independently enabled instrumentation and candidate discovery. This is later architecture work, not a prerequisite for v0.0.1.

Required conformance cases for the applicable implemented subset:

| Case | Expected result |
|---|---|
| Use after moving a non-`Copy` local | Compile-time rejection. |
| Read a local initialized on only one incoming branch | Compile-time rejection. |
| Conflicting shared/exclusive loans | Compile-time rejection. |
| Access a parent exclusive reference during a conflicting child reborrow | Compile-time rejection. |
| Return a reference to local storage | Compile-time rejection. |
| Return an input borrow within its declared lifetime | Accepted; access remains valid. |
| Duplicate an unconstrained generic value | Compile-time rejection unless `Copy` is required. |
| Propagate an error after initializing two owned locals | Reverse-order destruction, exactly once each when destructors return normally. |
| Propagate an error during aggregate construction | Only initialized temporaries are destroyed. |
| Return or move an owned value | No second destruction at the original location. |
| Fatal checked-arithmetic or bounds failure | Defined non-unwinding failure; no subsequent cleanup guarantee. |
| Signed minimum divided by minus one | Defined arithmetic failure in every build mode. |
| Enter a zero-length loop | No element access; normal cleanup. |
| Remove a bounds check but trigger unrelated overflow | Original overflow behavior remains. |
| Delete all profiles or disable analysis support | Baseline semantics are unchanged. |

Compare normalized results and ordered observable events, not incidental native addresses or wall-clock timing. Freeze target configuration and semantic version for each comparison. Later performance comparisons against Rust or other LLVM-based languages must match overflow behavior, error/abort policy, allocation strategy, workload, and target features.

## 11. Decisions still requiring a separate specification

- Complete grammar, module/import rules, visibility, and diagnostics.
- Initial target triple, supported layouts, calling convention, entry point, and exact abort/failure reporting interface.
- Stack limits, recursion policy, resource exhaustion, and future allocation failure semantics.
- User-facing unsafe/FFI, concurrency, kernel capabilities, and timing/security contracts.
- Future traits, richer generic constraints, field-sensitive borrowing, and partial moves.

These are explicit limits of the draft, not permission to infer unspecified behavior from debug runs. The proposed core rules above are the starting contract for implementing Vita v0.0.1 incrementally.
