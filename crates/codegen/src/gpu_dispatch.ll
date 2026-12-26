; Hosted driver adapter for embedded GPU images. The compiler has verified
; every buffer width and range, and the caller only commits a true result.
; Device handles and transfer calls retain the CUDA integer / HIP pointer ABI.
declare ptr @dlopen(ptr, i32)
declare ptr @dlsym(ptr, ptr)
declare i32 @dlclose(ptr)

define internal ptr @__vita_gpu_open(i1 %amd) {
entry:
  br i1 %amd, label %hip7, label %cuda
cuda:
  %cuda.lib = call ptr @dlopen(ptr @.vita.gpu.name.0, i32 2)
  ret ptr %cuda.lib
hip7:
  %lib7 = call ptr @dlopen(ptr @.vita.gpu.name.1, i32 2)
  %missing7 = icmp eq ptr %lib7, null
  br i1 %missing7, label %hip6, label %found7
found7:
  ret ptr %lib7
hip6:
  %lib6 = call ptr @dlopen(ptr @.vita.gpu.name.2, i32 2)
  %missing6 = icmp eq ptr %lib6, null
  br i1 %missing6, label %hip5, label %found6
found6:
  ret ptr %lib6
hip5:
  %lib5 = call ptr @dlopen(ptr @.vita.gpu.name.3, i32 2)
  %missing5 = icmp eq ptr %lib5, null
  br i1 %missing5, label %hip, label %found5
found5:
  ret ptr %lib5
hip:
  %hip.lib = call ptr @dlopen(ptr @.vita.gpu.name.4, i32 2)
  ret ptr %hip.lib
}

define internal i1 @__vita_gpu_resolve(ptr %library, ptr %names, ptr %functions) {
entry:
  br label %loop
loop:
  %index = phi i64 [0, %entry], [%next, %store]
  %name.slot = getelementptr ptr, ptr %names, i64 %index
  %name = load ptr, ptr %name.slot
  %function = call ptr @dlsym(ptr %library, ptr %name)
  %found = icmp ne ptr %function, null
  br i1 %found, label %store, label %missing
store:
  %slot = getelementptr ptr, ptr %functions, i64 %index
  store ptr %function, ptr %slot
  %next = add i64 %index, 1
  %more = icmp ult i64 %next, 13
  br i1 %more, label %loop, label %done
missing:
  ret i1 false
done:
  ret i1 true
}

; Reject exceptional input and output bit patterns for automatic dispatch.
; In particular, the CPU and a device need not choose identical NaN payloads.
define internal i1 @__vita_gpu_finite(ptr %data, i64 %count, i64 %width) {
entry:
  %wide = icmp eq i64 %width, 8
  br label %loop
loop:
  %index = phi i64 [0, %entry], [%next, %test]
  %more = icmp ult i64 %index, %count
  br i1 %more, label %check, label %done
check:
  br i1 %wide, label %f64, label %f32
f64:
  %address64 = getelementptr i64, ptr %data, i64 %index
  %bits64 = load i64, ptr %address64, align 1
  %exponent64 = and i64 %bits64, 9218868437227405312
  %finite64 = icmp ne i64 %exponent64, 9218868437227405312
  br label %test
f32:
  %address32 = getelementptr i32, ptr %data, i64 %index
  %bits32 = load i32, ptr %address32, align 1
  %exponent32 = and i32 %bits32, 2139095040
  %finite32 = icmp ne i32 %exponent32, 2139095040
  br label %test
test:
  %finite = phi i1 [%finite64, %f64], [%finite32, %f32]
  %next = add i64 %index, 1
  br i1 %finite, label %loop, label %exceptional
exceptional:
  ret i1 false
done:
  ret i1 true
}

