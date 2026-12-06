mod redesign_support;

use redesign_support::{Scratch, assert_native_failure, assert_program};
use vita::{compile_redesign_file, diagnostic::FailureKind, llvm};

fn compile(source: &str) -> vita::Program {
    let scratch = Scratch::new();
    let path = scratch.0.join("aggregate.vita");
    std::fs::write(&path, source).unwrap();
    compile_redesign_file(&path).unwrap()
}

#[test]
fn private_records_use_scalar_fields_across_read_only_calls() {
    let program = compile(
        r#"
        struct Sample { count: i32, ready: bool }
        fn read(sample: Sample) { sample.ready ? { sample.count + 0 }! { 0 } }
        fn forward(sample: Sample) { read(sample) }
        $sample: Sample = .{ count = 6, ready = true };
        sample.count += 3;
        print(forward(sample));
        sample.count = 12;
        sample.count
        "#,
    );
    let ir = llvm::emit(&program);
    let entry_symbol = format!("@__vita_function_{}() {{", program.entry);
    let entry = ir
        .split(&entry_symbol)
        .nth(1)
        .unwrap()
        .split("\n}")
        .next()
        .unwrap();
    assert!(
        entry.contains("alloca { i32, i1 }"),
        "{entry} {:#?}",
        program.functions
    );
    assert!(entry.contains("_record({ i32, i1 }"), "{entry}");
    assert!(!entry.contains("@__vita_cell_retain"), "{entry}");
    assert!(!entry.contains("@__vita_array_new"), "{entry}");
    assert_eq!(
        ir.lines()
            .filter(|line| line.starts_with("define internal") && line.contains("_record("))
            .count(),
        2,
        "{:#?}",
        program.functions
    );
    assert_program(&program, "9\n12\n");
}

#[test]
fn aliases_shared_writes_and_escaping_parameters_keep_managed_storage() {
    let program = compile(
        r#"
        struct Sample { count: i32 }
        fn expose(sample: Sample) { sample }
        $sample: Sample = .{ count = 6 };
        $alias = expose(sample);
        &alias.count += 3;
        sample.count
        "#,
    );
    assert!(!llvm::emit(&program).contains("_record("));
    assert_program(&program, "9\n");
}

#[test]
fn compact_aggregate_leaf_outlives_its_original_map() {
    let program = compile(
        r#"
        struct Item { value: i32 }
        enum Link { End, Next(Item) }

        fn replace(link: Link) {
            $item: Item = .{ value = 8 };
            $next = Link::Next(item);
            &link = next;
        }

        $link = Link::End;
        replace(&link);
        $item = link => { Link::Next(value) => value, _ => .{ value = 0 } };
        &item.value += 2;
        $value = item.value;
        &link = Link::End;
        &item = .{ value = 20 };
        print(value);
        item.value
        "#,
    );
    let compact_call = "call ptr @__vita_aggregate_new(";
    assert!(llvm::emit(&program).contains(compact_call));
    let keys: Vec<_> = (0..program.functions.len())
        .map(|index| index.to_string())
        .collect();
    let library_owners = vec!["library".to_string(); program.functions.len()];
    let (_, library) = llvm::emit_library_unit(&program, &library_owners, &keys);
    assert!(library.contains("call ptr @__vita_array_new(i64 2)"));
    assert!(!library.contains(compact_call));

    let mut owners = vec!["helper".to_string(); program.functions.len()];
    owners[program.entry] = "entry".to_string();
    assert!(
        llvm::emit_units(&program, &owners, &keys)
            .values()
            .all(|module| !module.contains(compact_call))
    );
    assert_program(&program, "10\n20\n");
}

