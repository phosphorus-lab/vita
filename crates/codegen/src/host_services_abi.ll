@__vita_host_retained = internal thread_local global ptr null
@__vita_host_argc = internal global i32 0
@__vita_host_argv = internal global ptr null

declare i64 @getrandom(ptr, i64, i32)
declare i32 @close(i32)
declare ptr @__errno_location()

define internal i64 @__vita_raw_entropy_read(i64 %address, i64 %length) {
  %bytes = inttoptr i64 %address to ptr
  %count = call i64 @getrandom(ptr %bytes, i64 %length, i32 0)
  ret i64 %count
}

define internal i64 @__vita_raw_write_bytes(i32 %descriptor, i64 %address, i64 %length) {
  %bytes = inttoptr i64 %address to ptr
  %count = call i64 @write(i32 %descriptor, ptr %bytes, i64 %length)
  ret i64 %count
}

define internal i32 @__vita_raw_close_file(i32 %descriptor) {
  %status = call i32 @close(i32 %descriptor)
  ret i32 %status
}

define internal i32 @__vita_raw_last_error() {
  %address = call ptr @__errno_location()
  %errno = load i32, ptr %address, align 4
  ret i32 %errno
}

define internal i64 @__vita_raw_as_word(i64 %value) {
  ret i64 %value
}

define internal i64 @__vita_raw_read_byte(i64 %address) {
  %pointer = inttoptr i64 %address to ptr
  %byte = load i8, ptr %pointer, align 1
  %value = zext i8 %byte to i64
  ret i64 %value
}

define internal zeroext i1 @__vita_host_entropy(ptr %bytes, i64 %length) {
  %address = ptrtoint ptr %bytes to i64
  %ready = call i1 @__vita_rt_host_services_fill_entropy(i64 %address, i64 %length)
  ret i1 %ready
}

define internal i32 @__vita_host_write_file(i32 %descriptor, ptr %bytes, i64 %length) {
  %address = ptrtoint ptr %bytes to i64
  %status = call i32 @__vita_rt_host_services_write_file(i32 %descriptor, i64 %address, i64 %length)
  ret i32 %status
}

define internal zeroext i1 @__vita_host_utf8(ptr %bytes, i64 %length) {
  %address = ptrtoint ptr %bytes to i64
  %valid = call i1 @__vita_rt_host_services_valid_utf8(i64 %address, i64 %length)
  ret i1 %valid
}


declare i32 @lstat(ptr, ptr)
declare i32 @fchmod(i32, i32)
declare i32 @chmod(ptr, i32)
declare i32 @unlink(ptr)
declare i32 @rename(ptr, ptr)

; Linux x86_64 SysV glibc struct stat is 144 bytes with st_mode at byte 24.
define internal i32 @__vita_raw_replacement_mode(i64 %address) {
entry:
  %stat = alloca [144 x i8], align 8
  %path = inttoptr i64 %address to ptr
  %status = call i32 @lstat(ptr %path, ptr %stat)
  %ok = icmp eq i32 %status, 0
  br i1 %ok, label %inspect, label %error
error:
  %errno = call i32 @__vita_raw_last_error()
  %negative = sub i32 0, %errno
  ret i32 %negative
inspect:
  %mode_address = getelementptr i8, ptr %stat, i64 24
  %mode = load i32, ptr %mode_address, align 4
  %kind = and i32 %mode, 61440
  %regular = icmp eq i32 %kind, 32768
  %permissions = and i32 %mode, 511
  %result = select i1 %regular, i32 %permissions, i32 -22
  ret i32 %result
}

define internal i32 @__vita_raw_set_mode(i32 %descriptor, i32 %mode) {
  %status = call i32 @fchmod(i32 %descriptor, i32 %mode)
  ret i32 %status
}

define internal void @__vita_raw_discard_file(i64 %address) {
  %path = inttoptr i64 %address to ptr
  call i32 @unlink(ptr %path)
  ret void
}

