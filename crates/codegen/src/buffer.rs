use std::fmt::Write;

pub(super) fn emit_runtime(output: &mut String, layouts: &[(u32, bool)]) {
    if layouts.is_empty() {
        return;
    }
    output.push_str(include_str!("buffer.ll"));
    for &(bits, writable) in layouts {
        let width = bits / 8;
        let max_length = i64::MAX / i64::from(width);
        let mode = if writable { "write" } else { "read" };
        writeln!(
            output,
            r#"
define internal ptr @__vita_buffer_{mode}_{bits}(ptr %foreign, ptr %map, i1 %shared) {{
entry:
  %length = call i64 @__vita_array_length(ptr %map)"#,
        )
        .unwrap();
        if !writable && bits == 32 {
            output.push_str(
                r#"  %packed = call ptr @__vita_buffer_packed_read(ptr %map)
  %use.packed = icmp ne ptr %packed, null
  br i1 %use.packed, label %direct, label %scratch
direct:
  call void %foreign(ptr %packed, i64 %length)
  ret ptr %map
scratch:
"#,
            );
        }
        writeln!(
            output,
            r#"  %bytes = mul i64 %length, {width}
  %fits = icmp ule i64 %length, {max_length}
  %buffer = call ptr @__vita_buffer_alloc(i64 %bytes, i1 %fits)
  br label %gather.header
gather.header:
  %index = phi i64 [ 0, %{gather_entry} ], [ %next, %gather ]
  %gather.done = icmp eq i64 %index, %length
  br i1 %gather.done, label %invoke, label %gather
gather:
  %slot = getelementptr inbounds i{bits}, ptr %buffer, i64 %index"#,
            gather_entry = if !writable && bits == 32 {
                "scratch"
            } else {
                "entry"
            },
        )
        .unwrap();
        if bits == 32 {
            output.push_str("  %value = call i32 @__vita_array_read_i32(ptr %map, i64 %index)\n");
        } else {
            let value = if bits == 128 { "%value" } else { "%wide" };
            writeln!(
                output,
                "  {value} = call i128 @__vita_buffer_read_cell(ptr %map, i64 %index)"
            )
            .unwrap();
            if bits != 128 {
                writeln!(output, "  %value = trunc i128 %wide to i{bits}").unwrap();
            }
        }
        writeln!(
            output,
            r#"  store i{bits} %value, ptr %slot, align {width}
  %next = add i64 %index, 1
  br label %gather.header
invoke:"#,
        )
        .unwrap();
        if writable {
            output.push_str(
                r#"  %snapshot = call ptr @__vita_buffer_alloc(i64 %bytes, i1 true)
  call void @llvm.memcpy.p0.p0.i64(ptr %snapshot, ptr %buffer, i64 %bytes, i1 false)
  call void %foreign(ptr %buffer, i64 %length)
  br label %scatter.header
scatter.header:
  %at = phi i64 [ 0, %invoke ], [ %advance, %scatter.next ]
  %current = phi ptr [ %map, %invoke ], [ %result, %scatter.next ]
  %scatter.done = icmp eq i64 %at, %length
  br i1 %scatter.done, label %finish, label %compare
compare:
"#,
            );
            writeln!(
                output,
                r#"  %before.slot = getelementptr inbounds i{bits}, ptr %snapshot, i64 %at
  %after.slot = getelementptr inbounds i{bits}, ptr %buffer, i64 %at
  %before = load i{bits}, ptr %before.slot, align {width}
  %after = load i{bits}, ptr %after.slot, align {width}
  %changed = icmp ne i{bits} %before, %after
  br i1 %changed, label %commit, label %scatter.next
commit:"#,
            )
            .unwrap();
            let data = if bits == 128 {
                "%after"
            } else {
                writeln!(output, "  %data = zext i{bits} %after to i128").unwrap();
                "%data"
            };
            writeln!(
                output,
                r#"  %updated = call ptr @__vita_buffer_commit(ptr %current, i1 %shared, i64 %at, i128 {data})
  br label %scatter.next
scatter.next:
  %result = phi ptr [ %current, %compare ], [ %updated, %commit ]
  %advance = add i64 %at, 1
  br label %scatter.header
finish:
  call void @free(ptr %snapshot)
  call void @free(ptr %buffer)
  ret ptr %current
}}"#,
            )
            .unwrap();
        } else {
            output.push_str(
                "  call void %foreign(ptr %buffer, i64 %length)\n  call void @free(ptr %buffer)\n  ret ptr %map\n}\n",
            );
        }
    }
}
