mod redesign_support;

use redesign_support::assert_program;
use vita::{llvm, redesign, scalar_abi, scalar_locals};

#[test]
fn raw_spans_stop_at_each_cache_or_override_entry_in_offset_views() {
    let program = redesign::check(
        r#"
        fn sum(a: i32[], b: i32[]) -> i32 {
            $i: usize = 0;
            $s = 0;
            * i < a.len() { s += a[i] + b[i]; i += 1; }
            s
        }
        $a = [0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,
              16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31];
        $b = a;
        $i: usize = 1;
        * i < 14 { &a[i] += 50; i += 1; }
        b[4] = 1;
        b[14] = 7;
        $held = b[4];
        &held += 3;
        print(sum(a[3..23], b[4..24]));
        $repeat: i32[65] = [5; 65];
        print(sum(repeat[17..37], a[3..23]));
        &repeat[20] += 100;
        print(sum(repeat[17..37], a[3..23]));
        print(sum(a[3..3], b[4..4]));
        "#,
    )
    .unwrap();
    let (program, _) = scalar_abi::optimize(&program);
    let (program, _) = scalar_locals::optimize(&program);
    assert!(llvm::emit(&program).contains("call {ptr,i64,i64} @__vita_packed_scan_span"));
    assert_program(&program, "1513\n900\n1000\n0\n");
}
