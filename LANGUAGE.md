# Vita language design

This draft describes the shared-binding language. The [README](README.md) documents the syntax and features implemented by `vitac`.

## Intent

For effortless efficiency, bindings can reuse an existing value. The programmer chooses whether a value update affects one binding or every binding that currently shares the value. The examples here cover local bindings in a single thread.

## Approaches

- **Independent values at declaration.** Each name has independent value semantics. Shared mutation would need a separate alias declaration. Small scalar copies are cheap.
- **Ordinary shared writes.** A declaration from a name shares its storage and a plain write changes every alias. A reader needs to account for aliases even at ordinary writes.
- **Share on binding and choose at the update.** The redesign adopts this approach. An ordinary update affects one binding. The `&` marker makes a shared update visible at the point where it can occur.

## Fundamental primitive types

The first version of the redesign has this primitive type set.

| Group | Names |
| --- | --- |
| Signed integers | `i32`, `i64`, `i128` |
| Unsigned integers | `usize`, `u32`, `u64` |
| Floating-point numbers | `f16`, `bf16`, `f32`, `f64`, `f128` |
| Boolean values | `bool` |
| Text | `char`, `str` |

The two 16-bit floating types use IEEE binary16 (`f16`, 10 fraction bits) and bfloat16 (`bf16`, 7 fraction bits). Decimal literals, parsing, conversions and arithmetic round to nearest with ties to even. Their arithmetic rounds each result to the declared format. Conversions between `f16`, `bf16`, `f32` and `f64` are explicit through `T::from(value)`. See the implemented primitive table in the README for current operations.

Binary `&`, `^`, `|`, `<<` and `>>` operate on same-type integers. Shift counts must be nonnegative and less than the type's width; a violation is a checked failure. Left shifts discard bits above the width, and right shifts are arithmetic for signed integers and logical for unsigned integers. `f32` and `f64` expose exact IEEE representations through `from_bits` and `to_bits` using `u32` and `u64` respectively.

### String storage

The compiler chooses the backing storage for the text bytes of a `str`. A string literal uses stack storage when the compiler can establish that its bytes stay unchanged through all aliases and that the chosen stack frame covers the last use of every reference. Other strings use heap storage.

A string returned by reference needs backing storage that covers the caller's uses. The rule uses heap storage when the compiler cannot establish a suitable stack frame. At last use, the stack space becomes reusable or the heap allocation is freed.

## Local declarations

In `$name = expression;`, the compiler infers the binding's type from the initializer and the available type context.

When the context leaves the numeric type open, an ordinary integer literal defaults to `i32`, a floating-point literal to `f32`, and an unsigned integer literal to `u32`. For example, `$n = 10;` infers `i32`, while `$n: i64 = 10;` uses the declared `i64`.

A local declaration starts with `$` followed by the binding name. An optional type follows a colon. `$count: i32 = 10;` declares `count` as a signed 32-bit integer initialized to `10`.

```text
$a: i32 = 5;
$b: i32 = a;
b += 1; // a = 5, b = 6
```

A typed declaration uses the same sharing rules as the other binding examples. Here `b` starts by sharing the cell of `a` and detaches when written.

## Conditionals

A conditional expression places `?` after the condition. The selected block supplies the value of the expression.

```text
$grade = score >= 50 ? {
    "pass"
}! {
    "fail"
};
```

A conditional statement places `?` before the first condition. Each `!?` introduces another condition. Conditions are tested in order until one is true. The final `!` introduces the fallback block.

```text
? score >= 50 {
    passed.add(1);
}!? score >= 40 {
    review.add(1);
}! {
    failed.add(1);
}
```

## Match

`value => { ... }` evaluates the value once and selects the first matching case in source order. Only that case runs. The wildcard `_` matches any remaining value.

```text
$score = grade => {
    'A' => 90,
    'B' => 80,
    _   => 0,
};
```