define internal i32 @__vita_raw_rename_file(i64 %source, i64 %target) {
  %from = inttoptr i64 %source to ptr
  %to = inttoptr i64 %target to ptr
  %status = call i32 @rename(ptr %from, ptr %to)
  ret i32 %status
}

declare ptr @realloc(ptr, i64)
declare i64 @strlen(ptr)
declare ptr @getcwd(ptr, i64)
declare ptr @realpath(ptr, ptr)
declare i32 @mkdir(ptr, i32)
declare i32 @open(ptr, i32, ...)
declare i64 @read(i32, ptr, i64)
declare ptr @mkdtemp(ptr)
declare i32 @rmdir(ptr)
declare i32 @flock(i32, i32)
declare ptr @getenv(ptr)
declare i32 @setenv(ptr, ptr, i32)
declare i32 @unsetenv(ptr)

define internal i64 @__vita_raw_reallocate(i64 %a0, i64 %a1) {
  %b0 = inttoptr i64 %a0 to ptr
  %value = call ptr @realloc(ptr %b0, i64 %a1)
  %converted = ptrtoint ptr %value to i64
  ret i64 %converted
}

define internal i64 @__vita_raw_cstr_length(i64 %a0) {
  %b0 = inttoptr i64 %a0 to ptr
  %value = call i64 @strlen(ptr %b0)
  ret i64 %value
}

define internal i64 @__vita_raw_current_directory() {
  %value = call ptr @getcwd(ptr null, i64 0)
  %converted = ptrtoint ptr %value to i64
  ret i64 %converted
}

@.vita.host_proc_exe_path = private constant [15 x i8] c"/proc/self/exe\00"
define internal i64 @__vita_raw_executable_path() {
  %value = call ptr @realpath(ptr @.vita.host_proc_exe_path, ptr null)
  %address = ptrtoint ptr %value to i64
  ret i64 %address
}

define internal i64 @__vita_raw_resolve_path(i64 %a0) {
  %b0 = inttoptr i64 %a0 to ptr
  %value = call ptr @realpath(ptr %b0, ptr null)
  %converted = ptrtoint ptr %value to i64
  ret i64 %converted
}

define internal i32 @__vita_raw_mkdir_os(i64 %a0) {
  %b0 = inttoptr i64 %a0 to ptr
  %value = call i32 @mkdir(ptr %b0, i32 511)
  ret i32 %value
}

define internal i32 @__vita_raw_open_file(i64 %a0, i32 %a1, i32 %a2) {
  %b0 = inttoptr i64 %a0 to ptr
  %value = call i32 (ptr, i32, ...) @open(ptr %b0, i32 %a1, i32 %a2)
  ret i32 %value
}

define internal i64 @__vita_raw_read_bytes(i32 %a0, i64 %a1, i64 %a2) {
  %b1 = inttoptr i64 %a1 to ptr
  %value = call i64 @read(i32 %a0, ptr %b1, i64 %a2)
  ret i64 %value
}

define internal i64 @__vita_raw_tempdir(i64 %a0) {
  %b0 = inttoptr i64 %a0 to ptr
  %value = call ptr @mkdtemp(ptr %b0)
  %converted = ptrtoint ptr %value to i64
  ret i64 %converted
}

define internal i32 @__vita_raw_private_directory(i64 %address) {
  %path = inttoptr i64 %address to ptr
  %status = call i32 @chmod(ptr %path, i32 448)
  ret i32 %status
}

define internal i32 @__vita_raw_rmdir_os(i64 %a0) {
  %b0 = inttoptr i64 %a0 to ptr
  %value = call i32 @rmdir(ptr %b0)
  ret i32 %value
}

define internal i32 @__vita_raw_unlink_os(i64 %a0) {
  %b0 = inttoptr i64 %a0 to ptr
  %value = call i32 @unlink(ptr %b0)
  ret i32 %value
}

define internal i32 @__vita_raw_lock_file(i32 %a0) {
  %value = call i32 @flock(i32 %a0, i32 2)
  ret i32 %value
}