#[test]
fn compact_aggregates_keep_shallow_copy_and_deep_clone_semantics() {
    let program = compile(
        r#"
        #stdlib::mem;
        struct Item { value: i32 }
        enum Link { End, Next(Item) }

        $item: Item = .{ value = 8 };
        $head = Link::Next(item);
        $copy = mem::copy(head);
        $cloned = mem::clone(head);
        &head = Link::End;
        &item.value = 10;
        print(copy => { Link::Next(value) => value.value, _ => 0 });
        cloned => { Link::Next(value) => value.value, _ => 0 }
        "#,
    );
    assert!(llvm::emit(&program).contains("call ptr @__vita_aggregate_new("));
    assert_program(&program, "10\n8\n");
}

#[test]
fn scalar_field_updates_keep_checked_arithmetic_diagnostics() {
    let program = compile(
        r#"
        struct Sample { count: i32 }
        $sample: Sample = .{ count = 2147483647 };
        print(sample.count);
        sample.count += 1;
        "#,
    );
    assert!(llvm::emit(&program).contains("alloca { i32 }"));
    assert_native_failure(&program, FailureKind::Overflow);
}

#[test]
fn recursive_read_only_record_arguments_keep_the_scalar_calling_convention() {
    let program = compile(
        r#"
        struct Sample { count: i32 }
        fn even(sample: Sample, depth: i32, label: str) -> i32 {
            (depth == 0) ? { print(label); sample.count + 0 }! { odd(sample, depth - 1, label) }
        }
        fn odd(sample: Sample, depth: i32, label: str) -> i32 {
            (depth == 0) ? { print(label); sample.count + 1 }! { even(sample, depth - 1, label) }
        }
        $sample: Sample = .{ count = 6 };
        even(sample, 3, "tail")
        "#,
    );
    let ir = llvm::emit(&program);
    assert_eq!(
        ir.lines()
            .filter(|line| line.starts_with("define internal") && line.contains("_record("))
            .count(),
        2,
        "{:#?}",
        program.functions
    );
    assert_program(&program, "tail\n7\n");
}

#[test]
fn a_recursive_edge_with_an_escaping_alias_rejects_its_callers() {
    let program = compile(
        r#"
        struct Sample { count: i32 }
        fn even(sample: Sample, depth: i32) -> i32 {
            (depth == 0) ? { sample.count + 0 }! { odd(sample, depth - 1) }
        }
        fn odd(sample: Sample, depth: i32) -> i32 {
            $alias = sample;
            &alias.count += 2;
            (depth == 0) ? { sample.count + 1 }! { even(sample, depth - 1) }
        }
        $sample: Sample = .{ count = 6 };
        even(sample, 3)
        "#,
    );
    assert!(!llvm::emit(&program).contains("_record("));
    assert_program(&program, "11\n");
}

#[test]
fn native_driver_can_emit_and_execute_the_managed_baseline() {
    let scratch = Scratch::new();
    let source = scratch.0.join("aggregate.vita");
    std::fs::write(
        &source,
        r#"
        struct Sample { count: i32 }
        fn read(sample: Sample) { sample.count + 0 }
        $sample: Sample = .{ count = 6 };
        read(sample)
        "#,
    )
    .unwrap();
    let source = source.to_str().unwrap();
    let output = scratch.0.join("aggregate.ll");
    for proofs in [true, false] {
        let mut flags = vec!["emit-llvm", source, "-o", output.to_str().unwrap()];
        if !proofs {
            flags.push("--no-proofs");
        }
        vita::driver::execute_hosted_cli(&flags.into_iter().map(str::to_owned).collect::<Vec<_>>())
            .unwrap();
        let ir = std::fs::read_to_string(&output).unwrap();
        assert_eq!(ir.contains("_record("), proofs);
        for level in ["-O0", "-O2"] {
            let executable = scratch.0.join("aggregate");
            let clang = std::process::Command::new("clang")
                .arg(level)
                .arg(&output)
                .arg("-lm")
                .arg("-o")
                .arg(&executable)
                .output()
                .unwrap();
            assert!(
                clang.status.success(),
                "{}",
                String::from_utf8_lossy(&clang.stderr)
            );
            let result = std::process::Command::new(executable).output().unwrap();
            assert!(result.status.success());
            assert_eq!(result.stdout, b"6\n");
        }
    }
}

