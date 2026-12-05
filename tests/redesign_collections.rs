mod redesign_support;

use redesign_support::assert_output;
use vita::{interpreter, redesign};

const GROWTH: &str = r#"
    #stdlib::collections;

    fn exercise(count: usize) -> bool {
        $table = collections::hash_map([0usize], [0usize], |key: usize| key + 0);
        $alias = table;
        $value = 10usize;
        $key = 0usize;
        ? !collections::hash_map_put(alias, key, value) { return false; }
        &key = count;
        $index = 1usize;
        * index < count {
            ? !collections::hash_map_put(alias, index, index + 10) { return false; }
            index += 1;
        }
        ? collections::hash_map_len(table) != count { return false; }
        &value = 9;
        $shared_value = collections::hash_map_get(table, 0usize) => {
            Result::Ok(found) => found == 9,
            Result::Err(_) => false,
        };
        ? !shared_value { return false; }
        index = 1;
        * index < count {
            $matches = collections::hash_map_get(table, index) => {
                Result::Ok(found) => found == index + 10,
                Result::Err(_) => false,
            };
            ? !matches { return false; }
            index += 1;
        }
        ? collections::hash_map_put(table, 17usize, 90usize) { return false; }
        ? !collections::hash_map_remove(alias, 18usize) { return false; }
        $missing = collections::hash_map_get(table, 18usize) => {
            Result::Ok(_) => false,
            Result::Err(_) => true,
        };
        missing && !collections::hash_map_remove(table, 18usize)
            && collections::hash_map_len(table) == count - 1
    }
"#;

#[test]
fn hash_map_grows_and_preserves_keys_values_and_aliases() {
    assert_output(&format!("{GROWTH}\nexercise(768usize)"), "true\n");
}

#[test]
fn hash_map_handles_thousands_of_items_within_a_fixed_execution_budget() {
    let program = redesign::check(&format!("{GROWTH}\nexercise(2048usize)")).unwrap();
    let (result, _) = interpreter::execute(&program, 2_000_000);
    assert!(
        matches!(result, Ok(interpreter::Value::Boolean(true))),
        "{result:?}"
    );
}

#[test]
fn set_preserves_collisions_and_reshuffles_without_calling_the_hash_again() {
    assert_output(
        r#"
        #stdlib::collections;

        fn exercise() -> bool {
            $calls = 0usize;
            $set = collections::set([0usize, 1, 1], |item: usize| {
                &calls += 1;
                (item / 2) * 256
            });
            $alias = set;
            $item = 2usize;
            * item < 64 {
                ? !collections::set_insert(alias, item) { return false; }
                item += 1;
            }
            ? calls != 65 || collections::set_len(set) != 64 { return false; }
            item = 0;
            * item < 64 {
                ? !collections::set_contains(set, item) { return false; }
                item += 1;
            }
            ? collections::set_insert(set, 31usize) { return false; }
            ? !collections::set_remove(alias, 30usize) { return false; }
            collections::set_contains(set, 31usize)
                && !collections::set_contains(set, 30usize)
                && collections::set_len(set) == 63
        }
        exercise()
        "#,
        "true\n",
    );
}

#[test]
fn mixed_hashes_split_when_new_hash_matches_the_leaf_head() {
    // Load the planet into the same module so the test can inspect its private layout.
    assert_output(
        &format!(
            r#"
            {}
            fn exercise_mixed_leaf() -> bool {{
                $table = hash_map([0usize], [0usize], |key: usize| {{
                    ? key == 4 {{ return 15usize; }}
                    ? key == 9 {{ return 8usize; }}
                    1usize
                }});
                $key = 0usize;
                * key < 9 {{
                    hash_map_put(table, key, key + 100);
                    key += 1;
                }}
                $split = table.root => {{
                    Bucket::Leaf(_) => false,
                    Bucket::Branch(directory) => directory.bitmap == 32770 && directory.children.len() == 2,
                }};
                ? !split || !hash_map_put(table, 9usize, 109usize) {{ return false; }}
                table.root => {{
                    Bucket::Leaf(_) => false,
                    Bucket::Branch(directory) => {{
                        ? directory.bitmap != 33026 || directory.children.len() != 3 {{ return false; }}
                        $middle = bucket_entries(directory.children[1]);
                        chain_first(middle) => {{
                            Result::Ok(entry) => entry.key == 9 && entry.value == 109,
                            Result::Err(_) => false,
                        }}
                    }},
                }}
            }}
            exercise_mixed_leaf()
            "#,
            include_str!("../planets/collections/src/lib.vita")
        ),
        "true\n",
    );
}

#[test]
fn removing_the_last_child_prunes_a_sparse_hash_path() {
    assert_output(
        &format!(
            r#"
            {}
            fn exercise_pruning() -> bool {{
                $table = hash_map([0usize], [0usize], |key: usize| {{
                    ? key == 4 {{ return 17293822569102704640usize; }}
                    1152921504606846976usize
                }});
                $alias = table;
                $key = 0usize;
                * key < 9 {{
                    hash_map_put(table, key, key + 100);
                    key += 1;
                }}
                $root = table.root => {{
                    Bucket::Leaf(_) => {{ return false; }},
                    Bucket::Branch(directory) => directory,
                }};
                ? root.bitmap != 1 || root.children.len() != 1 {{ return false; }}
                $depth = hash_bucket(table.root, 17293822569102704640usize, false) => {{
                    Result::Ok(position) => position.depth,
                    Result::Err(_) => 0usize,
                }};
                ? depth != 16 {{ return false; }}
                ? !hash_map_remove(alias, 4usize) || hash_map_remove(table, 4usize) {{ return false; }}
                ? hash_map_len(table) != 8 {{ return false; }}
                key = 0usize;
                * key < 9 {{
                    ? key != 4 {{
                        $found = hash_map_get(alias, key) => {{
                            Result::Ok(value) => value == key + 100,
                            Result::Err(_) => false,
                        }};
                        ? !found || !hash_map_remove(table, key) {{ return false; }}
                    }}
                    key += 1;
                }}
                $empty = table.root => {{
                    Bucket::Leaf(entries) => chain_len(entries) == 0,
                    Bucket::Branch(_) => false,
                }};
                empty && hash_map_len(alias) == 0 && hash_map_put(alias, 4usize, 42usize)
            }}
            exercise_pruning()
            "#,
            include_str!("../planets/collections/src/lib.vita")
        ),
        "true\n",
    );
}