Use `|` to give alternatives for a single subject. A multi-subject match uses a parenthesized list of subjects and one comma-separated pattern per subject in each case. Subjects are evaluated once, from left to right. All patterns in a case must match their corresponding subjects.

```text
$label = (count, ready) => {
    1 | 2, true => "ready",
    _, false    => "waiting",
    _, _        => "other",
};
```

A value-producing match yields the selected case's value and must cover every possible combination of its subjects. Cases for both `true` and `false` cover a `bool`. A standalone match runs the selected case for its effects and may leave some inputs uncovered.

### Enum variants and payloads

An enum variant can carry a value. In a match pattern such as `Reading::Ready(n)`, the name `n` binds the payload for the duration of that case. Matching both variants of `Reading` covers every possible value. Alternatives in the same pattern must introduce the same payload binding with the same type.

```text
enum Reading {
    Ready(i32),
    Pending,
}

$value = reading => {
    Reading::Ready(n) => n,
    Reading::Pending   => 0,
};
```

### Recursive aggregates

Records and enums can refer to themselves or each other through fields and payloads. A recursive type must admit a finite value. An enum with a terminating variant can represent a list, and a record with an array of children that can be empty can represent a tree. A cycle of mandatory fields or payloads with no finite base is rejected. Generic recursion must reach a finite set of concrete type instances. Fields and payloads use the ordinary sharing and update rules.

### Result

`Result<D, E>` carries either a successful value of type `D` or an error of type `E`. Write `Ok(value)` and `Err(error)` to construct a result or match its payload. The qualified spellings `Result::Ok` and `Result::Err` work in either position. In a call, a local callable or function of the same name takes precedence.

```text
enum Result<D, E> {
    Ok(D),
    Err(E),
}

parse_int(input) => {
    Result::Ok(n)    => counter.add(n),
    Result::Err(err) => report_error(err),
}
```

`result.unwrap()` evaluates the receiver once and returns the same payload binding as matching `Result::Ok(value)`. On `Result::Err` it stops execution with a checked failure at the call site.

Vita has no `try` keyword. A function can pass an error to its caller by returning the value of a match expression.

An explicit `return` inside a block, conditional expression or match arm exits the current function, method or closure. Its operand must match that function's result type. Only arms that reach the end of the expression must agree on the expression's type. For example, in `$n = ready ? { 4 }! { return "unavailable"; };` the binding receives an integer on the first path, and the function returns a string immediately on the second. Already evaluated effects are preserved and pending operands and assignments are skipped.

```text
fn parse_double(input: str) -> Result<i32, str> {
    parse_int(input) => {
        Ok(n)    => Ok(n * 2),
        Err(err) => Err(err),
    }
}
```

## Loops

All three loop forms start with `*`. The header determines how the loop runs.

| Form | Behavior |
| --- | --- |
| `* { ... }` | Repeat the block unconditionally. |
| `* expression { ... }` | Evaluate the condition before each iteration. Run the block while the condition is true. |
| `* statement { ... }` | The header specifies a `for` loop, as in the iteration binding below. |

For example, `* n < 3 { n += 1; }` increments `n` while it is below three. The array example defines the behavior of the `n: items` header. Which other statements may serve as loop headers is open.

`* n:items { ... }` visits the elements of an array in index order. Each iteration binds `n` to the current element and executes the block.

`* ch: txt { ... }` evaluates the string expression once and visits its Unicode scalars in index order. Each iteration binds a fresh `char`. Changing that binding or reassigning the source during the loop leaves the remaining sequence intact. An empty string runs the body zero times.

```text
$sum = 0;
* n:[10, 20, 30] {
    sum += n;
}
```

After the loop, `sum` is `60`.

## Binding and update rules

