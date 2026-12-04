mod redesign_support;

use redesign_support::{assert_output, assert_program};
use vita::ir::{ExpressionKind, Statement};

#[test]
fn releases_dead_and_branch_excluded_bindings_on_the_selected_edge() {
    let program = vita::redesign::check(
        r#"
        fn main() {
            $never_used = 14;
            $yes_only = 20;
            $no_only = 30;
            $choice = true;
            ? choice { print(yes_only); }! { print(no_only); }
        }
        "#,
    )
    .unwrap();
    let function = &program.functions[program.entry];
    let [
        Statement::Initialize { local: unused, .. },
        Statement::ReleaseCell(released),
        ..,
    ] = function.body.statements.as_slice()
    else {
        panic!("an unused initializer must be released immediately");
    };
    assert_eq!(unused, released);
    let (then_block, else_block, condition) = function
        .body
        .statements
        .iter()
        .find_map(|statement| match statement {
            Statement::If {
                then_block,
                else_block,
                condition,
            } => Some((then_block, else_block, condition)),
            _ => None,
        })
        .unwrap();
    assert!(
        matches!(&condition.kind, ExpressionKind::CellRead(value) if matches!(value.kind, ExpressionKind::ReleaseCells { .. }))
    );
    let name = |statement: &Statement| match statement {
        Statement::ReleaseCell(local) => function.locals[*local].name.as_str(),
        _ => panic!("expected a branch-edge release"),
    };
    assert_eq!(name(&then_block.statements[0]), "no_only");
    assert_eq!(name(&else_block.statements[0]), "yes_only");
    assert_program(&program, "20\n");
}

#[test]
fn releases_slots_on_last_use_without_breaking_loop_back_edges_or_returned_aliases() {
    assert_output(
        r#"
        fn share($i32 value) { value }
        fn main() {
            $limit = 3;
            $n = 0;
            $sum = 0;
            * n < limit {
                n += 1;
                ? n == 2 { continue; }
                $item = share(n);
                sum += item;
            }
            $retained = share(sum);
            * {
                &retained += 1;
                ? retained == 5 { break; }
            }
            retained
        }
        "#,
        "5\n",
    );
}

#[test]
fn captures_the_update_target_before_an_unconditional_rhs_rebind() {
    assert_output(
        r#"
        fn main() {
            $a = 3;
            $b = a;
            $other = 20;
            &b = { b = other; 5 };
            $array = [a];
            &array[0] += { array = [other]; 1 };
            print(b);
            print(array[0]);
            a
        }
        "#,
        "20\n20\n6\n",
    );
}