define internal i64 @__vita_raw_get_env(i64 %a0) {
  %b0 = inttoptr i64 %a0 to ptr
  %value = call ptr @getenv(ptr %b0)
  %converted = ptrtoint ptr %value to i64
  ret i64 %converted
}

define internal i32 @__vita_raw_set_env(i64 %a0, i64 %a1) {
  %b0 = inttoptr i64 %a0 to ptr
  %b1 = inttoptr i64 %a1 to ptr
  %value = call i32 @setenv(ptr %b0, ptr %b1, i32 1)
  ret i32 %value
}

define internal i32 @__vita_raw_unset_env(i64 %a0) {
  %b0 = inttoptr i64 %a0 to ptr
  %value = call i32 @unsetenv(ptr %b0)
  ret i32 %value
}

define internal void @__vita_raw_exit_os(i64 %a0) {
  %b0 = trunc i64 %a0 to i32
  call void @exit(i32 %b0)
  ret void
}

@stderr = external global ptr
declare i64 @fwrite(ptr, i64, i64, ptr)

define internal void @__vita_raw_print_stderr(i64 %address, i64 %length) {
  %bytes = inttoptr i64 %address to ptr
  %stream = load ptr, ptr @stderr, align 8
  call i64 @fwrite(ptr %bytes, i64 1, i64 %length, ptr %stream)
  ret void
}

define internal i64 @__vita_raw_try_allocate(i64 %length) {
  %bytes = call ptr @malloc(i64 %length)
  %address = ptrtoint ptr %bytes to i64
  ret i64 %address
}

declare i32 @stat(ptr, ptr)
declare i32 @fstat(i32, ptr)
declare i32 @renameat2(i32, ptr, i32, ptr, i32)
declare i32 @access(ptr, i32)
declare i32 @dprintf(i32, ptr, ...)
declare i32 @snprintf(ptr, i64, ptr, ...)
declare ptr @strerror(i32)

@.vita.host_utf8_reason = private constant [14 x i8] c"invalid UTF-8\00"
@.vita.host_error_format = private constant [19 x i8] c"vita: %s '%s': %s\0A\00"
@.vita.host_fail_format = private constant [10 x i8] c"vita: %s\0A\00"
@.vita.host_number_format = private constant [4 x i8] c"%ld\00"

define internal i64 @__vita_raw_signed_word(i64 %value) {
  ret i64 %value
}

define internal void @__vita_raw_write_byte(i64 %address, i64 %value) {
  %pointer = inttoptr i64 %address to ptr
  %byte = trunc i64 %value to i8
  store i8 %byte, ptr %pointer, align 1
  ret void
}

define internal i64 @__vita_raw_reply(i64 %address, i64 %length, i64 %output) {
  %out = inttoptr i64 %output to ptr
  store i64 %length, ptr %out, align 8
  ret i64 %address
}

@__vita_std_lock_directory.locked = internal global i1 false

define internal void @__vita_raw_retain_buffer(i64 %address) {
  %pointer = inttoptr i64 %address to ptr
  store ptr %pointer, ptr @__vita_host_retained, align 8
  ret void
}

define internal i1 @__vita_raw_directory_locked() {
  %value = load i1, ptr @__vita_std_lock_directory.locked
  ret i1 %value
}

define internal void @__vita_raw_mark_directory_locked() {
  store i1 true, ptr @__vita_std_lock_directory.locked
  ret void
}

define internal i32 @__vita_raw_rename_noreplace(i64 %source, i64 %target) {
  %from = inttoptr i64 %source to ptr
  %to = inttoptr i64 %target to ptr
  %status = call i32 @renameat2(i32 -100, ptr %from, i32 -100, ptr %to, i32 1)
  ret i32 %status
}

define internal i1 @__vita_raw_executable_os(i64 %address) {
  %path = inttoptr i64 %address to ptr
  %status = call i32 @access(ptr %path, i32 1)
  %ok = icmp eq i32 %status, 0
  ret i1 %ok
}

define internal i64 @__vita_raw_arg_count() {
  %count = load i32, ptr @__vita_host_argc, align 4
  %wide = sext i32 %count to i64
  ret i64 %wide
}