#[test]
fn records_passed_to_other_planets_keep_the_published_managed_abi() {
    let program = compile(
        r#"
        struct Sample { count: i32 }
        fn read(sample: Sample) { sample.count + 0 }
        $sample: Sample = .{ count = 6 };
        read(sample)
        "#,
    );
    let names: Vec<_> = program
        .functions
        .iter()
        .map(|function| function.name.clone())
        .collect();
    let mut owners = vec!["library".to_owned(); names.len()];
    owners[program.entry] = "application".to_owned();
    let units = llvm::emit_units(&program, &owners, &names);
    assert!(units["application"].contains("call ptr @__vita_array_new(i64 1)"));
    assert!(units["application"].contains("declare hidden { ptr, i1 } @__vita_planet_"));
    assert!(units.values().all(|unit| !unit.contains("_record(")));
}

#[test]
fn branch_that_exposes_a_record_observes_later_shared_writes() {
    let program = compile(
        r#"
        struct Counter { value: i32 }
        fn change(counter: Counter) { &counter.value += 5; }
        fn check(escape: bool) -> i32 {
            $counter: Counter = .{value = 7};
            print(counter.value);
            counter.value += 2;
            ? escape { change(&counter); }
            counter.value += 1;
            counter.value + 0
        }
        print(check(false));
        check(true)
        "#,
    );
    let ir = llvm::emit(&program);
    assert!(ir.contains("%record.pending."));
    assert!(ir.contains("call i128 @__vita_read_record_scalar"));
    assert_program(&program, "7\n10\n7\n15\n");
}

#[test]
fn mixed_inline_fields_materialize_once_when_a_reference_escapes() {
    let program = compile(
        r#"
        #stdlib::mem;
        struct Child { value: i32 }
        struct Node { value: i32, child: Child }
        fn make() -> Node {
            .{ value = -7, child = Child { value = 18 } }
        }
        $node = make();
        $copy = mem::copy(node);
        print(node.value);
        $saved = node.value;
        &copy.value += 3;
        print(saved);
        node.value = 29;
        print(saved);
        print(copy.value);
        print(node.value);
        node.child.value
        "#,
    );
    let ir = llvm::emit(&program);
    assert!(ir.contains("call void @__vita_mark_inline_fields"));
    assert!(ir.contains("call ptr @__vita_project_owned_field"));
    assert_program(&program, "-7\n-4\n-4\n-4\n29\n18\n");
}

#[test]
fn fresh_record_rebind_can_reuse_dead_compatible_storage() {
    let program = compile(
        r#"
        struct Node { value: i32, child: i32[1] }
        $node: Node = .{ value = 2, child = [13] };
        print(node.value);
        node = .{ value = 5, child = [31] };
        $old = node;
        node = .{ value = 7, child = [44] };
        print(old.value);
        print(node.value);
        print(old.child[0]);
        node.child[0]
        "#,
    );
    let ir = llvm::emit(&program);
    assert!(ir.contains("call ptr @__vita_record_take_storage(ptr %record.reusable."));
    assert!(ir.contains("call void @__vita_record_recycle(ptr %value."));
    assert_program(&program, "2\n5\n7\n31\n44\n");
}

