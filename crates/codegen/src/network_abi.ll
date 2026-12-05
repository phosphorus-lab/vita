; x86-64 GNU/Linux POSIX socket type adaptation. Socket policy lives in Vita.
declare ptr @__errno_location()
declare i64 @strlen(ptr)
declare i32 @getaddrinfo(ptr, ptr, ptr, ptr)
declare void @freeaddrinfo(ptr)
declare i32 @getnameinfo(ptr, i32, ptr, i32, ptr, i32, i32)
declare i32 @socket(i32, i32, i32)
declare i32 @setsockopt(i32, i32, i32, ptr, i32)
declare i32 @bind(i32, ptr, i32)
declare i32 @connect(i32, ptr, i32)
declare i32 @listen(i32, i32)
declare i32 @accept4(i32, ptr, ptr, i32)
declare i32 @getsockname(i32, ptr, ptr)
declare i64 @send(i32, ptr, i64, i32)
declare i64 @sendto(i32, ptr, i64, i32, ptr, i32)
declare i64 @recv(i32, ptr, i64, i32)
declare i32 @close(i32)
declare i32 @poll(ptr, i64, i32)

@__vita_net_sockets = hidden global ptr null

define internal i64 @__vita_raw_net_registry() {
  %address = ptrtoint ptr @__vita_net_sockets to i64
  ret i64 %address
}

define hidden ptr @__vita_net_swap(ptr %current) {
  %previous = load ptr, ptr @__vita_net_sockets
  store ptr %current, ptr @__vita_net_sockets
  ret ptr %previous
}

define hidden void @__vita_net_cleanup(ptr %current) {
  %address = ptrtoint ptr %current to i64
  call void @__vita_rt_network_cleanup(i64 %address)
  ret void
}

define internal void @__vita_raw_net_retain(i64 %address) {
  %pointer = inttoptr i64 %address to ptr
  store ptr %pointer, ptr @__vita_host_retained
  ret void
}

define internal i1 @__vita_raw_net_entropy(i64 %address) {
  %pointer = inttoptr i64 %address to ptr
  %ok = call zeroext i1 @__vita_host_entropy(ptr %pointer, i64 8)
  ret i1 %ok
}

define internal i64 @__vita_raw_net_strlen(i64 %address) {
  %pointer = inttoptr i64 %address to ptr
  %length = call i64 @strlen(ptr %pointer)
  ret i64 %length
}

define internal i64 @__vita_raw_net_byte(i64 %address) {
  %pointer = inttoptr i64 %address to ptr
  %byte = load i8, ptr %pointer, align 1
  %value = zext i8 %byte to i64
  ret i64 %value
}

define internal void @__vita_raw_net_store_byte(i64 %address, i64 %value) {
  %pointer = inttoptr i64 %address to ptr
  %byte = trunc i64 %value to i8
  store i8 %byte, ptr %pointer, align 1
  ret void
}

define internal i64 @__vita_raw_net_load_int(i64 %address) {
  %pointer = inttoptr i64 %address to ptr
  %word = load i32, ptr %pointer, align 4
  %value = zext i32 %word to i64
  ret i64 %value
}

define internal i64 @__vita_raw_net_signed(i64 %word) {
  ret i64 %word
}

define internal i64 @__vita_raw_net_unsigned(i64 %word) {
  ret i64 %word
}

define internal i64 @__vita_raw_net_errno() {
  %pointer = call ptr @__errno_location()
  %error = load i32, ptr %pointer, align 4
  %value = sext i32 %error to i64
  ret i64 %value
}

define internal i64 @__vita_raw_net_getaddrinfo(i64 %host, i64 %service, i64 %type, i64 %flags) {
  %hints = alloca { i32, i32, i32, i32, i32, ptr, ptr, ptr }, align 8
  store { i32, i32, i32, i32, i32, ptr, ptr, ptr } zeroinitializer, ptr %hints, align 8
  %flag.bits = trunc i64 %flags to i32
  store i32 %flag.bits, ptr %hints, align 4
  %type.slot = getelementptr i8, ptr %hints, i64 8
  %type.bits = trunc i64 %type to i32
  store i32 %type.bits, ptr %type.slot, align 4
  %result = alloca ptr, align 8
  store ptr null, ptr %result, align 8
  %name = inttoptr i64 %host to ptr
  %port = inttoptr i64 %service to ptr
  %status = call i32 @getaddrinfo(ptr %name, ptr %port, ptr %hints, ptr %result)
  %ok = icmp eq i32 %status, 0
  %addresses = load ptr, ptr %result, align 8
  %candidate = ptrtoint ptr %addresses to i64
  %value = select i1 %ok, i64 %candidate, i64 0
  ret i64 %value
}

define internal void @__vita_raw_net_freeaddrinfo(i64 %address) {
  %pointer = inttoptr i64 %address to ptr
  call void @freeaddrinfo(ptr %pointer)
  ret void
}