1. `$a = 5;` initializes a new binding. `$b = a;` joins `b` to the same logical cell as `a`. A later declaration from either name joins the cell that name refers to at that point.
2. `b = c;` rebinds `b` to the logical cell that `c` currently refers to. The assignment reuses that cell and changes only the reference held by `b`.
3. `b += 1;` updates only `b`. If the cell is shared, `b` leaves that cell and receives its own value. This applies symmetrically to every binding in the group.
4. `&b += 1;` updates the cell that `b` currently refers to. Every binding to that cell sees the new value.
5. Passing `&b` to a function, as in `increment(&b)`, gives its parameter shared-write access to the cell of `b`.
6. `&b = value;` replaces the contents of the cell captured from `b` before evaluating `value`. Whole arrays retain their shape on every axis, including runtime-sized axes. Whole structs and enums require the same nominal type. Every alias observes the replacement, while references to previous members keep their original cells.

An arithmetic update computes the checked result before changing a cell or moving a binding to another cell. Two independently declared values can be equal and still belong to different cells. In the shared-write examples, `&` grants access to a logical cell. The compiler chooses its physical representation.

## Examples

Each row starts with `$a = 5;` followed by `$b = a;`.

| Further operations | `a` | `b` |
| --- | ---: | ---: |
| `b += 1;` | 5 | 6 |
| `a += 1;` | 6 | 5 |
| `&b += 1;` | 6 | 6 |
| `b += 1;` then `&b += 1;` | 5 | 7 |

After the same declarations, adding `$c = b;` and then running `&b += 1;` makes `a`, `b`, and `c` all read `6`. With independent declarations `$a = 5;` and `$b = 5;`, `&b += 1;` produces `a = 5` and `b = 6`.

After `$a = 5;`, `$b = a;`, and `$c = 20;`, running `b = c;` and then `&b += 1;` gives `a = 5`, `b = 21`, and `c = 21`.

## Methods with an implicit receiver

A `struct` defines a data type that can be used on its own. An `impl` block adds functions and methods for that type. `Counter::init()` is called on the type, and `.{ ... }` constructs a fresh value of the enclosing type. An instance method receives the instance implicitly, and a leading dot accesses one of its fields. The parameter list contains only the explicit arguments. Declare a field as `field: T` or leave its type inferred with `field`. Generic struct fields require explicit types.

```text
struct Counter {
    value,
}

impl Counter {
    fn init() {
        .{
            value = 10,
        }
    }

    fn get() {
        .value
    }

    fn add(n) {
        .value += n;
    }
}
```

For a generic struct, the impl header declares one type parameter per struct parameter in order. Given `struct Box<Item>`, a header of `impl Box<T>` binds `T` throughout the block, including method signatures and bodies. A struct named `T` in the surrounding module stays available outside that scope.

In `b.get()`, `.value` reads the field on `b`. The receiver's access stays live through the call.

## Field updates on shared records

An ordinary write to a shared field creates separate storage for the new field value and changes the field reference for the receiver binding. Untouched shared fields keep their shared storage. If the bindings share a record's field mapping, the receiver needs its own mapping or an override for the updated field. The compiler can update a field in place when it can establish that the receiver is the only live way to access it.

```text
$counter = Counter::init();
$other = counter;
other.add(4);
counter.get(); // 10
other.get();   // 14
```

The write in `add` gives `other.value` its own storage. If both records also had a `limit` field, their references to `limit` would still point to the same field storage.

### Shared writes through a receiver

Shared receiver calls follow the same `&` rule as `&b += 1;`. For each write, the target is the current logical cell of the field selected by the method. Every live reference to that cell sees the update. If an earlier ordinary write gave the field a separate cell, the shared write reaches that cell.

If `player.pos` holds a struct, `&player.pos = next;` replaces its fields together. A previous binding to `player.pos` sees the new fields. A previous binding to `player.pos.x` keeps its original cell. For an enum, the variant and its active payload change together. The replacement must have the same nominal type, including type arguments. The destination shares the source's member cells. This rule also applies to a struct or enum selected by an array index. The target is selected before evaluating the right-hand side. Self-assignment succeeds, and a replacement that would introduce an ownership cycle fails before changing the destination.