#[test]
fn inline_scalar_cells_can_escape_to_a_baseline_planet() {
    let program = compile(
        r#"
        struct Node { value: i64, items: i32[1] }
        fn bump(value: i64) { &value += 3; }
        $inline: Node = .{ value = 10, items = [20] };
        $wide: Node = .{ value = -10, items = [30] };
        $inline_alias = inline;
        $wide_alias = wide;
        bump(&inline.value);
        bump(&wide.value);
        print(inline_alias.value);
        print(wide_alias.value);
        inline.items[0] + wide.items[0]
        "#,
    );
    const EXPECTED: &str = "13\n-7\n50\n";
    assert_program(&program, EXPECTED);

    let keys: Vec<_> = (0..program.functions.len())
        .map(|index| index.to_string())
        .collect();
    let mut owners = vec!["legacy".to_owned(); keys.len()];
    owners[program.entry] = "entry".to_owned();
    let baseline = llvm::emit_units_with_lowering_options(
        &program,
        &owners,
        &keys,
        llvm::LoweringOptions {
            native_proofs: false,
            ..llvm::LoweringOptions::default()
        },
    );
    let optimized = llvm::emit_units(&program, &owners, &keys);
    assert!(optimized["entry"].contains("call void @__vita_mark_inline_fields"));

    let scratch = Scratch::new();
    let entry = scratch.0.join("entry.ll");
    let legacy = scratch.0.join("legacy.ll");
    let exe = scratch.0.join("program");
    std::fs::write(&entry, &optimized["entry"]).unwrap();
    std::fs::write(&legacy, &baseline["legacy"]).unwrap();
    for level in ["-O0", "-O2"] {
        let build = std::process::Command::new("clang")
            .arg(level)
            .args([&entry, &legacy])
            .args(["-lm", "-o"])
            .arg(&exe)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = std::process::Command::new(&exe).output().unwrap();
        assert!(run.status.success());
        assert_eq!(run.stdout, EXPECTED.as_bytes());
    }
}

#[test]
fn wide_record_scalars_preserve_upper_bits_and_existing_aliases() {
    let program = compile(
        r#"
        #stdlib::mem;
        struct Node { signed: i64, unsigned: u64, index: usize, child: i32[1] }
        fn make(signed: i64, unsigned: u64, index: usize) -> Node {
            .{ signed = signed + 0, unsigned = unsigned + 0, index = index + 0, child = [4] }
        }
        $fit = make(9223372036854775807i64, 9223372036854775807u64, 9usize);
        $wide = make(-9223372036854775808i64, 18446744073709551615u64, 18446744073709551615usize);
        print(fit.signed);
        print(fit.unsigned);
        print(fit.index);
        print(wide.signed);
        print(wide.unsigned);
        print(wide.index);
        $alias = fit.signed;
        $copy = mem::copy(fit);
        &alias -= 1;
        print(copy.signed);
        $shared: Node = .{ signed = alias, unsigned = 0, index = 0, child = [5] };
        &alias -= 1;
        print(shared.signed);
        print(fit.signed);
        wide.child[0]
        "#,
    );
    let ir = llvm::emit(&program);
    assert!(ir.contains("icmp sge i64"));
    assert!(ir.contains("call void @__vita_mark_inline_fields"));
    assert_program(
        &program,
        "9223372036854775807\n9223372036854775807\n9\n-9223372036854775808\n18446744073709551615\n18446744073709551615\n9223372036854775806\n9223372036854775805\n9223372036854775805\n4\n",
    );
}

#[test]
fn abandoned_record_constructor_releases_wide_scalar_fallback() {
    let program = compile(
        r#"
        struct Node { value: i64, items: i32[1] }
        fn early(value: i64, stop: bool) -> i64 {
            $node: Node = .{
                value = value + 0,
                items = stop ? { return 41; }! { [12] },
            };
            node.value + 0
        }
        print(early(-9, true));
        print(early(9, true));
        early(-9, false)
        "#,
    );
    let ir = llvm::emit(&program);
    assert!(ir.contains("phi ptr [ null,"));
    assert_program(&program, "41\n41\n-9\n");
}