define internal i64 @__vita_raw_arg_value(i64 %index) {
  %argv = load ptr, ptr @__vita_host_argv, align 8
  %slot = getelementptr ptr, ptr %argv, i64 %index
  %value = load ptr, ptr %slot, align 8
  %address = ptrtoint ptr %value to i64
  ret i64 %address
}

define internal i64 @__vita_raw_format_int(i64 %address, i64 %value) {
  %result = inttoptr i64 %address to ptr
  %used = call i32 (ptr, i64, ptr, ...) @snprintf(ptr %result, i64 32, ptr @.vita.host_number_format, i64 %value)
  %wide = sext i32 %used to i64
  ret i64 %wide
}

define internal i64 @__vita_raw_format_errno(i64 %address, i32 %error) {
  %wide = sext i32 %error to i64
  %length = call i64 @__vita_raw_format_int(i64 %address, i64 %wide)
  ret i64 %length
}

define internal void @__vita_raw_host_report(i64 %message, i64 %target, i32 %error) {
  call i32 @fflush(ptr null)
  %operation = inttoptr i64 %message to ptr
  %path = inttoptr i64 %target to ptr
  %os.reason = call ptr @strerror(i32 %error)
  %utf8 = icmp eq i32 %error, -1
  %reason = select i1 %utf8, ptr @.vita.host_utf8_reason, ptr %os.reason
  call i32 (i32, ptr, ...) @dprintf(i32 2, ptr @.vita.host_error_format, ptr %operation, ptr %path, ptr %reason)
  ret void
}

define internal void @__vita_raw_host_error(i64 %message, i64 %target, i32 %error) {
  call void @__vita_raw_host_report(i64 %message, i64 %target, i32 %error)
  call void @exit(i32 1)
  unreachable
}

define internal void @__vita_raw_host_fail(i64 %message) {
  call i32 @fflush(ptr null)
  %text = inttoptr i64 %message to ptr
  call i32 (i32, ptr, ...) @dprintf(i32 2, ptr @.vita.host_fail_format, ptr %text)
  call void @exit(i32 1)
  unreachable
}

define internal i32 @__vita_raw_stat_mode(i64 %address) {
  %metadata = alloca [144 x i8], align 8
  %path = inttoptr i64 %address to ptr
  %status = call i32 @stat(ptr %path, ptr %metadata)
  %result = call i32 @__vita_host_stat_mode(i32 %status, ptr %metadata)
  ret i32 %result
}

define internal i32 @__vita_raw_fstat_mode(i32 %descriptor) {
  %metadata = alloca [144 x i8], align 8
  %status = call i32 @fstat(i32 %descriptor, ptr %metadata)
  %result = call i32 @__vita_host_stat_mode(i32 %status, ptr %metadata)
  ret i32 %result
}

define internal i32 @__vita_host_stat_mode(i32 %status, ptr %metadata) {
entry:
  %ok = icmp eq i32 %status, 0
  br i1 %ok, label %inspect, label %error
error:
  %errno = call i32 @__vita_raw_last_error()
  %negative = sub i32 0, %errno
  ret i32 %negative
inspect:
  %address = getelementptr i8, ptr %metadata, i64 24
  %mode = load i32, ptr %address, align 4
  ret i32 %mode
}

; Binary replies reserve the standard owned-octet header in their allocation.
; Transfer the retained allocation into the managed descriptor without copying.
define internal i1 @__vita_host_take_binary(ptr %data) {
  %base = load ptr, ptr @__vita_host_retained, align 8
  %present = icmp ne ptr %base, null
  %expected = getelementptr i8, ptr %base, i64 8
  %matches = icmp eq ptr %expected, %data
  %valid = and i1 %present, %matches
  br i1 %valid, label %take, label %failure
take:
  store i64 1, ptr %base, align 8
  store ptr null, ptr @__vita_host_retained, align 8
  ret i1 true
failure:
  ret i1 false
}

define internal void @__vita_host_release() {
  %pointer = load ptr, ptr @__vita_host_retained, align 8
  call void @free(ptr %pointer)
  store ptr null, ptr @__vita_host_retained, align 8
  ret void
}