For a two-field `Counter`, start with `value = 10` and `limit = 20`, then create `$other = counter;`. In this example, `raise_limit(n)` adds to `.limit`, and the draft spelling `(&other).method()` denotes a call with shared-write permission. The rows show consecutive operations with both bindings available for inspection.

| Operation | `counter.value` | `other.value` | `counter.limit` | `other.limit` |
| --- | ---: | ---: | ---: | ---: |
| `other.add(4);` | 10 | 14 | 20 | 20 |
| `(&other).raise_limit(1);` | 10 | 14 | 21 | 21 |
| `(&other).add(1);` | 10 | 15 | 21 | 21 |

The first write gives `other.value` a new cell. The next write reaches the `limit` cell that both records still share. The final write reaches the separate `value` cell now held by `other`.

## Fixed arrays and slices

An array type such as `i32[3]` stores exactly three `i32` elements. Array indices have type `usize`. An index must be less than the array length. An out-of-range index is a bounds failure.

In an array declaration, empty brackets take the length from the initializer. The element count must be known when the value is created and may be determined at runtime. For example, `$a: i32[] = [10, 20, 30];` declares an array of length three. Given a runtime `usize` value `n` within the slice bounds, `$middle: i32[] = a[0..n];` declares an array of length `n` that initially shares the selected element cells.

`$a = [10, 20, 30];` infers `i32[3]` because the elements default to `i32` and the literal contains three elements.

Dimensions in a multidimensional array type are written outermost first. The declaration `$a: i32[2][3] = [[10, 20, 30], [40, 50, 60]];` creates an array with two rows of three `i32` values. `a[1][2]` selects `60`. Every axis can have its own length, and every sibling subarray must have the same shape. This rule applies recursively, so two planes in a three-dimensional array must agree in both their row count and their row length. All leaf elements have the same type. A dimension can be zero, as in `$a: i32[2][0] = [[], []];`.

Empty brackets allow an axis to take its length from the value. For example, `i32[][3]` accepts any row count and requires three elements per row. `i32[][]` accepts any rectangular two-dimensional `i32` array. A whole-array rebind can change lengths on the axes declared with empty brackets. Assignment through an index that replaces a subarray must match the selected subarray's shape. A statically known mismatch is a compile error. A mismatch discovered while constructing a value or attempting an assignment is an array length failure. Successful assignments preserve the usual element sharing.

A shared assignment such as `&obj.items = source;` or `&a[0] = source;` replaces the element mapping in the selected array cell. Both forms require the source to match the destination's existing shape on every axis. Assignment to the same field or index through a receiver or parameter with shared-write access follows this rule. The target and any indices are resolved before the right-hand expression runs. Aliases of the destination array see the new mapping. References to former elements and slices within the array retain their selected cells. The destination and source share the replacement's element cells and use independent mappings for ordinary writes. Self-assignment leaves the mapping intact. An assignment that would make the destination cell reachable through its new contents fails before it changes the mapping.

An ordinary assignment such as `a[0] = source;` changes the indexed location through the receiving binding. Existing aliases to the previously selected subarray keep that subarray.

An array element follows the same sharing rule as a record field. An ordinary write separates the selected element if it is shared. A write through `&` updates the current cell of that element, and every reference to that cell sees the update. Other elements keep their existing references.

```text
$a: i32[3] = [10, 20, 30];
$b: i32[3] = a;

b[1] += 5;   // a[1] = 20, b[1] = 25
&b[0] += 1;  // a[0] = 11, b[0] = 11
```

A slice such as `a[0..2]` initially shares the current cells of elements `0` and `1`. The range excludes its upper endpoint. A write through a slice uses the same ordinary and shared update rules as array indexing.