#[test]
fn only_emitted_aggregate_representations_enable_runtime_checks() {
    let array_only = compile(
        r#"
        fn pick(items: usize[], index: usize) -> usize { items[index] + 0 }
        $items = [2usize, 9usize];
        pick(items, 1)
        "#,
    );
    let ir = llvm::emit(&array_only);
    for feature in [
        "compact_aggregates",
        "inline_enum_headers",
        "inline_record_fields",
        "coalesced_enum_payloads",
    ] {
        assert!(ir.contains(&format!("@.vita.{feature} = private constant i1 false")));
    }
    assert_program(&array_only, "9\n");

    let mixed = compile(
        r#"
        struct Record { count: i64, items: usize[2] }
        enum Value { Empty, Present(Record) }
        fn pick(items: usize[], index: usize) -> usize { items[index] + 0 }
        $record: Record = .{ count = 7, items = [2usize, 9usize] };
        $wrapped = Value::Present(record);
        $held = wrapped => { Value::Present(value) => value, _ => record };
        $alias = held.count;
        &alias += 3;
        print(held.count);
        pick(held.items, 1)
        "#,
    );
    let ir = llvm::emit(&mixed);
    for feature in [
        "compact_aggregates",
        "inline_enum_headers",
        "inline_record_fields",
    ] {
        assert!(ir.contains(&format!("@.vita.{feature} = private constant i1 true")));
    }
    assert!(ir.contains("@.vita.coalesced_enum_payloads = private constant i1 false"));
    assert!(ir.contains("call ptr @__vita_index_at"));
    assert!(ir.contains("call ptr @__vita_project_owned_field"));
    assert_program(&mixed, "10\n9\n");
}

#[test]
fn coalesced_enum_payload_keeps_its_map_and_leaf_lifetimes() {
    let program = compile(
        r#"
        #stdlib::mem;
        struct Item { value: i64, label: str }
        enum Link { End, Next(Item) }

        $item: Item = .{ value = -9223372036854775808, label = "live" };
        $head = Link::Next(item);
        $copy = mem::copy(head);
        $cloned = mem::clone(head);
        &head = Link::End;
        $kept = copy => { Link::Next(value) => value, _ => .{ value = 0, label = "" } };
        &copy = Link::End;
        &kept.value = 19;
        $record_copy = mem::copy(kept);
        &kept = .{ value = 21, label = "replacement" };
        print(record_copy.label);
        print(record_copy.value);
        print(kept.value);
        $original = cloned => { Link::Next(value) => value, _ => .{ value = 0, label = "" } };
        original.value
        "#,
    );
    let pair_call = "call ptr @__vita_enum_record_new(";
    assert!(llvm::emit(&program).contains(pair_call));
    let keys: Vec<_> = (0..program.functions.len())
        .map(|index| index.to_string())
        .collect();
    let owners = vec!["library".to_string(); program.functions.len()];
    let (_, library) = llvm::emit_library_unit(&program, &owners, &keys);
    assert!(!library.contains(pair_call));
    assert_program(&program, "live\n19\n21\n-9223372036854775808\n");
}

#[test]
fn live_enum_payload_alias_uses_the_existing_record_map() {
    let program = compile(
        r#"
        struct Item { value: i64 }
        enum Link { End, Next(Item) }
        $item: Item = .{ value = 7 };
        $head = Link::Next(item);
        &item.value = 13;
        head => { Link::Next(value) => value.value, _ => 0 }
        "#,
    );
    assert!(!llvm::emit(&program).contains("call ptr @__vita_enum_record_new("));
    assert_program(&program, "13\n");
}

#[test]
fn fresh_enum_record_field_failure_keeps_its_diagnostic() {
    let program = compile(
        r#"
        struct Item { label: str, value: i64 }
        enum Link { End, Next(Item) }
        fn label() -> str { print(1); "partly initialized" }
        fn count(value: i64) -> i64 { value + 1 }
        $head = Link::Next(.{ label = label(), value = count(9223372036854775807) });
        head => { Link::Next(value) => value.value, _ => 0 }
        "#,
    );
    assert!(llvm::emit(&program).contains("call ptr @__vita_enum_record_new("));
    assert_native_failure(&program, FailureKind::Overflow);
}