declare i32 @fsync(i32)
declare i64 @lseek(i32, i64, i32)
declare ptr @opendir(ptr)
declare ptr @readdir(ptr)
declare i32 @closedir(ptr)
declare i32 @pthread_mutex_lock(ptr)
declare i32 @pthread_mutex_unlock(ptr)

define internal i32 @__vita_raw_sync_file(i32 %fd) {
  %status = call i32 @fsync(i32 %fd)
  ret i32 %status
}

define internal i64 @__vita_raw_seek_file(i32 %fd, i64 %offset) {
  %position = call i64 @lseek(i32 %fd, i64 %offset, i32 0)
  ret i64 %position
}

define internal i64 @__vita_raw_open_directory(i64 %address) {
  %path = inttoptr i64 %address to ptr
  %directory = call ptr @opendir(ptr %path)
  %result = ptrtoint ptr %directory to i64
  ret i64 %result
}

define internal i64 @__vita_raw_next_directory_name(i64 %address) {
  %directory = inttoptr i64 %address to ptr
  %errno = call ptr @__errno_location()
  store i32 0, ptr %errno, align 4
  %entry = call ptr @readdir(ptr %directory)
  %eof = icmp eq ptr %entry, null
  ; d_name follows d_ino, d_off, d_reclen and d_type on x86-64 GNU/Linux.
  %name = getelementptr i8, ptr %entry, i64 19
  %pointer = select i1 %eof, ptr null, ptr %name
  %result = ptrtoint ptr %pointer to i64
  ret i64 %result
}

define internal i32 @__vita_raw_close_directory(i64 %address) {
  %directory = inttoptr i64 %address to ptr
  %result = call i32 @closedir(ptr %directory)
  ret i32 %result
}

; x86-64 glibc PTHREAD_MUTEX_INITIALIZER and file registry.
@__vita_file_mutex = internal global [5 x i64] zeroinitializer, align 8
@__vita_file_head = internal global ptr null
@__vita_file_token = internal global i64 0

define internal void @__vita_file_lock() {
  call i32 @pthread_mutex_lock(ptr @__vita_file_mutex)
  ret void
}

define internal void @__vita_file_unlock() {
  call i32 @pthread_mutex_unlock(ptr @__vita_file_mutex)
  ret void
}

define hidden ptr @__vita_file_swap(ptr %current) {
  %previous = load ptr, ptr @__vita_file_head, align 8
  store ptr %current, ptr @__vita_file_head, align 8
  ret ptr %previous
}

define hidden void @__vita_file_cleanup(ptr %head) {
  %address = ptrtoint ptr %head to i64
  call void @__vita_rt_host_services_file_cleanup(i64 %address)
  ret void
}

define internal i64 @__vita_raw_file_registry() {
  ret i64 ptrtoint (ptr @__vita_file_head to i64)
}

define internal i64 @__vita_raw_file_load(i64 %address) {
  %pointer = inttoptr i64 %address to ptr
  %value = load i64, ptr %pointer, align 8
  ret i64 %value
}

define internal void @__vita_raw_file_store(i64 %address, i64 %value) {
  %pointer = inttoptr i64 %address to ptr
  store i64 %value, ptr %pointer, align 8
  ret void
}

define internal i32 @__vita_raw_file_descriptor(i64 %value) {
  %descriptor = trunc i64 %value to i32
  ret i32 %descriptor
}

define internal i64 @__vita_raw_file_unsigned(i32 %descriptor) {
  %value = zext i32 %descriptor to i64
  ret i64 %value
}

define internal i64 @__vita_raw_file_next_handle() {
  %last = load i64, ptr @__vita_file_token, align 8
  %exhausted = icmp eq i64 %last, 9223372036854775807
  br i1 %exhausted, label %overflow, label %increment
increment:
  %next = add i64 %last, 1
  store i64 %next, ptr @__vita_file_token, align 8
  ret i64 %next
overflow:
  ret i64 0
}
