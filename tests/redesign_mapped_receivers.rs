mod redesign_support;

use redesign_support::assert_output;

#[test]
fn projected_receiver_is_resolved_once_and_written_back_after_mapping() {
    assert_output(
        r#"
        struct Counter { value: i32 }
        struct Holder { counters: Counter[2] }
        impl Counter {
            fn add(items: i32... => {
                Integer(n) => { print(.value); n },
            }, tail: i32) -> i32 {
                .value += items[0] + items[1] + tail;
                .value
            }
        }
        fn index(calls: usize) -> usize { &calls += 1; print(calls); 0 }
        fn argument(n: i32) { print(n); n }
        $calls: usize = 0;
        $start: Counter = .{ value = 10 };
        $holder: Holder = .{ counters = [start, Counter { value = 90 }] };
        print(holder.counters[index(calls)].add(argument(1), argument(2), argument(3)));
        print(calls);
        print(holder.counters[0].value);
        print(holder.counters[1].value);
        print(start.value);
        "#,
        "1\n1\n10\n2\n10\n3\n16\n1\n16\n90\n10\n",
    );
}

#[test]
fn shared_mapped_receiver_updates_alias_and_early_mapping_return_skips_method() {
    assert_output(
        r#"
        struct Counter { value: i32 }
        impl Counter {
            fn add(items: i32... => {
                Integer(n) => n,
                Boolean(stop) => { return .value; },
            }, tail: i32) -> i32 {
                .value += items[0] + tail;
                .value
            }
        }
        $counter: Counter = .{ value = 6 };
        $alias = counter;
        print((&counter).add(3, 4));
        print(alias.value);
        print((&counter).add(true, { print(99); 2 }, { print(98); 3 }));
        print(counter.value);
        "#,
        "13\n13\n13\n13\n",
    );
}

#[test]
fn caller_return_during_mapping_releases_the_receiver_snapshot() {
    assert_output(
        r#"
        struct Counter { value: i32 }
        impl Counter {
            fn add(items: i32... => {
                Integer(n) => { &n += 1; n },
            }) {
                .value += items[0];
            }
        }
        fn run(counter: Counter, n: i32) -> i32 {
            counter.add(&n, { return n; });
        }
        $counter: Counter = .{ value = 5 };
        $n = 10;
        print(run(counter, &n));
        print(n);
        print(counter.value);
        "#,
        "11\n11\n5\n",
    );
}

#[test]
fn mapping_body_can_replace_receiver_and_return_before_the_method_runs() {
    assert_output(
        r#"
        struct Counter { value: i32 }
        impl Counter {
            fn add(items: i32... => {
                Integer(n) => {
                    .value += n;
                    .value > 5 ? { return .value; }! { n }
                },
            }, tail: i32) -> i32 {
                print(tail);
                items[0]
            }
        }
        $counter: Counter = .{ value = 5 };
        $alias = counter;
        print(counter.add(2, { print(99); 3 }));
        print(counter.value);
        print(alias.value);
        "#,
        "7\n7\n5\n",
    );
}

#[test]
fn temporary_receiver_is_evaluated_before_mapping_inputs() {
    assert_output(
        r#"
        struct Counter { value: i32 }
        impl Counter {
            fn add(items: i32... => {
                Integer(n) => { print(.value); n },
            }) -> i32 {
                .value += items[0];
                .value
            }
        }
        fn make() -> Counter { print(1); .{ value = 10 } }
        print(make().add({ print(2); 3 }));
        "#,
        "1\n2\n10\n13\n",
    );
}