#[test]
fn scoped_workers_can_destroy_coalesced_enum_payloads() {
    let program = compile(
        r#"
        #stdlib::thread;
        struct Item { value: i64 }
        enum Link { End, Next(Item) }

        fn worker(input: i64) -> i64 {
            $head = Link::Next(.{ value = input + 1 });
            head => { Link::Next(value) => value.value, _ => 0 }
        }
        $results = thread::parallel(worker, 3, 9);
        print(results[0]);
        results[1]
        "#,
    );
    let ir = llvm::emit(&program);
    assert!(ir.contains("@.vita.coalesced_enum_workers = private constant i1 true"));
    assert!(ir.contains("call ptr @__vita_enum_record_new("));
    assert_program(&program, "4\n10\n");
}

#[test]
fn record_capture_before_ordinary_update_preserves_field_identity() {
    let program = compile(
        r#"
        #stdlib::mem;
        struct Sample { first: i64, second: i64 }
        enum Wrapped { Value(Sample), Empty }
        fn capture(x: i64) -> Sample {
            $record: Sample = .{ first = x, second = 0i64 };
            x += 1i64;
            print(x);
            record
        }
        fn main() {
            $x = 40i64;
            $record: Sample = .{ first = x, second = 0i64 };
            x += 1i64;
            print(record.first);
            print(mem::same(record.first, x));
            $saved = record.first;
            &record.first += 2i64;
            print(saved);
            print(x);
            $double: Sample = .{ first = x, second = x };
            x -= 1i64;
            print(mem::same(double.first, double.second));
            print(mem::same(double.first, x));
            $other = x;
            $wrap = Wrapped::Value(.{ first = x, second = 2i64 });
            x += 1i64;
            $v = wrap => { Wrapped::Value(v) => v, _ => .{ first = 0i64, second = 0i64 } };
            print(mem::same(v.first, other));
            &other = -2i64;
            print(v.first);
            $via_grant = capture(&x);
            print(x);
            print(mem::same(x, via_grant.first));
            $z = -9223372036854775807i64;
            $wide: Sample = .{ first = z, second = 8i64 };
            z += 1i64;
            print(wide.first);
        }
    "#,
    );
    assert!(llvm::emit(&program).contains("call void @__vita_detach_record_scalar("));
    let expected = "40\nfalse\n42\n41\ntrue\nfalse\ntrue\n-2\n42\n42\ntrue\n-9223372036854775807\n";
    assert_program(&program, expected);
    let ir = llvm::emit_with_lowering_options(
        &program,
        llvm::LoweringOptions {
            native_proofs: false,
            ..Default::default()
        },
    );
    assert!(!ir.contains("call void @__vita_detach_record_scalar("));
    redesign_support::assert_program_with_ir(&program, expected, 1_000_000, ir);
}

#[test]
fn capture_requires_an_ordinary_update_and_a_stable_rhs() {
    let program = compile(
        r#"
        struct Sample { x: i32 }
        fn bump(r: Sample) -> i32 { &r.x += 3; print(r.x); 1 }
        $x = 5;
        $first: Sample = .{ x = x };
        &x += 1;
        print(first.x);
        $second: Sample = .{ x = x };
        x += bump(second);
        print(x); print(second.x);
    "#,
    );
    assert!(!llvm::emit(&program).contains("call void @__vita_detach_record_scalar("));
    assert_program(&program, "6\n9\n7\n9\n");

    let overflow = compile(
        r#"
        struct Sample { x: i32 }
        $x = 2147483647;
        print(x);
        $record: Sample = .{ x = x };
        x += 1;
        print(record.x);
    "#,
    );
    assert_native_failure(&overflow, FailureKind::Overflow);
}

