#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;

use redesign_support::assert_output;

#[test]
fn lists_are_persistent_and_stacks_and_queues_share_updates() {
    assert_output(
        r#"
        #stdlib::collections;
        $list = collections::list(["b", "c"]);
        $extended = collections::list_prepend(list, "a");
        print(collections::list_len(list));
        print(collections::list_len(extended));
        collections::list_first(extended) => {
            Result::Ok(item) => print(item), Result::Err(error) => print(error)
        };
        $reversed = collections::list_reverse(collections::list_rest(extended));
        collections::list_first(reversed) => {
            Result::Ok(item) => print(item), Result::Err(error) => print(error)
        };

        $stack = collections::stack([1, 2]);
        $same_stack = stack;
        collections::stack_push(same_stack, 3);
        print(collections::stack_len(stack));
        collections::stack_peek(stack) => {
            Result::Ok(item) => print(item), Result::Err(error) => print(error)
        };
        * step:[0, 0, 0, 0] {
            collections::stack_pop(stack) => {
                Result::Ok(item) => print(item), Result::Err(error) => print(error)
            };
        }

        $queue = collections::queue([1, 2]);
        $same_queue = queue;
        collections::queue_push(same_queue, 3);
        collections::queue_push(queue, 4);
        print(collections::queue_len(queue));
        * step:[0, 0] {
            collections::queue_pop(same_queue) => {
                Result::Ok(item) => print(item), Result::Err(error) => print(error)
            };
        }
        collections::queue_peek(queue) => {
            Result::Ok(item) => print(item), Result::Err(error) => print(error)
        };
        collections::queue_push(queue, 5);
        * step:[0, 0, 0, 0] {
            collections::queue_pop(queue) => {
                Result::Ok(item) => print(item), Result::Err(error) => print(error)
            };
        }
        "#,
        "2
3
a
c
3
3
3
2
1
empty list
4
1
2
3
3
4
5
empty list
",
    );
}

#[test]
fn hash_map_and_set_handle_collisions_replacement_and_removal() {
    assert_output(
        r#"
        #stdlib::collections;
        $keys: usize[] = [];
        $values: str[] = [];
        $hash = |key: usize| key;
        $map = collections::hash_map(keys, values, hash);
        $alias = map;
        $key: usize = 1;
        print(collections::hash_map_put(map, key, "one"));
        print(collections::hash_map_put(alias, 17, "seventeen"));
        print(collections::hash_map_put(map, 2, "two"));
        &key = 5;
        map_get(map, 1);
        map_get(map, 5);
        print(collections::hash_map_put(map, 1, "first"));
        print(collections::hash_map_len(alias));
        map_get(alias, 1);
        map_get(alias, 17);
        print(collections::hash_map_remove(alias, 17));
        print(collections::hash_map_remove(alias, 17));
        print(collections::hash_map_len(map));
        map_get(map, 17);
        map_get(map, 1);
        map_get(map, 2);

        $hash_calls: usize = 0;
        $collision = |item: str| { &hash_calls += 1; 0usize };
        $set = collections::set(["a", "b", "a"], collision);
        print(collections::set_len(set));
        print(collections::set_contains(set, "b"));
        print(collections::set_insert(set, "b"));
        print(collections::set_insert(set, "c"));
        print(collections::set_remove(set, "a"));
        print(collections::set_contains(set, "a"));
        print(collections::set_contains(set, "b"));
        print(collections::set_len(set));
        print(hash_calls);

        fn map_get(map, key: usize) {
            collections::hash_map_get(map, key) => {
                Result::Ok(value) => print(value), Result::Err(error) => print(error)
            };
        }
        "#,
        concat!(
            "true
true
true
one
missing key
false
3
first
seventeen
",
            "true
false
2
missing key
first
two
2
true
false
true
",
            "true
false
true
2
9
",
        ),
    );
}

#[test]
fn iterator_operations_preserve_order_and_skip_empty_inputs() {
    assert_output(
        r#"
        #stdlib::{collections, iter};
        $calls = 0;
        $double = |item: i32| { &calls += 1; item * 2 };
        $mapped = iter::map([2, 3, 4], double);
        print(iter::map_len(mapped));
        print(calls);
        print(iter::map_at(mapped, 2));
        print(calls);
        $empty: i32[] = [];
        $collected = iter::map_collect([2, 3, 4], double, empty);
        print(iter::fold_list(collected, 0, |acc: i32, item: i32| acc * 10 + item));
        $filtered = iter::filter_list(collected, |item: i32| item % 4 == 0);
        print(iter::fold_list(filtered, 0, |acc: i32, item: i32| acc * 10 + item));
        $odd = iter::filter([1, 2, 3], |item: i32| item % 2 == 1);
        print(iter::fold_list(odd, 0, |acc: i32, item: i32| acc * 10 + item));
        print(iter::fold([2, 3, 4], 0, |acc: i32, item: i32| acc * 10 + item));
        print(iter::fold_map(mapped, 0, |acc: i32, item: i32| acc * 10 + item));
        print(collections::list_len(iter::map_collect(empty, double, empty)));
        print(iter::fold(empty, 10, |acc: i32, item: i32| acc + item));
        print(calls);
        "#,
        "3\n0\n8\n1\n468\n48\n13\n234\n468\n0\n10\n7\n",
    );
}