; Layout of staging is one output buffer followed by each input buffer.
; All buffers contain count elements of the same width, 4 or 8 bytes.
define internal i1 @__vita_gpu_dispatch(i1 %amd, ptr %image, i64 %count, i64 %width, i64 %inputs, ptr %staging) {
entry:
  %bytes = mul i64 %count, %width
  %first.input = getelementptr i8, ptr %staging, i64 %bytes
  %elements = mul i64 %inputs, %count
  %finite = call i1 @__vita_gpu_finite(ptr %first.input, i64 %elements, i64 %width)
  br i1 %finite, label %open, label %unavailable
open:
  %library = call ptr @__vita_gpu_open(i1 %amd)
  %available = icmp ne ptr %library, null
  br i1 %available, label %resolve, label %unavailable
resolve:
  %functions = alloca [13 x ptr]
  %names = select i1 %amd, ptr @.vita.gpu.hip.symbols, ptr @.vita.gpu.cuda.symbols
  %resolved = call i1 @__vita_gpu_resolve(ptr %library, ptr %names, ptr %functions)
  br i1 %resolved, label %initialize, label %close.failed
initialize:
  %init.slot = getelementptr [13 x ptr], ptr %functions, i32 0, i32 0
  %init = load ptr, ptr %init.slot
  %device.slot = getelementptr [13 x ptr], ptr %functions, i32 0, i32 1
  %device = load ptr, ptr %device.slot
  %context.slot = getelementptr [13 x ptr], ptr %functions, i32 0, i32 2
  %create = load ptr, ptr %context.slot
  %destroy.slot = getelementptr [13 x ptr], ptr %functions, i32 0, i32 3
  %destroy = load ptr, ptr %destroy.slot
  %module.slot = getelementptr [13 x ptr], ptr %functions, i32 0, i32 4
  %load = load ptr, ptr %module.slot
  %unload.slot = getelementptr [13 x ptr], ptr %functions, i32 0, i32 5
  %unload = load ptr, ptr %unload.slot
  %kernel.slot = getelementptr [13 x ptr], ptr %functions, i32 0, i32 6
  %lookup = load ptr, ptr %kernel.slot
  %alloc.slot = getelementptr [13 x ptr], ptr %functions, i32 0, i32 7
  %allocate = load ptr, ptr %alloc.slot
  %free.slot = getelementptr [13 x ptr], ptr %functions, i32 0, i32 8
  %release = load ptr, ptr %free.slot
  %upload.slot = getelementptr [13 x ptr], ptr %functions, i32 0, i32 9
  %upload = load ptr, ptr %upload.slot
  %download.slot = getelementptr [13 x ptr], ptr %functions, i32 0, i32 10
  %download = load ptr, ptr %download.slot
  %launch.slot = getelementptr [13 x ptr], ptr %functions, i32 0, i32 11
  %launch = load ptr, ptr %launch.slot
  %sync.slot = getelementptr [13 x ptr], ptr %functions, i32 0, i32 12
  %sync = load ptr, ptr %sync.slot
  %context = alloca ptr
  store ptr null, ptr %context
  %context.scratch = alloca ptr
  store ptr null, ptr %context.scratch
  %module = alloca ptr
  store ptr null, ptr %module
  %module.scratch = alloca ptr
  store ptr null, ptr %module.scratch
  %kernel = alloca ptr
  store ptr null, ptr %kernel
  %ordinal = alloca i32
  store i32 0, ptr %ordinal
  %selected.hip = alloca i1
  store i1 false, ptr %selected.hip
  %success = alloca i1
  store i1 false, ptr %success
  %pending = alloca i1
  store i1 false, ptr %pending
  %allocated = alloca i64
  store i64 0, ptr %allocated
  %total = add i64 %inputs, 1
  %addresses = alloca i64, i64 %total
  %pointers = alloca ptr, i64 %total
  %argument.count = add i64 %total, 1
  %arguments = alloca ptr, i64 %argument.count
  %count.slot = alloca i64
  store i64 %count, ptr %count.slot
  %count.argument = getelementptr ptr, ptr %arguments, i64 1
  store ptr %count.slot, ptr %count.argument
  %init.status = call i32 %init(i32 0)
  %initialized = icmp eq i32 %init.status, 0
  br i1 %initialized, label %choose, label %cleanup
choose:
  br i1 %amd, label %hip.previous, label %cuda.device
hip.previous:
  %previous.status = call i32 %create(ptr %ordinal)
  %has.previous = icmp eq i32 %previous.status, 0
  br i1 %has.previous, label %hip.device, label %cleanup
hip.device:
  %hip.status = call i32 %device(i32 0)
  %hip.ready = icmp eq i32 %hip.status, 0
  br i1 %hip.ready, label %hip.selected, label %cleanup
hip.selected:
  store i1 true, ptr %selected.hip
  br label %load.module
cuda.device:
  %device.status = call i32 %device(ptr %ordinal, i32 0)
  %device.ready = icmp eq i32 %device.status, 0
  br i1 %device.ready, label %cuda.create, label %cleanup
cuda.create:
  %number = load i32, ptr %ordinal
  %context.status = call i32 %create(ptr %context.scratch, i32 0, i32 %number)
  %context.ready = icmp eq i32 %context.status, 0
  %context.value = load ptr, ptr %context.scratch
  %context.nonnull = icmp ne ptr %context.value, null
  %context.valid = and i1 %context.ready, %context.nonnull
  br i1 %context.valid, label %cuda.selected, label %cleanup
cuda.selected:
  store ptr %context.value, ptr %context
  br label %load.module
load.module:
  %module.status = call i32 %load(ptr %module.scratch, ptr %image)
  %module.ready = icmp eq i32 %module.status, 0
  %module.value = load ptr, ptr %module.scratch
  %module.nonnull = icmp ne ptr %module.value, null
  %module.valid = and i1 %module.ready, %module.nonnull
  br i1 %module.valid, label %get.kernel, label %cleanup
get.kernel:
  store ptr %module.value, ptr %module
  %kernel.status = call i32 %lookup(ptr %kernel, ptr %module.value, ptr @.vita.gpu.name.5)
  %kernel.ready = icmp eq i32 %kernel.status, 0
  %kernel.value = load ptr, ptr %kernel
  %kernel.nonnull = icmp ne ptr %kernel.value, null
  %kernel.valid = and i1 %kernel.ready, %kernel.nonnull
  br i1 %kernel.valid, label %allocate.loop, label %cleanup
allocate.loop:
  %index = load i64, ptr %allocated
  %more = icmp ult i64 %index, %total
  br i1 %more, label %allocate.one, label %launch.kernel
allocate.one:
  %address.slot = getelementptr i64, ptr %addresses, i64 %index
  %pointer.slot = getelementptr ptr, ptr %pointers, i64 %index
  store i64 0, ptr %address.slot
  store ptr null, ptr %pointer.slot
  br i1 %amd, label %hip.allocate, label %cuda.allocate
hip.allocate:
  %hip.alloc.status = call i32 %allocate(ptr %pointer.slot, i64 %bytes)
  %hip.pointer = load ptr, ptr %pointer.slot
  %hip.address = ptrtoint ptr %hip.pointer to i64
  store i64 %hip.address, ptr %address.slot
  br label %allocation.status
cuda.allocate:
  %cuda.alloc.status = call i32 %allocate(ptr %address.slot, i64 %bytes)
  br label %allocation.status
allocation.status:
  %alloc.status = phi i32 [%hip.alloc.status, %hip.allocate], [%cuda.alloc.status, %cuda.allocate]
  %alloc.ok = icmp eq i32 %alloc.status, 0
  %address = load i64, ptr %address.slot
  %nonnull = icmp ne i64 %address, 0
  %alloc.ready = and i1 %alloc.ok, %nonnull
  br i1 %alloc.ready, label %argument, label %cleanup
argument:
  %next = add i64 %index, 1
  store i64 %next, ptr %allocated
  %output = icmp eq i64 %index, 0
  %argument.index = select i1 %output, i64 0, i64 %next
  %argument.slot = getelementptr ptr, ptr %arguments, i64 %argument.index
  %argument.address = select i1 %amd, ptr %pointer.slot, ptr %address.slot
  store ptr %argument.address, ptr %argument.slot
  br i1 %output, label %allocate.loop, label %upload.input
upload.input:
  %input.offset = mul i64 %index, %bytes
  %host.input = getelementptr i8, ptr %staging, i64 %input.offset
  br i1 %amd, label %hip.upload, label %cuda.upload
hip.upload:
  %hip.input = load ptr, ptr %pointer.slot
  %hip.copy.status = call i32 %upload(ptr %hip.input, ptr %host.input, i64 %bytes, i32 1)
  br label %upload.status
cuda.upload:
  %cuda.copy.status = call i32 %upload(i64 %address, ptr %host.input, i64 %bytes)
  br label %upload.status
upload.status:
  %copy.status = phi i32 [%hip.copy.status, %hip.upload], [%cuda.copy.status, %cuda.upload]
  %copy.ok = icmp eq i32 %copy.status, 0
  br i1 %copy.ok, label %allocate.loop, label %cleanup
launch.kernel:
  ; Treat the call as potentially active even when a driver reports an error.
  ; Cleanup attempts synchronization before freeing its buffers.
  store i1 true, ptr %pending
  ; The guarded caller permits at most UINT32_MAX one-dimensional blocks.
  %rounded = add i64 %count, 255
  %blocks64 = udiv i64 %rounded, 256
  %blocks = trunc i64 %blocks64 to i32
  %launch.status = call i32 %launch(ptr %kernel.value, i32 %blocks, i32 1, i32 1, i32 256, i32 1, i32 1, i32 0, ptr null, ptr %arguments, ptr null)
  %launched = icmp eq i32 %launch.status, 0
  br i1 %launched, label %synchronize, label %cleanup
synchronize:
  %sync.status = call i32 %sync()
  %synced = icmp eq i32 %sync.status, 0
  br i1 %synced, label %download.output, label %cleanup
download.output:
  store i1 false, ptr %pending
  br i1 %amd, label %hip.download, label %cuda.download
hip.download:
  %hip.output = load ptr, ptr %pointers
  %hip.download.status = call i32 %download(ptr %staging, ptr %hip.output, i64 %bytes, i32 2)
  br label %download.status
cuda.download:
  %cuda.output = load i64, ptr %addresses
  %cuda.download.status = call i32 %download(ptr %staging, i64 %cuda.output, i64 %bytes)
  br label %download.status
download.status:
  %download.code = phi i32 [%hip.download.status, %hip.download], [%cuda.download.status, %cuda.download]
  %downloaded = icmp eq i32 %download.code, 0
  br i1 %downloaded, label %validate.output, label %cleanup
validate.output:
  %output.finite = call i1 @__vita_gpu_finite(ptr %staging, i64 %count, i64 %width)
  store i1 %output.finite, ptr %success
  br label %cleanup
cleanup:
  %active = load i1, ptr %pending
  br i1 %active, label %retry.sync, label %free.loop
retry.sync:
  call i32 %sync()
  store i1 false, ptr %success
  br label %free.loop
free.loop:
  %remaining = load i64, ptr %allocated
  %empty = icmp eq i64 %remaining, 0
  br i1 %empty, label %unload.module, label %free.one
free.one:
  %last = sub i64 %remaining, 1
  store i64 %last, ptr %allocated
  br i1 %amd, label %hip.free, label %cuda.free
hip.free:
  %hip.free.slot = getelementptr ptr, ptr %pointers, i64 %last
  %hip.free.pointer = load ptr, ptr %hip.free.slot
  %hip.free.status = call i32 %release(ptr %hip.free.pointer)
  br label %free.status
cuda.free:
  %cuda.free.slot = getelementptr i64, ptr %addresses, i64 %last
  %cuda.free.address = load i64, ptr %cuda.free.slot
  %cuda.free.status = call i32 %release(i64 %cuda.free.address)
  br label %free.status
free.status:
  %free.code = phi i32 [%hip.free.status, %hip.free], [%cuda.free.status, %cuda.free]
  %freed = icmp eq i32 %free.code, 0
  %prior.free = load i1, ptr %success
  %after.free = and i1 %prior.free, %freed
  store i1 %after.free, ptr %success
  br label %free.loop
unload.module:
  %loaded.module = load ptr, ptr %module
  %has.module = icmp ne ptr %loaded.module, null
  br i1 %has.module, label %unload.one, label %end.context
unload.one:
  %unload.code = call i32 %unload(ptr %loaded.module)
  %unloaded = icmp eq i32 %unload.code, 0
  %prior.unload = load i1, ptr %success
  %after.unload = and i1 %prior.unload, %unloaded
  store i1 %after.unload, ptr %success
  br label %end.context
end.context:
  br i1 %amd, label %hip.restore.check, label %cuda.destroy.check
hip.restore.check:
  %hip.selected.flag = load i1, ptr %selected.hip
  br i1 %hip.selected.flag, label %hip.restore, label %close
hip.restore:
  %previous.device = load i32, ptr %ordinal
  %hip.restore.status = call i32 %destroy(i32 %previous.device)
  br label %context.status.done
cuda.destroy.check:
  %created.context = load ptr, ptr %context
  %has.context = icmp ne ptr %created.context, null
  br i1 %has.context, label %cuda.destroy, label %close
cuda.destroy:
  %cuda.destroy.status = call i32 %destroy(ptr %created.context)
  br label %context.status.done
context.status.done:
  %destroy.code = phi i32 [%hip.restore.status, %hip.restore], [%cuda.destroy.status, %cuda.destroy]
  %destroyed = icmp eq i32 %destroy.code, 0
  %prior.destroy = load i1, ptr %success
  %after.destroy = and i1 %prior.destroy, %destroyed
  store i1 %after.destroy, ptr %success
  br label %close
close:
  %close.status = call i32 @dlclose(ptr %library)
  %closed = icmp eq i32 %close.status, 0
  %prior.close = load i1, ptr %success
  %result = and i1 %prior.close, %closed
  ret i1 %result
close.failed:
  call i32 @dlclose(ptr %library)
  ret i1 false
unavailable:
  ret i1 false
}