#[test]
fn enum_payload_in_block_tail_and_return_shares_fields_with_the_caller() {
    let program = compile(
        r#"
        #stdlib::mem;
        struct Ticket { id: i64, label: str }
        enum Reply { Quiet, Sent(Ticket) }
        fn make(id: i64, explicit: bool) -> Reply {
            ? explicit {
                $ticket: Ticket = .{ id = id, label = "return" };
                return Reply::Sent(ticket);
            }
            id > 0 ? {
                $ticket: Ticket = .{ id = id, label = "tail" };
                Reply::Sent(ticket)
            }! { Reply::Quiet }
        }
        fn observe(reply: Reply, source: i64) {
            reply => {
                Reply::Sent(ticket) => {
                    print(ticket.label);
                    print(mem::same(ticket.id, source));
                    &ticket.id += 1i64;
                },
                _ => {},
            };
        }
        $id = 2i64;
        observe(make(id, true), id);
        observe(make(id, false), id);
        print(id);
    "#,
    );
    let call = "call ptr @__vita_enum_record_new(";
    assert_eq!(llvm::emit(&program).matches(call).count(), 2);
    let expected = "return\ntrue\ntail\ntrue\n4\n";
    assert_program(&program, expected);
    let ordinary = llvm::emit_with_lowering_options(
        &program,
        llvm::LoweringOptions {
            native_proofs: false,
            ..Default::default()
        },
    );
    assert!(!ordinary.contains(call));
    redesign_support::assert_program_with_ir(&program, expected, 1_000_000, ordinary);
}

#[test]
fn early_return_in_record_field_discards_only_the_evaluated_fields() {
    let program = compile(
        r#"
        struct Message { label: str, code: i32 }
        enum Reply { Quiet, Sent(Message) }
        fn label() -> str { print(1); str::format("value {}", 2) }
        fn make(stop: bool) -> Reply {
            $m: Message = .{ label = label(), code = {
                ? stop { return Reply::Quiet; }
                print(2);
                3
            } };
            return Reply::Sent(m);
        }
        fn show(r: Reply) {
            r => { Reply::Sent(m) => m.code, _ => 0 }
        }
        print(show(make(true))); print(show(make(false)));
    "#,
    );
    assert!(llvm::emit(&program).contains("call ptr @__vita_enum_record_new("));
    assert_program(&program, "1\n0\n1\n2\n3\n");
}

#[test]
fn returning_an_enum_whose_record_already_escaped_preserves_the_record_identity() {
    let program = compile(
        r#"
        #stdlib::mem;
        struct Ticket { id: i32 }
        enum Reply { Quiet, Sent(Ticket) }
        fn send(ticket: Ticket) -> Reply { return Reply::Sent(ticket); }
        $ticket: Ticket = .{ id = 3 };
        $reply = send(ticket);
        reply => {
            Reply::Sent(received) => {
                print(mem::same(received, ticket));
                &received.id = 8;
            },
            _ => {},
        };
        print(ticket.id);
    "#,
    );
    assert!(!llvm::emit(&program).contains("call ptr @__vita_enum_record_new("));
    assert_program(&program, "true\n8\n");
}

#[test]
fn return_plan_rejects_a_constructor_without_its_last_use_proof() {
    use vita::ir::{ExpressionKind as Expr, Statement};
    let mut program = compile(
        r#"
        struct Packet { address: str }
        enum Delivery { Empty, Out(Packet) }
        fn send(address: str) -> Delivery {
            $p: Packet = .{ address = address };
            return Delivery::Out(p);
        }
        $sent = send("local");
    "#,
    );
    let call = "call ptr @__vita_enum_record_new(";
    assert!(llvm::emit(&program).contains(call));
    let send = program
        .functions
        .iter_mut()
        .find(|f| f.name == "send")
        .unwrap();
    let Some(Statement::Return(result)) = send.body.statements.last_mut() else {
        panic!("expected explicit return")
    };
    let Expr::CellAccess { cell, .. } = &mut result.kind else {
        panic!("expected enum access")
    };
    let Expr::CellRecordNew(fields) = &mut cell.kind else {
        panic!("expected enum constructor")
    };
    let Expr::CellAccess { cell, .. } = &mut fields[1].kind else {
        panic!("expected payload access")
    };
    let Expr::ReleaseCells { locals, .. } = &mut cell.kind else {
        panic!("expected last use")
    };
    locals.clear();
    assert!(!llvm::emit(&program).contains(call));
}
