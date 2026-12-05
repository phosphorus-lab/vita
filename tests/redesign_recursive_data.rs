mod redesign_support;

use redesign_support::assert_output;

#[test]
fn walks_a_recursive_enum_by_matching_its_payload() {
    assert_output(
        "
        enum List { End, Next(List) }

        fn length(list: List) -> i32 {
            list => {
                List::End => 0,
                List::Next(tail) => 1 + length(tail),
            }
        }

        length(List::Next(List::Next(List::End)))
        ",
        "2\n",
    );
}

#[test]
fn dropping_a_long_list_does_not_recurse_on_the_host_stack() {
    assert_output(
        "
        enum List { End, Next(List) }

        fn build() -> List {
            $list = List::End;
            $remaining = 30000;
            * remaining > 0 {
                list = List::Next(list);
                remaining -= 1;
            }
            list
        }

        build() => {
            List::End => print(0),
            List::Next(tail) => print(1),
        };
        print(42);
        ",
        "1\n42\n",
    );
}

#[test]
fn recursive_record_and_enum_keep_their_fields_and_shared_cells() {
    assert_output(
        r#"
        enum Chain { End, Link(Node) }
        struct Node { cost: i32, name: str, next: Chain }

        fn sum(chain: Chain) -> i32 {
            chain => {
                Chain::End => 0,
                Chain::Link(node) => node.cost + sum(node.next),
            }
        }

        $cost = 2;
        $leaf: Node = .{ cost = cost, name = "last", next = Chain::End };
        $head: Node = .{ cost = 3, name = "first", next = Chain::Link(leaf) };
        $chain = Chain::Link(head);
        $alias = chain;
        &leaf.cost += 1;
        print(sum(chain));
        print(sum(alias));
        chain => {
            Chain::Link(node) => node.next => {
                Chain::Link(tail) => print(tail.name),
                Chain::End => print("end"),
            },
            Chain::End => print("end"),
        };
        "#,
        "6\n6\nlast\n",
    );
}

#[test]
fn generic_recursive_data_keeps_its_concrete_type_arguments() {
    assert_output(
        r#"
        enum List<T> { End, Next(Node<T>) }
        struct Node<T> { item: T, tail: List<T> }

        fn first<T>(list: List<T>, fallback: T) -> T {
            list => {
                List::End => fallback,
                List::Next(node) => node.item,
            }
        }

        $integer: Node<i32> = .{ item = 7, tail = List::End };
        $text: Node<str> = .{ item = "seven", tail = List::End };
        $integers: List<i32> = List::Next(integer);
        $words: List<str> = List::Next(text);
        print(first(integers, 0));
        print(first(words, ""));
        "#,
        "7\nseven\n",
    );
}

#[test]
fn a_record_can_recur_through_an_array_of_children() {
    assert_output(
        "
        struct Tree { weight: i32, children: Tree[] }

        fn total(tree: Tree) -> i32 {
            $sum = tree.weight;
            * $child:tree.children {
                sum += total(child);
            }
            sum
        }

        $leaf: Tree = .{ weight = 2, children = [] };
        $branch: Tree = .{ weight = 3, children = [leaf, leaf] };
        total(branch)
        ",
        "7\n",
    );
}

#[test]
fn recursive_payloads_and_fields_remain_nominally_typed() {
    for source in [
        "enum List { End, Next(List) } $list = List::Next(1);",
        "enum List { End, Next(List) } enum Other { End } $list = List::Next(Other::End);",
        "struct Tree { children: Tree[] } $tree: Tree = .{ children = [1] };",
    ] {
        let error = vita::redesign::check(source).unwrap_err();
        assert!(error.message.contains("expected"), "{error:?}");
    }
}

#[test]
fn type_cycles_without_a_finite_base_report_errors() {
    for source in [
        "struct R { next: R } print(1);",
        "enum E { Wrap(R) } struct R { e: E } print(1);",
        "enum E { Wrap(E) } print(1);",
        "struct R { children: R[1] } print(1);",
    ] {
        let error = vita::redesign::check(source).unwrap_err();
        assert!(error.message.contains("has no finite value"), "{error:?}");
    }
}

#[test]
fn recursive_arguments_cannot_expand_without_bound() {
    let error = vita::redesign::check(
        "enum List<T> { End, Next(List<Wrap<T>>) } struct Wrap<T> { value: T }
         $list: List<i32> = List::End;",
    )
    .unwrap_err();
    assert!(error.message.contains("compiler limit"), "{error:?}");
}