Strings use zero-based Unicode scalar indices. For a `str` value `s`, `s[i]` yields a `char` when `i < s.char_count()`, and `s[start..end]` yields a `str` when `start <= end <= s.char_count()`. Violations raise an index bounds error. For example, if `s = "Aก🙂B"`, then `s[2]` is `'🙂'` and `s[1..3]` is `"ก🙂"`. Combining marks occupy their own indices. `s.byte_at(i)` and `s.slice(from, to)` use byte offsets, and the byte slice checks UTF-8 boundaries.

`a[start..=end]` includes both endpoints for arrays and strings. The indices must satisfy `start <= end < length`, with string length measured in Unicode scalars. Equal endpoints select one element. For example, `"Aก🙂B"[1..=2]` yields `"ก🙂"`. An inclusive array slice shares element cells in the same way as a half-open slice.

Both endpoints of `a[start..end]` have type `usize`. The range is valid when `start <= end <= len`, where `len` is the length of the view being sliced. Equal endpoints give an empty slice, including `a[len..len]`. A reversed range or an endpoint beyond the view's length is a bounds failure.

For a three-element array, `a[1..1]` and `a[3..3]` are empty. The ranges `a[2..1]` and `a[1..4]` fail the bounds check. For an empty array, `a[0..0]` is valid.

A slice changes the length of its outermost axis and preserves the lengths of all inner axes. An empty slice of a matrix with three columns therefore has shape `[0][3]`, including when three was determined at runtime. Assigning it to an `i32[][]` binding preserves that shape. Two zero-row matrices with different column counts have different shapes and cannot appear together as sibling planes in a rectangular array. A typed empty literal uses the inner dimensions specified by its type, and trailing `[]` dimensions default to zero when the literal provides no length for them.

### Logical indices and backing storage

Each array or slice view presents a contiguous logical index range. The compiler chooses how to lay out or share the backing storage. The mapping can use a base address and element stride, with exceptions for detached elements. A single range rule can describe consecutive elements with a common stride. A provable contiguous layout can use direct addressing.

Immediately after `b[1] += 5;` in the example above, `b` can use the original buffer as its base rule and one exception that maps index `1` to the new cell containing `25`.

A logical pointer into an array or slice identifies its captured view and an index. Advancing the pointer changes the logical index within that view. Dereferencing resolves the index using the view's mapping and observes the same bounds rule as indexing. A pointer advanced from `b[0]` to `b[1]` in the example reads `25`.

A native interface that requires a contiguous span needs consecutive addresses in logical index order. A read-only call can borrow an existing contiguous span or use a temporary buffer assembled in that order.

For a writable C call, the buffer initially contains the logical values in index order. On return, compare each element's final bit pattern with its entry value and commit only changes, in ascending index order. An ordinary argument applies ordinary indexed writes, preserving sharing for unchanged positions. A shared-write argument or a parameter with a shared grant updates the selected cells. If two changed positions share a cell, the later index supplies its final value. The C function may access the buffer only for the duration of the call. Direct access is permissible when it produces the same observable result as temporary storage and writeback.

## Logical storage for compound values

A compound type defines its logical positions. A record selects a position by field name, while an array or slice selects by index. The compiler resolves each selection to its backing cell. It can use direct addressing or compact mapping rules where sharing changes the layout. Nested paths such as `b.samples[1]` compose field and index selections.

### Nested writes

An ordinary write through a nested path detaches the selected leaf cell when it is shared. The receiving binding then resolves that path to the new cell. The compiler can represent the change with a mapping override. Unchanged fields and elements keep sharing their existing cells.

Suppose `a` and `b` initially share a record whose `samples` array contains `[10, 20, 30]`. The binding `$saved = b.samples;` captures the current array reference. The following operations run in sequence.

| Operation | `a.samples[1]` | `b.samples[1]` | `saved[1]` |
| --- | ---: | ---: | ---: |
| `b.samples[1] += 5;` | 20 | 25 | 20 |
| `&saved[1] += 1;` | 21 | 25 | 21 |

