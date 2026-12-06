mod redesign_support;

#[test]
fn scalar_and_string_reads_observe_aliases_and_effectful_index_snapshots() {
    redesign_support::assert_output(
        r#"
        $a: f64[2] = [2.0, 3.0];
        $b = a;
        &b[1] = 9.0;
        print(a[1] == 9.0);
        print(a[{ a = [11.0, 12.0]; 0usize }] == 2.0);
        print(a[0] == 11.0);
        struct Item { name: str }
        $r = Item { name = "old" };
        $copy = r;
        $saved = r.name;
        r.name = "new";
        print(copy.name); print(saved); print(r.name);
    "#,
        "true\ntrue\ntrue\nold\nold\nnew\n",
    );
}

#[test]
fn borrowed_reads_keep_bounds_diagnostics() {
    let program = vita::redesign::check(
        "$a: f64[2] = [1.0, 2.0]; $b = a; print(b[0] == 1.0); print(a[2] == 2.0);",
    )
    .unwrap();
    redesign_support::assert_native_failure(&program, vita::diagnostic::FailureKind::Bounds);
}

#[test]
fn shared_writes_keep_targets_through_aliases_and_rebinding_rhs() {
    redesign_support::assert_output(
        r#"
        $a = [[2usize, 3usize], [4usize, 5usize]];
        $b = a;
        $i: usize = 1;
        &a[i / 2][i % 2] = b[1][i];
        print(b[0][1]);
        &a[1][0] = { a = [[0usize, 0usize], [0usize, 0usize]]; 7usize };
        print(b[1][0]); print(a[1][0]);
    "#,
        "5\n7\n0\n",
    );
}

#[test]
fn handing_a_final_reference_to_the_caller_preserves_shared_children() {
    let program = vita::redesign::check(
        r#"
        struct State { values: str[] }
        fn forward(x: State) -> State { x }
        $a = State { values = ["hello", "world"] };
        $b = forward(a);
        &b.values[0] = "Vita";
        print(a.values[0]); print(b.values[1]);
    "#,
    )
    .unwrap();
    let idx = program
        .functions
        .iter()
        .position(|f| f.name == "forward")
        .unwrap();
    let ir = vita::llvm::emit(&program);
    let body = ir
        .lines()
        .skip_while(|line| {
            !line.starts_with("define") || !line.contains(&format!("@__vita_function_{idx}("))
        })
        .take_while(|line| *line != "}")
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        body.contains("ret { ptr, i1 }") && !body.contains("@__vita_cell_retain"),
        "{body}"
    );
    redesign_support::assert_program(&program, "Vita\nworld\n");
}