define internal i1 @__vita_raw_net_nameinfo(i64 %address, i64 %length, i64 %output) {
  %addr = inttoptr i64 %address to ptr
  %size = trunc i64 %length to i32
  %out = inttoptr i64 %output to ptr
  %status = call i32 @getnameinfo(ptr %addr, i32 %size, ptr %out, i32 1025, ptr null, i32 0, i32 1)
  %ok = icmp eq i32 %status, 0
  ret i1 %ok
}

define internal i64 @__vita_raw_net_socket(i64 %family, i64 %type, i64 %protocol) {
  %fam = trunc i64 %family to i32
  %typ = trunc i64 %type to i32
  %proto = trunc i64 %protocol to i32
  %fd = call i32 @socket(i32 %fam, i32 %typ, i32 %proto)
  %value = sext i32 %fd to i64
  ret i64 %value
}

define internal void @__vita_raw_net_reuse(i64 %descriptor) {
  %fd = trunc i64 %descriptor to i32
  %enable = alloca i32, align 4
  store i32 1, ptr %enable, align 4
  call i32 @setsockopt(i32 %fd, i32 1, i32 2, ptr %enable, i32 4)
  ret void
}

define internal i64 @__vita_raw_net_listen(i64 %descriptor, i64 %backlog) {
  %fd = trunc i64 %descriptor to i32
  %queue = trunc i64 %backlog to i32
  %status = call i32 @listen(i32 %fd, i32 %queue)
  %value = sext i32 %status to i64
  ret i64 %value
}

define internal i64 @__vita_raw_net_accept(i64 %descriptor, i64 %flags) {
  %fd = trunc i64 %descriptor to i32
  %mode = trunc i64 %flags to i32
  %status = call i32 @accept4(i32 %fd, ptr null, ptr null, i32 %mode)
  %value = sext i32 %status to i64
  ret i64 %value
}

define internal i1 @__vita_raw_net_getsockname(i64 %descriptor, i64 %output) {
  %fd = trunc i64 %descriptor to i32
  %address = inttoptr i64 %output to ptr
  %length = alloca i32, align 4
  store i32 128, ptr %length, align 4
  %status = call i32 @getsockname(i32 %fd, ptr %address, ptr %length)
  %ok = icmp eq i32 %status, 0
  ret i1 %ok
}

define internal void @__vita_raw_net_poll_setup(i64 %array, i64 %index, i64 %descriptor, i64 %interest) {
  %base = inttoptr i64 %array to ptr
  %slot = getelementptr { i32, i16, i16 }, ptr %base, i64 %index
  %fd = trunc i64 %descriptor to i32
  store i32 %fd, ptr %slot, align 4
  %requested = getelementptr { i32, i16, i16 }, ptr %slot, i32 0, i32 1
  %events = trunc i64 %interest to i16
  store i16 %events, ptr %requested, align 2
  %returned = getelementptr { i32, i16, i16 }, ptr %slot, i32 0, i32 2
  store i16 0, ptr %returned, align 2
  ret void
}

define internal i64 @__vita_raw_net_poll_descriptor(i64 %array, i64 %index) {
  %base = inttoptr i64 %array to ptr
  %slot = getelementptr { i32, i16, i16 }, ptr %base, i64 %index
  %fd = load i32, ptr %slot, align 4
  %value = sext i32 %fd to i64
  ret i64 %value
}

define internal i64 @__vita_raw_net_poll_events(i64 %array, i64 %index) {
  %base = inttoptr i64 %array to ptr
  %slot = getelementptr { i32, i16, i16 }, ptr %base, i64 %index
  %returned = getelementptr { i32, i16, i16 }, ptr %slot, i32 0, i32 2
  %flags = load i16, ptr %returned, align 2
  %value = zext i16 %flags to i64
  ret i64 %value
}

define internal i64 @__vita_raw_net_poll_wait(i64 %array, i64 %count, i64 %timeout_ms) {
  %base = inttoptr i64 %array to ptr
  %timeout = trunc i64 %timeout_ms to i32
  %status = call i32 @poll(ptr %base, i64 %count, i32 %timeout)
  %result = sext i32 %status to i64
  ret i64 %result
}

define internal i64 @__vita_raw_net_close_fd(i64 %descriptor) {
  %fd = trunc i64 %descriptor to i32
  %status = call i32 @close(i32 %fd)
  %value = sext i32 %status to i64
  ret i64 %value
}

define internal i64 @__vita_raw_net_sendto(i64 %descriptor, i64 %address, i64 %size, i64 %flags, i64 %destination, i64 %length) {
  %fd = trunc i64 %descriptor to i32
  %buffer = inttoptr i64 %address to ptr
  %mode = trunc i64 %flags to i32
  %dest = inttoptr i64 %destination to ptr
  %len = trunc i64 %length to i32
  %result = call i64 @sendto(i32 %fd, ptr %buffer, i64 %size, i32 %mode, ptr %dest, i32 %len)
  ret i64 %result
}