The first write detaches the path through `b`. The second writes the cell that `saved[1]` and `a.samples[1]` still share.

An ordinary nested write captures the selected path before evaluating the right-hand side. A projected method call captures the receiver path before evaluating arguments. If evaluation replaces the contents of an ancestor aggregate through shared assignment, an ordinary write or method writeback rebuilds its destination using the captured path. Other aliases to that aggregate observe the shared replacement.

## Function arguments and returned references

Function and method parameters use bare names. Write `name: T` to declare a type or `name` to infer it from the call. An ordinary argument such as `a` initializes a local parameter binding to the same cell. An ordinary write through that parameter uses the detach-on-write rule. An argument marked `&a` grants the callee shared-write access to that cell, as with shared receiver access.

```text
fn inc(x) {
    x += 1;
    x
}

$a = 5;
$b = inc(a);  // a = 5, b = 6
$c = inc(&a); // a = 6, c = 6
```

The callee can also explicitly write through `&x` when `x` is an ordinary parameter. This writes to the cell that `x` currently refers to. The caller sees the update if its binding still refers to that cell.

```text
fn bump(x) {
    &x += 1;
}

$a = 5;
bump(a);
a; // 6
```

A function result passes the current reference to the caller. A getter that returns a field passes the current reference to that field. The return establishes the caller's access before the callee releases its bindings, so a returned cell stays live through later uses in the caller.

```text
$counter = Counter::init();
$n = counter.get();
&n += 1;
counter.get(); // 11
```

In the same example, an ordinary `n += 1;` would detach `n` on write. If a later ordinary field update instead detaches `counter.value`, `n` still refers to the cell that the first `get()` returned.

## Variadic parameters

A function can declare one variadic parameter. In `fn show(head: str, items: i32..., tail: str)`, the first and last arguments bind to `head` and `tail`. The remaining arguments form the array `items`, which can be empty.

A mapping after `...` converts each argument to the declared element type. For example:

```vita
fn show(items: str... => {
    String(m) => m,
    Integer(m) | Boolean(m) => str::format("{}", m),
}, end: str) {
    * item:items { print(item); }
    print(end);
}

show("answer", 42, true, "done");
```

The compiler selects the first arm matching the argument's static type. Each alternative in an arm binds the same name. Patterns can name a concrete type, an implemented class, or a built-in group. `Number` covers `Integer` (including `SignedInteger` and `UnsignedInteger`) and `Float`. `Literal` covers `Number`, `String`, `Character`, and `Boolean`. Use `String(m) | Character(m) | Boolean(m)` to select just those three groups. An argument with no matching arm is a compile-time error. A final `_(m)` captures any remaining value and `_` discards it.

Arguments are evaluated from left to right. Each variadic argument is mapped before the next argument is evaluated. A `return` inside the mapping exits the called function and skips subsequent arguments. A `return` in an argument expression exits the caller.

A mapping sees the fixed parameters before the pack. An ordinary assignment updates the parameter binding for subsequent elements and for the function body. A shared write such as `&base += n` updates the cell that `base` currently refers to. Fixed parameters after the pack become available in the function body.

```vita
fn total(base: i32, xs: i32... => {
    i32(n) => { base += n; base },
}) -> i32 { base }

$start = 10;
print(total(start, 1, 2)); // 13
print(start);              // 10
```

When an array parameter or return type uses a leading parameter as a dimension, its length is captured before the first mapping. Rebinding that parameter inside the mapping leaves the captured length in effect. A mapper that returns early can use only dimensions already available at that point.

Mapped functions can call each other recursively under the usual return-type inference rules. A named mapped function can also be passed directly to `thread::parallel`. Each job maps its own input, and an early return produces that job's result. The same worker effect restrictions apply to the mapping and the function body.

## Anonymous functions