#[test]
fn fused_iterator_consumers_interleave_callbacks_and_skip_rejected_items() {
    assert_output(
        r#"
        #stdlib::iter;
        $state = 0;
        $transform = |item: i32| { &state = state * 10 + 1; item * 2 };
        $keep = |item: i32| { &state = state * 10 + 2; item != 4 };
        $combine = |acc: i32, item: i32| { &state = state * 10 + 3; acc * 10 + item };
        $mapped = iter::map([1, 2, 3], transform);
        print(mapped.fold(0, combine));
        print(state);
        &state = 0;
        print(mapped.fold_filtered(0, keep, combine));
        print(state);
        &state = 0;
        print(iter::fold_filtered([2, 4, 6], 0, keep, combine));
        print(state);
        $empty: i32[] = [];
        print(iter::fold_filtered(empty, 100, keep, combine));
        print(state);
        "#,
        "246\n131313\n26\n12312123\n26\n23223\n100\n23223\n",
    );
}

#[test]
fn exported_collection_methods_and_size_capability_work_across_modules() {
    assert_output(
        r#"
        #stdlib::{collections, iter};

        fn size<T: collections::Sized>(items: T) -> usize { items.len() }
        fn empty<T: collections::Sized>(items: T) -> bool { items.is_empty() }

        $list: collections::List<i32> = collections::List::new([1, 2]);
        $extended = list.prepend(0).reverse();
        print(collections::Sized::list.len());
        print(size(extended));
        print(empty(list.empty_like()));
        extended.first() => {
            Result::Ok(item) => print(item), Result::Err(error) => print(error)
        };

        $stack = collections::Stack::new([1, 2, 3]);
        $alias = stack;
        alias.push(4);
        stack.pop() => {
            Result::Ok(item) => print(item), Result::Err(error) => print(error)
        };
        print(size(alias));

        $queue = collections::Queue::new([1, 2]);
        queue.push(3);
        print(size(queue));
        queue.pop() => {
            Result::Ok(item) => print(item), Result::Err(error) => print(error)
        };

        $hash = |item: usize| item;
        $table = collections::HashMap::new([0usize], [""], hash);
        print(empty(table));
        print(table.put(1, "one"));
        table.get(1) => {
            Result::Ok(value) => print(value), Result::Err(error) => print(error)
        };
        print(table.remove(1));
        print(empty(table));

        $set = collections::Set::new([1usize], hash);
        print(set.insert(2));
        print(set.contains(2));
        print(set.remove(1));
        print(size(set));

        $mapped = iter::Map::new([2, 3], |item: i32| item * 2);
        print(size(mapped));
        print(mapped.at(1));
        print(mapped.fold(0, |acc: i32, item: i32| acc * 10 + item));
        "#,
        concat!(
            "2\n3\ntrue\n2\n3\n4\n3\n1\ntrue\ntrue\none\n",
            "true\ntrue\ntrue\ntrue\ntrue\n1\n2\n6\n46\n",
        ),
    );
}

#[test]
fn collection_methods_take_snapshots_and_can_publish_shared_updates() {
    assert_output(
        r#"
        #stdlib::collections;
        $map = collections::HashMap::new([0usize], [0usize], |key: usize| key + 0);
        $i = 0usize;
        * i < 30 { map.put(i, i + 10); i += 1; }
        $snap = map;
        map.remove(4usize);
        map.put(5usize, 500usize);
        map.put(66usize, 600usize);
        print(snap.len());
        print(snap.get(4usize).unwrap());
        print(snap.get(5usize).unwrap());
        print(snap.get(66usize).is_err());
        print(map.get(5usize).unwrap());
        $shared = map;
        (&map).put(5usize, 501usize);
        print(shared.get(5usize).unwrap());

        $set = collections::Set::new([1usize, 2usize], |item: usize| item + 0);
        $set_snap = set;
        set.remove(1usize);
        print(set_snap.contains(1usize));
        print(set.contains(1usize));
        $queue = collections::Queue::new([1]);
        $queue_snap = queue;
        queue.push(2);
        print(queue.pop().unwrap());
        print(queue.pop().unwrap());
        print(queue_snap.peek().unwrap());
        $stack = collections::Stack::new([3]);
        $stack_snap = stack;
        stack.push(4);
        print(stack.pop().unwrap());
        print(stack_snap.peek().unwrap());
        "#,
        "30\n14\n15\ntrue\n500\n501\ntrue\nfalse\n1\n2\n1\n4\n3\n",
    );
}
