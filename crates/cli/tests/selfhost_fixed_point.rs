use std::{fs, path::Path, process::Command};

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;
use redesign_support::Scratch;

fn success(command: &mut Command) -> Vec<u8> {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{command:?}\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[test]
fn native_vita_core_reproduces_its_source_without_the_bootstrap_compiler() {
    let scratch = Scratch::new();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let compiler = env!("CARGO_BIN_EXE_vitac");
    let output = scratch.0.join("bootstrap");
    success(
        Command::new("sh")
            .arg(workspace.join("selfhost/bootstrap.sh"))
            .arg(&output)
            .env("VITAC", compiler)
            .env_remove("VITA_BOOTSTRAP_CORE"),
    );
    let stage2 = output.join("vitac-stage2");
    let stage3 = output.join("vitac-stage3");
    let stage4 = output.join("vitac-stage4");
    let core = output.join("core.vita");
    let ir = fs::read(output.join("stage2.ll")).unwrap();
    assert_eq!(ir, fs::read(output.join("stage3.ll")).unwrap());
    assert_eq!(fs::read(&stage3).unwrap(), fs::read(&stage4).unwrap());
    assert_eq!(
        success(
            Command::new(&stage4)
                .env("PATH", "")
                .arg("emit-llvm")
                .arg(&core)
        ),
        ir,
    );
    assert!(
        success(
            Command::new(&stage3)
                .env("PATH", "")
                .arg("check")
                .arg(&core)
        )
        .is_empty()
    );

    let rebuilt = scratch.0.join("native-bootstrap");
    success(
        Command::new("sh")
            .arg(workspace.join("selfhost/bootstrap.sh"))
            .arg(&rebuilt)
            .env("VITA_BOOTSTRAP_CORE", &stage4)
            .env("VITAC", scratch.0.join("missing-production-compiler")),
    );
    assert!(!rebuilt.join("vitac-stage1").exists());
    for stage in ["vitac-stage2", "vitac-stage3", "vitac-stage4"] {
        assert_eq!(
            fs::read(rebuilt.join(stage)).unwrap(),
            fs::read(&stage4).unwrap()
        );
    }

    let input = scratch.0.join("data.txt");
    fs::write(&input, "hello ก").unwrap();
    let sample = scratch.0.join("sample.vita");
    fs::write(
        &sample,
        r#"
#stdlib::{io, file, process};
fn fib(n: i32) -> i32 {
    ? n <= 1 { return n; }
    return fib(n - 1) + fib(n - 2);
}
fn identity(value: str) -> str { return value; }
fn main() {
    $sum: i32 = 0;
    * i: -2..=3 { ? i == 0 { continue; } sum += i; }
    print(sum);
    * n: 2147483647..=2147483647 { print(n); }
    print(fib(10));
    print(7u64 << 3);
    print(-8i64 >> 2);
    print(7 ^ 3);
    $data = identity(file::read(process::arg(1)));
    $alias = data;
    $i: i32 = 0;
    * i < 1000 {
        data = str::format("{{}} {} {}", alias, i);
        ? data.slice(3, 8) != "hello" { process::exit(5); }
        i += 1;
    }
    print(alias);
    print(data);
    print(alias.byte_len());
    print(alias.byte_at(0));
    print(true ? { 42 }! { 1 / 0 });
    ? false && (1 / 0 == 0) { print(0); }! { io::writeln(); }
}
"#,
    )
    .unwrap();
    let expected = success(
        Command::new(compiler)
            .arg("run")
            .arg(&sample)
            .arg("--")
            .arg(&input),
    );
    let sample_ir = success(
        Command::new(&stage2)
            .env("PATH", "")
            .arg("emit-llvm")
            .arg(&sample),
    );
    assert_eq!(
        sample_ir,
        success(
            Command::new(&stage4)
                .env("PATH", "")
                .arg("emit-llvm")
                .arg(&sample)
        )
    );
    let ll = scratch.0.join("sample.ll");
    fs::write(&ll, sample_ir).unwrap();
    success(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output"])
            .arg(&ll),
    );
    for level in ["-O0", "-O2"] {
        let binary = scratch.0.join(format!("sample-{level}"));
        success(
            Command::new("clang")
                .arg(level)
                .arg("-pthread")
                .arg(&ll)
                .arg("-o")
                .arg(&binary),
        );
        assert_eq!(success(Command::new(&binary).arg(&input)), expected);
        fs::write(&input, [0xed, 0xa0, 0x80]).unwrap();
        assert_eq!(
            Command::new(&binary)
                .arg(&input)
                .output()
                .unwrap()
                .status
                .code(),
            Some(70)
        );
        fs::write(&input, "hello ก").unwrap();
    }

    for bad in [
        "fn main() { $x = 1; $y = &x; }",
        "fn main() { $x = 1; print(&x); }",
        "fn f(x: i32) {} fn main() { * x: 0..2 { f(&x); } }",
        "fn main() { $x: i32 = true; }",
        "fn main() { $x = 1; $x = 2; }",
        "fn f(x: i32) -> i32 { x } fn main() { print(f()); }",
        "fn f() -> i32 { print(1); } fn main() {}",
        "fn main() { * x: 0..2 { x += 1; } }",
        "fn main() { $x = []; }",
        "fn main() { print(2147483648); }",
    ] {
        fs::write(&sample, bad).unwrap();
        let run = Command::new(&stage3)
            .arg("emit-llvm")
            .arg(&sample)
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(2), "{bad}: {run:?}");
        assert!(run.stdout.is_empty());
    }
    // Exercise the real cross-function cell ABI and shared mutation in
    // separate modules. Compare against both production lowering paths.
    let modules = scratch.0.join("modules");
    fs::create_dir_all(modules.join("nested")).unwrap();
    fs::write(
        modules.join("shared.vita"),
        "@fn double(x: i32) -> i32 { x * 2 }",
    )
    .unwrap();
    fs::write(modules.join("left.vita"), "#shared; fn helper(x: i32) -> i32 { x + 1 } @fn run(x: i32) -> i32 { shared::double(helper(x)) }").unwrap();
    fs::write(modules.join("right.vita"), "#shared; fn helper(x: i32) -> i32 { x + 2 } @fn run(x: i32) -> i32 { shared::double(helper(x)) }").unwrap();
    fs::write(
        modules.join("nested/leaf.vita"),
        "@fn double(x: i32) -> i32 { x * 2 }",
    )
    .unwrap();
    fs::write(
        modules.join("sharing.vita"),
        r#"#stdlib::io;
fn inc(x: i32) -> i32 { x += 1; x }
fn bump(x: i32) { &x += 1; }
fn reset(x: i32) -> i32 { x = 20; x += 1; x }
fn identity(x: i32) -> i32 { x }
fn change(x: i32) -> i32 { &x += 10; return 3; }
fn observe(x: i32, y: i32) -> i32 { x + y }
fn text_change(x: str) -> str { &x = str::format("{}!", x); "done" }
fn text_observe(x: str, y: str) -> str { str::format("{} {}", x, y) }
fn ping(x: i32, n: i32) -> i32 {
    ? n == 0 { return x; }
    x += 1;
    return pong(&x, n - 1);
}
fn pong(x: i32, n: i32) -> i32 {
    ? n == 0 { return x; }
    &x += 2;
    return ping(&x, n - 1);
}
@fn exercise() {
    $a = 5; $b = a; &b += 1; print(a);
    $detached = inc(a); print(a); print(detached);
    $linked = inc(&a); print(a); bump(linked); print(a);
    $result = reset(&a); print(a); print(result);
    $returned = identity(a); &returned += 1; print(a);
    b = 20; &b += 1; print(a); print(b);
    $chosen = true ? { a }! { b }; &chosen += 1; print(a);
    $value = a + change(a); print(value); print(a);
    print(observe(a, change(a))); print(a);
    &a += change(a); print(a);
    $text = str::format("{}", "hello"); $other = text;
    print(str::format("{} {}", text, text_change(text))); print(other);
    print(text_observe(text, text_change(text))); print(other);
    &other = other; print(text);
    $saved = 0;
    * i: 1..=3 { saved = i; &saved += 10; print(i); }
    print(saved);
    $recursive = 0;
    $linked_result = ping(&recursive, 5);
    print(recursive); print(linked_result); &linked_result += 1; print(recursive);
    $independent = ping(recursive, 3); print(recursive); print(independent);
}
"#,
    )
    .unwrap();
    let entry = modules.join("main.vita");
    fs::write(
        &entry,
        r#"
#left;
#right;
#nested::leaf;
#sharing;
fn helper(x: i32) -> i32 { x + 100 }
fn main() {
    print(left::run(1)); print(right::run(2)); print(leaf::double(3)); print(helper(4));
    sharing::exercise();
}
"#,
    )
    .unwrap();
    let expected = success(Command::new(compiler).arg("run").arg(&entry));
    assert_eq!(expected, b"4\n8\n6\n104\n6\n6\n7\n7\n8\n8\n21\n9\n9\n21\n10\n13\n20\n33\n30\n33\nhello done\nhello!\nhello!! done\nhello!!\nhello!!\n11\n12\n13\n13\n7\n7\n8\n8\n12\n");
    fs::write(
        &ll,
        success(
            Command::new(&stage4)
                .env("PATH", "")
                .arg("emit-llvm")
                .arg(&entry),
        ),
    )
    .unwrap();
    success(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output"])
            .arg(&ll),
    );
    for level in ["-O0", "-O2"] {
        let native = scratch.0.join(format!("module-{level}"));
        success(
            Command::new("clang")
                .args([level, "-pthread"])
                .arg(&ll)
                .arg("-o")
                .arg(&native),
        );
        assert_eq!(success(&mut Command::new(&native)), expected);
        let production = scratch.0.join(format!("production-module-{level}"));
        success(
            Command::new(compiler)
                .arg(level)
                .arg(&entry)
                .arg("-o")
                .arg(&production),
        );
        assert_eq!(success(&mut Command::new(&production)), expected);
    }
    fs::write(modules.join("cycle.vita"), "#main; @fn run() {} ").unwrap();
    for bad in [
        "#left; fn main() { print(left::helper(1)); }",
        "#left; #left; fn main() {}",
        "#cycle; fn main() {}",
        "#missing; fn main() {}",
    ] {
        fs::write(&entry, bad).unwrap();
        let result = Command::new(&stage4)
            .arg("emit-llvm")
            .arg(&entry)
            .output()
            .unwrap();
        assert!(!result.status.success(), "accepted {bad}");
        assert!(result.stdout.is_empty());
    }

    // Exercise rectangular arrays and nested records with the same native
    // runtime, including a shared row replacement during a projected update.
    fs::write(
        modules.join("model.vita"),
        r#"@struct Point { x: i32, y: i32 }
@struct Window { points: Point[], label: str }
@fn point(x: i32, y: i32) -> Point { Point { x = x, y = y } }
@fn shift(p: Point) { p.x += 10; p.y = 99; }
@fn label(window: Window) -> str { window.label }
"#,
    )
    .unwrap();
    fs::write(&entry, r#"#model;
fn prefix(xs: i32[], n: usize) -> i32[] { xs[0..n] }
fn next(x: i32) -> i32 { &x += 1; x + 0 }
fn replace_row(row: i32[]) -> i32 { &row = [9, 10]; 5 }
fn index(x: i32) -> usize { &x += 1; 1usize }
fn redirect(xs: i32[]) -> usize { &xs = [9, 8]; 0usize }
struct Tree { value: i32, children: Tree[] }
fn main() {
    $a = [1, 2, 3]; $b = a;
    b[1] += 5; &b[0] += 1;
    print(a[0]); print(a[1]); print(b[1]);
    $slice = b[0..=1]; &slice[0] += 3; slice[1] = 20;
    print(a[0]); print(b[1]); print(slice[1]);
    $before = a[0]; $replacement = [10, 20, 30]; &a = replacement;
    print(a[0]); print(before); &replacement[2] += 1; print(a[2]);
    $dynamic: i32[] = prefix(a, 2); dynamic = prefix(a, 1); print(dynamic.len());
    $count = 0; $repeat = [next(count); 3]; $empty: i32[] = [next(count); 0];
    print(repeat[0]); print(repeat[2]); print(empty.len()); print(count);
    $one = 6; $aliases = [one; 2]; &aliases[0] += 1; print(aliases[1]); print(one);
    $zeros: [i32; 2] = [0; 2]; &zeros[0] += 1; print(zeros[1]);
    $matrix: i32[2][2] = [[1, 2], [3, 4]]; $old_matrix = matrix;
    $calls = 0; matrix[0][index(calls)] += replace_row(matrix[0]);
    print(calls); print(matrix[0][0]); print(matrix[0][1]); print(old_matrix[0][0]); print(old_matrix[0][1]);
    $grid: i32[][] = [prefix(a, 2), prefix(b, 2)]; print(grid.len()); print(grid[1].len());
    $empty_grid: i32[0][3] = []; print(empty_grid.len());
    $zero_rows: i32[2][0] = [[], []]; print(zero_rows[1].len());
    * n: repeat { n += 100; print(n); }
    * n: repeat { &n += 10; }
    print(repeat[0]); print(repeat[2]);
    $p = model::point(1, 2); $q = p; q.x += 3; &q.y += 5;
    print(p.x); print(p.y); print(q.x); print(q.y);
    $shared = q.y; model::shift(&q); print(q.x); print(p.y); print(shared);
    $prior = p.x; &p = model::Point { x = 8, y = 9 }; print(p.x); print(prior);
    $order = 0; $ordered: model::Point = .{ y = next(order), x = next(order) };
    print(ordered.x); print(ordered.y);
    $window: model::Window = .{ points = [p, q], label = str::format("{}", "hello") };
    $copy = window; copy.points[0].x += 10; &copy.points[1].y += 2;
    print(window.points[0].x); print(copy.points[0].x); print(window.points[1].y);
    $label = model::label(window); &label = "changed"; print(copy.label);
    $leaf: Tree = .{ value = 5, children = [] };
    $branch = Tree { value = 7, children = [leaf, leaf] };
    &branch.children[0].value += 1; print(branch.children[1].value);
    $empty_a: i32[][] = []; $empty_b: i32[][] = []; &empty_a = empty_b;
    $empty_cube: i32[][][] = [empty_a, empty_b]; empty_cube[0] = empty_b;
    print(empty_cube.len()); print(empty_cube[0].len());
    $live = [1, 2, 3]; $iteration = 0;
    * member: live { ? iteration == 0 { &live = [9, 8, 7]; } print(member); iteration += 1; }
    $wide = [1, 2i64]; print(wide[0]);
    $conditional: i32[] = true ? { [1, 2] }! { [3] }; print(conditional.len());
    $selected = false ? { p }! { q }; &selected.x += 1; print(q.x);
    $read_index = [1, 2]; print(read_index[redirect(read_index)]);
    $write_index = [1, 2]; write_index[redirect(write_index)] += 1;
    print(write_index[0]); print(write_index[1]);
    $slice_index = [1, 2]; $redirected = slice_index[redirect(slice_index)..2];
    print(redirected[0]); print(redirected[1]);
}
"#).unwrap();
    let expected = success(Command::new(compiler).arg("run").arg(&entry));
    assert_eq!(expected, b"2\n2\n7\n5\n7\n20\n10\n5\n31\n1\n1\n3\n0\n3\n7\n7\n0\n1\n1\n7\n9\n10\n2\n2\n0\n0\n101\n102\n103\n11\n13\n1\n7\n4\n7\n14\n99\n99\n8\n1\n2\n1\n8\n18\n101\nchanged\n6\n2\n0\n1\n8\n7\n1\n2\n15\n9\n10\n8\n9\n8\n");
    fs::write(
        &ll,
        success(
            Command::new(&stage4)
                .env("PATH", "")
                .arg("emit-llvm")
                .arg(&entry),
        ),
    )
    .unwrap();
    success(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output"])
            .arg(&ll),
    );
    for level in ["-O0", "-O2"] {
        let native = scratch.0.join(format!("aggregate-{level}"));
        success(
            Command::new("clang")
                .args([level, "-pthread"])
                .arg(&ll)
                .arg("-o")
                .arg(&native),
        );
        assert_eq!(success(&mut Command::new(&native)), expected);
        let production = scratch.0.join(format!("production-aggregate-{level}"));
        success(
            Command::new(compiler)
                .arg(level)
                .arg(&entry)
                .arg("-o")
                .arg(&production),
        );
        assert_eq!(success(&mut Command::new(&production)), expected);
    }
    for bad in [
        "fn main() { $x = [[1, 2], [3]]; }",
        "fn main() { $x = [1, true]; }",
        "fn main() { $x = [1; 1 + 2]; x = [1]; }",
        "fn main() { print([1, 2]); }",
        "fn main() { $x: i32[3] = [1, 2]; }",
        "struct S { value: i32 } fn main() { $x = S {}; }",
        "struct S { value: i32 } fn main() { $x = S { value = 1, value = 2 }; }",
        "struct S { inner: S } fn main() {}",
        "struct i32 { value: i32 } fn main() {}",
        "struct unit { value: i32 } fn main() {}",
        "#model; fn main() { $x = model::Private { value = 1 }; }",
    ] {
        fs::write(&entry, bad).unwrap();
        let result = Command::new(&stage4)
            .arg("emit-llvm")
            .arg(&entry)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2), "{bad}: {result:?}");
        assert!(result.stdout.is_empty());
    }
    for bad in [
        "fn main() { $a = [1, 2]; print(42); print(a[2]); }",
        "fn main() { $a = [1, 2]; print(42); print(a[0..=2].len()); }",
        "fn prefix(a: i32[], n: usize) -> i32[] { a[0..n] } fn main() { $a = [1, 2]; print(42); $b: i32[2] = prefix(a, 1); print(b.len()); }",
        "fn prefix(a: i32[], n: usize) -> i32[] { a[0..n] } fn main() { $a = [1, 2]; print(42); $b: i32[][] = [prefix(a, 2), prefix(a, 1)]; print(b.len()); }",
        "fn main() { $a: i32[] = [1, 2]; print(42); &a = [3]; }",
        "struct Tree { children: Tree[] } fn main() { $leaf: Tree = .{children = []}; $branch = Tree {children = [leaf]}; print(42); &leaf = branch; }",
    ] {
        fs::write(&entry, bad).unwrap();
        fs::write(
            &ll,
            success(Command::new(&stage4).arg("emit-llvm").arg(&entry)),
        )
        .unwrap();
        for level in ["-O0", "-O2"] {
            let native = scratch.0.join(format!("aggregate-error-{level}"));
            success(
                Command::new("clang")
                    .args([level, "-pthread"])
                    .arg(&ll)
                    .arg("-o")
                    .arg(&native),
            );
            let run = Command::new(&native).output().unwrap();
            assert_eq!(run.status.code(), Some(70), "{bad}: {run:?}");
            assert_eq!(run.stdout, b"42\n");
        }
    }

    let methods = scratch.0.join("methods");
    fs::create_dir_all(&methods).unwrap();
    fs::write(
        methods.join("contracts.vita"),
        r#"@class Reset { fn run(); fn twice() { .run(); .run(); } }
@class Restore { fn run(); }
@class Summary { fn title() -> str { "ready" } }
"#,
    )
    .unwrap();
    fs::write(
        methods.join("model.vita"),
        r#"#contracts;
@struct Counter { value: i32, limit: i32 }
impl Counter {
    @fn new(n: i32) { .{ value = n, limit = 50 } }
    @fn get() { .value }
    @fn add(n: i32) { .value += n; .value }
    @fn raise(n: i32) { .limit += n; }
    @fn run() { .value = 42; }
    @fn greeting() { "hello" }
}
impl Counter: contracts::Reset { fn run() { .value = 0; } }
impl Counter: contracts::Restore { fn run() { .value = 10; } }
@struct Outer { counters: Counter[] }
@enum Reading { Value(i32), Pair(i32, str), Empty }
@enum Tree { Leaf(i32), Branch(Tree[]) }
@fn reading(n: i32) -> Reading { Reading::Value(n) }
@struct Spare { n: i32 }
impl Spare: contracts::Summary {}
impl Counter: contracts::Summary {}
@enum List { End, Next(List) }
"#,
    )
    .unwrap();
    fs::write(
        methods.join("generic.vita"),
        r#"@fn identity<T>(x: T) -> T { x }
@fn head<T>(xs: T[]) -> T { xs[0] }
@fn first<T, U>(x: T, y: U) -> T { x }
@fn render<T>(x: T) -> str { str::format("value {}", x) }
@fn descend<T>(x: T, n: i32) -> T { ? n <= 0 { return x; } return ascend(x, n - 1); }
fn ascend<T>(x: T, n: i32) -> T { ? n <= 0 { return x; } return descend(x, n - 1); }
@fn Inc<T>(x: T) { x += 1; x }
"#,
    )
    .unwrap();
    fs::write(methods.join("main.vita"), r#"#model;
#contracts;
fn bump_param(x: model::Counter) { x.add(2); }
fn select(r: model::Reading) -> i32 {
    r => {
        model::Reading::Value(n) => n,
        model::Reading::Pair(n, _) => n,
        model::Reading::Empty => 0,
    }
}
fn get_or_return(r: model::Reading) -> i32 {
    r => {
        model::Reading::Value(n) => { return n; },
        model::Reading::Pair(n, _) => { return n; },
        model::Reading::Empty => { return 0; },
    }
}
fn tree_value(tree: model::Tree) -> i32 {
    tree => {
        model::Tree::Leaf(n) => n,
        model::Tree::Branch(children) => tree_value(children[0]),
    }
}
fn length(list: model::List) -> i32 {
    list => { model::List::End => 0, model::List::Next(tail) => 1 + length(tail) }
}
fn make_list(n: i32) -> model::List {
    $list = model::List::End; $remaining = n;
    * remaining > 0 { list = model::List::Next(list); remaining -= 1; }
    list
}
fn redirect(row: model::Counter[]) -> i32 { &row = [model::Counter::new(80), model::Counter::new(90)]; 2 }
fn main() {
    $counter = model::Counter::new(5); $alias = counter;
    print(counter.add(3)); print(alias.get());
    (&counter).raise(2); print(alias.limit);
    $saved = counter.get(); &saved += 1; print(counter.value);
    counter.run(); print(counter.value); print(alias.value);
    contracts::Reset::counter.run(); print(counter.value);
    contracts::Restore::counter.run(); print(counter.value);
    contracts::Reset::counter.twice(); print(counter.value);
    print(model::Counter::greeting()); print(counter.greeting());
    bump_param(&counter); print(counter.value);
    $outer: model::Outer = .{ counters = [counter, alias] };
    $other = outer;
    print(outer.counters[0].add(10)); print(other.counters[0].value);
    (&outer.counters[1]).raise(3); print(other.counters[1].limit);
    print(model::Counter::new(100).add(5));
    $answer = 7; $reading = model::Reading::Pair(answer, "yes"); $another = reading;
    $payload = select(reading); &payload += 1; print(answer);
    reading => {
        model::Reading::Value(n) => print(n),
        model::Reading::Pair(n, s) => { print(n); print(s); },
        model::Reading::Empty => print(0),
    };
    &reading = model::Reading::Empty;
    print(select(another)); print(answer);
    $shorthand: model::Reading = model::Reading::Value(3); print(get_or_return(shorthand));
    $tree = model::Tree::Branch([model::Tree::Leaf(44)]); print(tree_value(tree));
    $grade = 2 => { 1 => "one", 2 => "two", _ => "other" }; print(grade);
    print(true => { true => 1, false => 0 });
    print(counter.title()); $spare = model::Spare { n = 1 }; print(spare.title());
    $row = [model::Counter::new(1), model::Counter::new(2)]; $outer2: model::Outer = .{ counters = row }; $prior = outer2;
    print(outer2.counters[0].add(redirect(outer2.counters))); print(outer2.counters[0].value); print(prior.counters[0].value);
    print(length(model::List::Next(model::List::Next(model::List::End))));
    make_list(30000) => { model::List::Next(_) => print(30) };
    2 => { 1 => print(99) };
    2 => { _ => print(8), 2 => print(99) };
    print(true => { true => 7, true => 1 / 0, false => 1 / 0 });
}
"#).unwrap();
    fs::write(
        methods.join("generic-main.vita"),
        r#"#generic;
#model;
fn main() {
    $i = 5; $a = generic::identity(i); &a += 1; print(i);
    print(generic::identity(123i64));
    print(generic::identity("text"));
    $array = [1, 2, 3]; $head = generic::head(array); &head += 10; print(array[0]);
    $matrix = [[4,5],[6,7]]; $row = generic::head(matrix); &row[1] += 1; print(matrix[0][1]);
    print(generic::first(4, true)); print(generic::first("yes", 5));
    print(generic::render(42)); print(generic::render("word")); print(generic::render(false));
    $c = model::Counter::new(7); $d = generic::descend(c, 4); &d.value += 2; print(c.value);
    print(generic::descend("recursive", 4));
    $v = 10; print(generic::Inc(&v)); print(v); print(generic::Inc(20i64));
}
"#,
    )
    .unwrap();
    for (source, expected) in [
        ("main.vita", &b"8\n5\n52\n9\n42\n5\n0\n10\n0\nhello\nhello\n2\n12\n2\n55\n105\n8\n8\nyes\n0\n8\n3\n44\ntwo\n1\nready\nready\n3\n3\n80\n2\n30\n8\n7\n"[..]),
        ("generic-main.vita", &b"6\n123\ntext\n11\n6\n4\nyes\nvalue 42\nvalue word\nvalue false\n9\nrecursive\n11\n11\n21\n"[..]),
    ] {
        let entry = methods.join(source);
        assert_eq!(success(Command::new(compiler).arg("run").arg(&entry)), expected);
        fs::write(&ll, success(Command::new(&stage4).env("PATH", "").arg("emit-llvm").arg(&entry))).unwrap();
        success(Command::new("opt").args(["-passes=verify", "-disable-output"]).arg(&ll));
        for level in ["-O0", "-O2"] {
            let native = scratch.0.join(format!("method-{level}"));
            success(Command::new("clang").args([level, "-pthread"]).arg(&ll).arg("-o").arg(&native));
            assert_eq!(success(&mut Command::new(&native)), expected);
            let production = scratch.0.join(format!("production-method-{level}"));
            success(Command::new(compiler).arg(level).arg(&entry).arg("-o").arg(&production));
            assert_eq!(success(&mut Command::new(&production)), expected);
        }
    }
    let entry = methods.join("bad.vita");
    for bad in [
        "class Reset { fn reset(); } struct S { n: i32 } impl S: Reset {} fn main() {}",
        "class Reset { fn reset(); } struct S { n: i32 } impl S: Reset { fn reset(n: i32) {} } fn main() {}",
        "class A { fn run(); } class B { fn run(); } struct S { n:i32 } impl S:A { fn run(){} } impl S:B { fn run(){} } fn main() { $s = S { n=1 }; s.run(); }",
        "class Bad { fn f(x: Missing); } fn main() {}",
        "enum E { A, A } fn main() {}",
        "enum E { A(E) } fn main() {}",
        "enum E { A(i32), B } fn main() { $x = E::A(true); }",
        "enum E { A, B } fn main() { $x = E::A => { E::A => 1 }; }",
        "fn same<T>(x:T,y:T)->T { x } fn main() { print(same(1,true)); }",
        "fn missing<T>(x:i32)->T { x } fn main() { missing(1); }",
        "fn grow<T>(x:T)->i32 { grow([x]) } fn main() { grow(1); }",
    ] {
        fs::write(&entry, bad).unwrap();
        let result = Command::new(&stage4)
            .arg("emit-llvm")
            .arg(&entry)
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(2), "{bad}: {result:?}");
        assert!(result.stdout.is_empty());
    }
    fs::write(&entry, "enum List { End, Next(List) } fn main() { $list = List::End; $other = List::Next(list); print(42); &list = other; }").unwrap();
    fs::write(
        &ll,
        success(Command::new(&stage4).arg("emit-llvm").arg(&entry)),
    )
    .unwrap();
    let native = scratch.0.join("recursive-enum-cycle");
    success(
        Command::new("clang")
            .args(["-O2", "-pthread"])
            .arg(&ll)
            .arg("-o")
            .arg(&native),
    );
    let run = Command::new(&native).output().unwrap();
    assert_eq!(run.status.code(), Some(70));
    assert_eq!(run.stdout, b"42\n");

    for (value, diagnostic) in [
        ("2147483647 + 1", "integer overflow"),
        ("6 / 0", "division by zero"),
        ("-2147483648 / -1", "integer overflow"),
        ("1u32 << 32", "shift count out of range"),
    ] {
        fs::write(
            &sample,
            format!("fn main() {{ print(7); print({value}); }}"),
        )
        .unwrap();
        fs::write(
            &ll,
            success(Command::new(&stage3).arg("emit-llvm").arg(&sample)),
        )
        .unwrap();
        let binary = scratch.0.join("checked-error");
        success(
            Command::new("clang")
                .args(["-O2", "-pthread"])
                .arg(&ll)
                .arg("-o")
                .arg(&binary),
        );
        let run = Command::new(&binary).output().unwrap();
        assert_eq!(run.status.code(), Some(70));
        assert_eq!(run.stdout, b"7\n");
        assert!(String::from_utf8_lossy(&run.stderr).contains(diagnostic));
    }
}