An anonymous function encloses its parameters in vertical bars and takes the following expression as its body. Each parameter is written as `name: T` or `name`, just as in a named function. Calling the function evaluates that expression with the supplied arguments and returns its value.

```text
$double = |n: i32| n * 2;
$result = double(5); // 10
```

A function automatically captures the outer local bindings its body uses when the anonymous function is created. For example, in `$advance = |n: i32| n + step;`, the captured binding initially shares the current cell of `step`. Rebinding the outer `step` leaves the captured binding on its original cell. A shared write through `&step` reaches the captured binding while both still share that cell.

## Module visibility and imports

A `fn` declaration is accessible within its module. `@fn` makes the function public to other modules. An `@fn` inside an `impl` makes that method public on an accessible type.

```text
#stdlib::io;
#network::{http, https};
```

An import starts with `#` and uses `::` between path segments. `#stdlib::io;` binds the name `io` in the importing module. When the imported name is a module, its public items can be reached through that name, as in `io::print(...)`.

A brace group imports several names from the same path. `#network::{http, https};` has the same effect as `#network::http;` followed by `#network::https;`.

A module can publish the public declarations of a sibling with `@#sibling;`. Importers can use those declarations through the publishing module. Private declarations stay local, and two different definitions exported under the same name in the same namespace produce a diagnostic.


## Automatic free at last use

During normal execution, Vita frees a value once, when the last live reference to its cell ends. A reference remains live while a later operation can use it to read or update the value, pass access to a call, or form another reference. A call keeps the access it receives live through its return. In `b = c;`, the source reference is the current one held by `c`, and subsequent uses of `b` apply to its new cell.

Vita runs `free` as soon as the final use completes. A newly created value with no uses is freed immediately after its initializer completes successfully. If a branch decision rules out all remaining uses, `free` runs on the selected edge after the condition has finished evaluating.

```text
$a = create();
$b = a;
inspect(a);
inspect(b);
next();
```

Here `inspect` uses its argument for the duration of the call. Vita frees the shared value once after `inspect(b)` returns and before `next()` starts. In `$unused = create();`, with no later use of `unused`, Vita frees the value as soon as initialization completes.

When a record's lifetime ends, its references to field storage end with it. Shared field storage follows the last-use rule across all records that still refer to it. A shared element follows the same rule across its arrays and slices. Any backing allocation must stay live while it holds storage for a field or element with a live reference.

## Compiler responsibilities

Logical cells describe which writes each binding sees. The compiler chooses the representation, including registers and stack slots, as long as it preserves those results. A local update can reuse storage when the compiler can establish that only the updated binding can observe the change. The first performance comparison should check the cost of tracking shared cells against ordinary scalar copies.

Code generation preserves reference lifetimes and the ordering of any observable effects of `free`. For a scalar held in a register, `free` can be represented by the end of its live range.

When implemented, the examples should agree in the Checked IR interpreter and in native builds at `-O0` and `-O2`.

## Open decisions

- How module paths map to source files and how imports handle name collisions.
- Call syntax for shared receivers, forwarding shared-write permissions, and the lifetime of those permissions.
- Slice type syntax.
- Logical pointer syntax and lifetime, and native address exposure for shared layouts.
- Custom cleanup on `free`, ordering when several values reach `free` at the same point, and cleanup on recoverable errors or fatal failures.

## Deferred numeric types

Narrow integers, floating formats below 16 bits, `u128`, and the unsigned floating-point family are candidates for later revisions.

The earlier unsigned floating-point design gave finite `uf32`, `uf64`, and `uf128` values a nonnegative domain. Its goal for `uf128` was the exponent range of `uf64` with more precision. For finite `uf64` subtraction, it selected `f64` for the nonnegative `f64` representation and `f128` for the representation with an extra fraction bit. Subtraction would convert both operands to the selected result type first. Concrete formats and their remaining arithmetic rules are deferred with these types.
