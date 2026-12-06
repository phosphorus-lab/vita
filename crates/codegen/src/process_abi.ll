@environ = external global ptr
@__vita_host_retained = external thread_local global ptr
declare i64 @strlen(ptr)
declare i32 @strcmp(ptr, ptr)
declare ptr @getenv(ptr)
declare ptr @strerror(i32)
declare ptr @__errno_location()
declare i32 @isatty(i32)
declare i32 @ioctl(i32, i64, ...)
declare ptr @newlocale(i32, ptr, ptr)
declare ptr @nl_langinfo_l(i32, ptr)
declare void @freelocale(ptr)
declare i32 @poll(ptr, i64, i32)
declare i64 @read(i32, ptr, i64)
declare i32 @close(i32)
declare i32 @fflush(ptr)
declare i32 @memfd_create(ptr, i32)
declare i64 @pread(i32, ptr, i64, i64)
declare i32 @pipe2(ptr, i32)
declare i32 @posix_spawn_file_actions_init(ptr)
declare i32 @posix_spawn_file_actions_adddup2(ptr, i32, i32)
declare i32 @posix_spawn_file_actions_destroy(ptr)
declare i32 @fstat(i32, ptr)
declare i32 @posix_spawnp(ptr, ptr, ptr, ptr, ptr, ptr)
declare i32 @waitpid(i32, ptr, i32)

