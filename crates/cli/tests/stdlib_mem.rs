#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;

use redesign_support::assert_output;

#[test]
fn storage_identity_distinguishes_rebinding_from_shared_mutation() {
    assert_output(
        r#"
        #stdlib::mem;
        $value = 7;
        $alias = value;
        $copy = mem::copy(value);
        $clone = mem::clone(value);
        print(mem::same(value, alias));
        print(mem::same(value, 7));
        print(mem::same(value, copy));
        print(mem::same(value, clone));
        &alias = 9;
        print(value);
        print(copy);
        print(clone);
        alias = 9;
        print(mem::same(value, alias));
        "#,
        "true\nfalse\nfalse\nfalse\n9\n7\n7\nfalse\n",
    );
}

#[test]
fn aggregate_copy_shares_children_and_clone_preserves_internal_aliases() {
    assert_output(
        r#"
        #stdlib::mem;
        struct Pair { first: i32, second: i32 }
        $cell = 5;
        $original: Pair = .{ first = cell, second = cell };
        $copy = mem::copy(original);
        $clone = mem::clone(original);
        print(mem::same(original, copy));
        print(mem::same(original.first, copy.first));
        print(mem::same(original.first, clone.first));
        print(mem::same(clone.first, clone.second));
        &original.first = 7;
        print(copy.first);
        print(clone.first);
        &clone.first = 11;
        print(clone.second);
        print(original.second);

        $packed = [1, 2, 3, 4];
        $view = packed[1..3];
        $independent = mem::clone(view);
        print(mem::same(packed[1], view[0]));
        print(mem::same(packed[1], independent[0]));
        &view[0] = 15;
        print(packed[1]);
        print(independent[0]);

        $matrix: i32[][] = [[1, 2, 3]];
        $empty = matrix[0..0];
        $empty_clone: i32[0][3] = mem::clone(empty);
        $empty_copy: i32[0][3] = mem::copy(empty);
        print(mem::same(empty, empty_clone));
        print(mem::same(empty, empty_copy));
        struct MatrixHolder { data: i32[][] }
        $holder: MatrixHolder = .{ data = empty };
        $detached = mem::clone(holder);
        $nested: i32[0][3] = detached.data;
        print(nested.len());

        struct Empty {}
        $record: Empty = .{};
        print(mem::same(record, mem::clone(record)));
        "#,
        "false\ntrue\nfalse\ntrue\n7\n5\n11\n7\ntrue\nfalse\n15\n2\nfalse\nfalse\n0\nfalse\n",
    );
}

#[test]
fn clone_detaches_recursive_payloads_and_closure_captures() {
    assert_output(
        r#"
        #stdlib::mem;
        enum Chain { End, Next(Node) }
        struct Node { text: str, tail: Chain }
        $name = "shared";
        $text = str::format(":{name}:");
        $node: Node = .{ text = text, tail = Chain::End };
        $original: Chain = Chain::Next(node);
        $clone = mem::clone(original);
        &node.text = "changed";
        clone => {
            Chain::End => print("end"),
            Chain::Next(copy) => print(copy.text),
        };

        $count = 10;
        $increment = || { &count += 1; count };
        $detached = mem::clone(increment);
        print(increment());
        print(detached());
        print(increment());
        print(detached());
        print(count);
        "#,
        ":shared:\n11\n11\n12\n12\n12\n",
    );
}
