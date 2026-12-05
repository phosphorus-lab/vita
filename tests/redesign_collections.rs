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