define internal i64 @__vita_raw_cmd_byte(i64 %addr) {
  %p = inttoptr i64 %addr to ptr
  %value = load i8, ptr %p
  %w = zext i8 %value to i64
  ret i64 %w
}
define internal void @__vita_raw_cmd_put_byte(i64 %addr, i64 %word) {
  %p = inttoptr i64 %addr to ptr
  %v = trunc i64 %word to i8
  store i8 %v, ptr %p
  ret void
}
define internal i64 @__vita_raw_cmd_c_length(i64 %addr) {
  %p = inttoptr i64 %addr to ptr
  %n = call i64 @strlen(ptr %p)
  ret i64 %n
}
define internal i64 @__vita_raw_cmd_write_stderr(i64 %addr, i64 %n) {
  %p = inttoptr i64 %addr to ptr
  %r = call i64 @write(i32 2, ptr %p, i64 %n)
  ret i64 %r
}
define internal i64 @__vita_raw_cmd_os_error() {
  %p = call ptr @__errno_location()
  %n = load i32, ptr %p
  %r = sext i32 %n to i64
  ret i64 %r
}
define internal void @__vita_raw_cmd_leave(i64 %status) {
  %s = trunc i64 %status to i32
  call void @exit(i32 %s)
  unreachable
}
define internal i64 @__vita_raw_cmd_error_message(i64 %error) {
  %s = trunc i64 %error to i32
  %p = call ptr @strerror(i32 %s)
  %r = ptrtoint ptr %p to i64
  ret i64 %r
}
define internal i64 @__vita_raw_cmd_columns(i64 %fd) {
  %f = trunc i64 %fd to i32
  %t = call i32 @isatty(i32 %f)
  %tty = icmp ne i32 %t, 0
  br i1 %tty, label %winsize, label %absent
absent:
  ret i64 0
winsize:
  %buf = alloca [4 x i16], align 2
  store [4 x i16] zeroinitializer, ptr %buf
  %status = call i32 (i32, i64, ...) @ioctl(i32 %f, i64 21523, ptr %buf)
  %col = getelementptr i16, ptr %buf, i64 1
  %n = load i16, ptr %col
  %w = zext i16 %n to i64
  %nonzero = icmp ne i16 %n, 0
  %ok = icmp eq i32 %status, 0
  %valid = and i1 %ok, %nonzero
  %result = select i1 %valid, i64 %w, i64 80
  ret i64 %result
}
define internal i64 @__vita_raw_cmd_open_locale(i64 %addr) {
  %p = inttoptr i64 %addr to ptr
  %loc = call ptr @newlocale(i32 1, ptr %p, ptr null)
  %r = ptrtoint ptr %loc to i64
  ret i64 %r
}
define internal i64 @__vita_raw_cmd_language_codeset(i64 %loc) {
  %l = inttoptr i64 %loc to ptr
  %p = call ptr @nl_langinfo_l(i32 14, ptr %l)
  %r = ptrtoint ptr %p to i64
  ret i64 %r
}
define internal i1 @__vita_raw_cmd_equal(i64 %left, i64 %right) {
  %a = inttoptr i64 %left to ptr
  %b = inttoptr i64 %right to ptr
  %n = call i32 @strcmp(ptr %a, ptr %b)
  %r = icmp eq i32 %n, 0
  ret i1 %r
}
define internal void @__vita_raw_cmd_close_locale(i64 %addr) {
  %p = inttoptr i64 %addr to ptr
  call void @freelocale(ptr %p)
  ret void
}
define internal i64 @__vita_raw_cmd_environment(i64 %addr) {
  %p = inttoptr i64 %addr to ptr
  %v = call ptr @getenv(ptr %p)
  %r = ptrtoint ptr %v to i64
  ret i64 %r
}
define internal i64 @__vita_raw_cmd_poll_read(i64 %fd, i64 %timeout) {
  %f = trunc i64 %fd to i32
  %t = trunc i64 %timeout to i32
  %p = alloca {i32, i16, i16}, align 4
  %entry = insertvalue {i32, i16, i16} {i32 0,i16 1,i16 0}, i32 %f, 0
  store {i32,i16,i16} %entry, ptr %p
  %ready = call i32 @poll(ptr %p, i64 1, i32 %t)
  %w = sext i32 %ready to i64
  %has = icmp sgt i32 %ready, 0
  %slot = getelementptr {i32,i16,i16}, ptr %p, i32 0, i32 2
  %flags = load i16, ptr %slot
  %bits = zext i16 %flags to i64
  %r = select i1 %has, i64 %bits, i64 %w
  ret i64 %r
}
define internal i64 @__vita_raw_cmd_read_fd(i64 %fd, i64 %addr, i64 %length) {
  %f = trunc i64 %fd to i32
  %p = inttoptr i64 %addr to ptr
  %n = call i64 @read(i32 %f, ptr %p, i64 %length)
  ret i64 %n
}
define internal void @__vita_raw_cmd_close_fd(i64 %fd) {
  %f = trunc i64 %fd to i32
  call i32 @close(i32 %f)
  ret void
}
define internal i64 @__vita_raw_cmd_word(i64 %v) {
  ret i64 %v
}
define internal i64 @__vita_raw_cmd_flush_output() {
  %n = call i32 @fflush(ptr null)
  %r = sext i32 %n to i64
  ret i64 %r
}
define internal i64 @__vita_raw_cmd_progress_open(i64 %name) {
  %p = inttoptr i64 %name to ptr
  %fd = call i32 @memfd_create(ptr %p, i32 1)
  %r = sext i32 %fd to i64
  ret i64 %r
}
define internal i64 @__vita_raw_cmd_progress_read(i64 %fd) {
  %f = trunc i64 %fd to i32
  %buf = alloca i64
  store i64 0, ptr %buf
  %n = call i64 @pread(i32 %f, ptr %buf, i64 8, i64 0)
  %full = icmp eq i64 %n, 8
  %value = load i64, ptr %buf
  %result = select i1 %full, i64 %value, i64 0
  ret i64 %result
}
define internal i64 @__vita_raw_cmd_make_pipe(i64 %addr) {
  %p = inttoptr i64 %addr to ptr
  %n = call i32 @pipe2(ptr %p, i32 524288)
  %r = sext i32 %n to i64
  ret i64 %r
}
define internal i64 @__vita_raw_cmd_load_int(i64 %addr) {
  %p = inttoptr i64 %addr to ptr
  %n = load i32, ptr %p
  %r = sext i32 %n to i64
  ret i64 %r
}
define internal i64 @__vita_raw_cmd_actions_init(i64 %addr) {
  %p = inttoptr i64 %addr to ptr
  %n = call i32 @posix_spawn_file_actions_init(ptr %p)
  %r = sext i32 %n to i64
  ret i64 %r
}
define internal i64 @__vita_raw_cmd_actions_dup(i64 %addr, i64 %from, i64 %to) {
  %p = inttoptr i64 %addr to ptr
  %src = trunc i64 %from to i32
  %dst = trunc i64 %to to i32
  %n = call i32 @posix_spawn_file_actions_adddup2(ptr %p, i32 %src, i32 %dst)
  %r = sext i32 %n to i64
  ret i64 %r
}
define internal void @__vita_raw_cmd_actions_destroy(i64 %addr) {
  %p = inttoptr i64 %addr to ptr
  call i32 @posix_spawn_file_actions_destroy(ptr %p)
  ret void
}
define internal i1 @__vita_raw_cmd_same_terminal() {
  %t = call i32 @isatty(i32 1)
  %tty = icmp ne i32 %t, 0
  br i1 %tty, label %inspect, label %no
inspect:
  %s1 = alloca [144 x i8], align 8
  %s2 = alloca [144 x i8], align 8
  %a = call i32 @fstat(i32 1, ptr %s1)
  %b = call i32 @fstat(i32 2, ptr %s2)
  %status = or i32 %a, %b
  %ok = icmp eq i32 %status, 0
  br i1 %ok, label %device, label %no
device:
  %p1 = getelementptr i8, ptr %s1, i64 40
  %p2 = getelementptr i8, ptr %s2, i64 40
  %id1 = load i64, ptr %p1
  %id2 = load i64, ptr %p2
  %r = icmp eq i64 %id1, %id2
  ret i1 %r
no:
  ret i1 false
}
define internal i64 @__vita_raw_cmd_spawn(i64 %child, i64 %program, i64 %actions, i64 %argv) {
  %c = inttoptr i64 %child to ptr
  %p = inttoptr i64 %program to ptr
  %a = inttoptr i64 %actions to ptr
  %v = inttoptr i64 %argv to ptr
  %env = load ptr, ptr @environ
  %n = call i32 @posix_spawnp(ptr %c, ptr %p, ptr %a, ptr null, ptr %v, ptr %env)
  %r = sext i32 %n to i64
  ret i64 %r
}
define internal i64 @__vita_raw_cmd_wait_child(i64 %pid, i64 %addr) {
  %f = trunc i64 %pid to i32
  %p = inttoptr i64 %addr to ptr
  %n = call i32 @waitpid(i32 %f, ptr %p, i32 0)
  %r = sext i32 %n to i64
  ret i64 %r
}
define internal void @__vita_raw_cmd_retain_reply(i64 %addr) {
  %p = inttoptr i64 %addr to ptr
  store ptr %p, ptr @__vita_host_retained
  ret void
}
