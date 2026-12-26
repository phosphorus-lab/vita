# GPU kernels (experimental)

Vita can compile independent floating-point elementwise operations and shaped tensor kernels to NVIDIA PTX and AMDGPU HSA code objects. Elementwise worker code is generated from Checked IR through the same scalar ABI and local promotion used by native CPU builds. Shaped tensor kernels are generated from validated dimensions and scalar formats. Explicit and automatic launches stage device buffers separately from Vita's shared managed values.

Use a declarations-only `.vita` file with a scalar function, for example [gpu_affine.vita](../examples/gpu_affine.vita).

```vita
fn affine(a: f32, b: f32) -> f32 {
    a * b + 1.0
}
```

```sh
vitac gpu examples/gpu_affine.vita affine nvidia sm_80 affine.ptx
vitac gpu examples/gpu_affine.vita affine amd gfx1100 affine.hsaco
vitac gpu examples/gpu_affine.vita affine amd gfx1100 affine.ll --emit-llvm
```

Use an architecture supported by your GPU and LLVM. Artifact emission requires Linux and LLVM `llc` with the appropriate target enabled. AMD also requires `ld.lld`. The `--emit-llvm` option produces inspectable target-specific LLVM IR without those tools. Except for LLVM's own instruction selection, floating-point arithmetic keeps source operation order, disables contraction of separate floating operations, uses no fast-math flags and requests IEEE denormal behavior.

## Run from the command line

The optional `gpu-run` command compiles the selected worker, allocates GPU memory on device 0, copies one input buffer per parameter, launches `vita_kernel`, synchronizes, copies the result to the host, and releases the temporary resources. It loads the NVIDIA CUDA Driver or AMD HIP runtime library dynamically. The compiler itself has no CUDA or ROCm SDK build dependency.

Input and output files are sequences of little-endian IEEE floating-point values without headers. Each input takes the width of the corresponding Vita parameter, and all inputs must have the same element count. The result takes the width of the return type. For example, create two three-element `f32` buffers and run the example on the appropriate device:

```sh
python3 -c 'import struct; open("a.bin", "wb").write(struct.pack("<3f", 1, 2, 3)); open("b.bin", "wb").write(struct.pack("<3f", 4, 5, 6))'
vitac gpu-run examples/gpu_affine.vita affine nvidia sm_80 result.bin a.bin b.bin
# Alternatively, on an AMD GPU:
vitac gpu-run examples/gpu_affine.vita affine amd gfx1100 result.bin a.bin b.bin
python3 -c 'import struct; print(struct.unpack("<3f", open("result.bin", "rb").read()))'
```

The expected result is `(5.0, 11.0, 19.0)`. The launcher requires a 64-bit little-endian Linux host and an installed compatible GPU driver. Nonempty inputs require the same LLVM tools as ordinary GPU artifact emission. Empty inputs produce an empty output without accessing a device. Compiler and driver failures return diagnostics before publishing an output file. For repeated dispatches with buffers already resident on the device, applications can load the previously compiled artifact directly as described below.

## Tensor operations

`gpu-tensor` accepts row-major raw buffers, a declared shape and a scalar format. `matmul` multiplies an `m × k` matrix by a `k × n` matrix and returns `m × n` elements. `sum-rows` sums each of the `rows` rows with `columns` elements and returns one element per row. Use `rows=1` for a complete one-dimensional sum.

```sh
# Build a 2x3 by 3x2 product using little-endian f32 buffers.
python3 -c 'import struct; open("a.bin", "wb").write(struct.pack("<6f", 1, 2, 3, 4, 5, 6)); open("b.bin", "wb").write(struct.pack("<6f", 7, 8, 9, 10, 11, 12))'
vitac gpu-tensor matmul f32 nvidia sm_80 2,3,2 result.bin a.bin b.bin
python3 -c 'import struct; print(struct.unpack("<4f", open("result.bin", "rb").read()))'
# (58.0, 64.0, 139.0, 154.0)

# AMD row reduction and inspectable matrix-multiplication device artifacts.
vitac gpu-tensor sum-rows f32 amd gfx1100 2,3 sums.bin a.bin
vitac gpu-tensor matmul f16 nvidia sm_80 2,3,2 product.ptx --emit-device
vitac gpu-tensor matmul bf16 amd gfx1100 2,3,2 product.hsaco --emit-device
vitac gpu-tensor sum-rows f64 amd gfx1100 2,3 sums.ll --emit-llvm
```

The buffer widths are two bytes for binary16 `f16` and `bf16`, four for `f32`, and eight for `f64`. The binary files contain the appropriate IEEE bit patterns in little-endian order. Input sizes must match the specified shape exactly. Nonzero tensor operations use the same optional driver launcher as `gpu-run`; a zero output or empty reduction does not access a device. Shapes and byte sizes are checked before launch.

Each output element is computed independently, with its reduction traversed in increasing index order. Matrix products round the multiplication before adding the product to the accumulator. The 16-bit formats use the same binary64 arithmetic followed by rounding to their declared format as Vita's CPU backend. Device support for these formats depends on the LLVM target and driver. The tensor kernel ABI has the output pointer first, output element count second, and input buffer pointers in order. Its shapes are compiled into the artifact. It additionally guards the compiled output extent. This implementation is an ordered baseline, without tensor-core instructions, reassociation, or a tiled algorithm.

## Automatic offload of checked Vita loops

Use the experimental interpreter or native compiler option to automatically consider ordinary pointwise loops for GPU execution. No GPU-specific operations are required in the source loop.

```vita
$a = [2.0; 65536];
$b = [3.0; 65536];
$out = [0.0; 65536];
$i: usize = 0;
* i < a.len() {
    out[i] = a[i] * b[i] + 1.0;
    i += 1;
}
print(out[0]);
```

```sh
vitac run main.vita --experimental-auto-gpu nvidia:sm_80
# or
vitac run main.vita --experimental-auto-gpu amd:gfx1100

# Compile a hosted executable with embedded device kernels.
vitac build main.vita --experimental-auto-gpu nvidia:sm_80 -O2 -o main
./main
# Or build for the chosen AMD architecture.
vitac build main.vita --experimental-auto-gpu amd:gfx1100 -O2 -o main-amd
```

A replayable `gpu-pointwise/v1` certificate is derived from Checked IR and shared by the interpreter and native compiler. It accepts an ordinary unit-step `usize` while loop with one indexed float assignment or compound update and an ordinary increment. The destination and any array reads must use the current index. The value expression may contain finite literals, scalar captures, array reads, negation, addition, subtraction, and multiplication of `f32` or `f64`. Each input buffer is snapshotted before the launch. The result is staged separately and committed through the ordinary copy-on-write path only after the complete launch, readback, and driver cleanup succeed. This preserves shared binding and cell identities. In the interpreter, the induction value and fuel advance by the same amounts as the original checked loop. Its compiled worker artifacts are cached for the execution; after a driver/compiler failure, subsequent candidates remain on the CPU.

In a native build, the selected GPU architecture's device images are compiled during `vitac build` and embedded in the executable. A hosted LLVM driver adapter dynamically loads CUDA or HIP, transfers staged buffers, and invokes the in-memory kernel image. No CUDA or ROCm SDK is required to build the compiler or link the native executable, and the executable needs neither `vitac` nor the LLVM device tools at runtime. It uses the installed GPU driver when available. Native code replays the existing CPU lowering following a failed guard or dispatch. Shared write grants, unsupported expressions, short buffers, allocation failures in staging, exceptional floating-point values, insufficient interpreter fuel/stack space, and driver/tool failures all retain checked CPU execution. The cutoff is currently 65,536 iterations. Native build-time device compilation failures leave the CPU implementation available.

Automatic offload currently applies to these pointwise statement loops in interpreted programs and regular hosted native executables. The native option requires proofs enabled and does not yet apply to cross-target builds, split/incremental objects, LTO/PGO, or `-c`/`-S`. Use `emit-llvm --experimental-auto-gpu <target:arch>` to inspect the corresponding whole-program LLVM module; link it with the usual native libraries and `-ldl` if compiling that IR separately. Tensor shapes for the explicit tensor launcher are supplied separately rather than inferred from arbitrary nested Vita programs.

## Launch contract

Both artifacts export the entry `vita_kernel`. The host allocates the device memory, loads the module and launches the kernel through CUDA Driver API or HIP Module API. Each thread computes one output element using the matching index in every input buffer. The kernel checks its index against `count` before accessing memory.

Arguments are passed in this order:

| Argument | ABI |
|---|---|
| Output | Aligned global device pointer to `count` elements of the function's return type |
| Count | Unsigned 64-bit element count |
| Input 0 ... | Aligned global device pointers to `count` elements of each parameter type, in Vita source order |

Use one-dimensional blocks of 256 threads and an X grid dimension of `ceil(count / 256)` blocks. An empty input does not need a launch. NVIDIA supports other one-dimensional block widths too. AMD requires exactly 256. Grid and block Y and Z dimensions must be 1. The host must respect the device's launch size limits. Buffers must be disjoint, except that the output may be exactly aliased with an identically typed input buffer of the same length. Shifted overlap would introduce races.

For CUDA, after initializing a context, transferring inputs and allocating output, the driver calls for the example are:

```c
CUmodule module;
CUfunction kernel;
cuModuleLoad(&module, "affine.ptx");
cuModuleGetFunction(&kernel, module, "vita_kernel");
// out, a and b are CUdeviceptr values. count is a uint64_t.
void *arguments[] = { &out, &count, &a, &b };
cuLaunchKernel(kernel, blocks, 1, 1, 256, 1, 1, 0, 0, arguments, 0);
cuCtxSynchronize();
```

The comparable HIP calls are:

```c
hipModule_t module;
hipFunction_t kernel;
hipModuleLoad(&module, "affine.hsaco");
hipModuleGetFunction(&kernel, module, "vita_kernel");
// out, a and b are device pointers. count is a uint64_t.
void *arguments[] = { &out, &count, &a, &b };
hipModuleLaunchKernel(kernel, blocks, 1, 1, 256, 1, 1, 0, 0, arguments, 0);
hipDeviceSynchronize();
```

In an application, check every driver return code and release the loaded module and device allocations when they are no longer needed. These snippets illustrate the ABI and require a host program to supply the context, buffers, count and launch dimensions.

## Current subset

The selected function must have at least one parameter, with each parameter and the result being a scalar `f16`, `bf16`, `f32`, or `f64`. The backend accepts straight-line local initialization and updates, numeric literals, local reads, negation, addition, subtraction, multiplication and division after scalar ABI lowering. It rejects managed cells, externally observable shared mutation, indirect or direct function calls, control flow, integer arithmetic that requires overflow diagnostics, arrays inside the worker, and other runtime operations. Rejected functions still work through the ordinary compiler where supported by Vita.

The GPU paths currently produce loadable device artifacts, support explicit synchronous elementwise/tensor execution, and provide guarded automatic pointwise offload during interpreter and native execution. GPU device memory and synchronization are owned by the launcher. A general Vita language API for persistent device-resident values, asynchronous execution, and automatic recognition of tensor reductions in arbitrary nested source loops is future work. GPU execution requires a compatible CUDA or ROCm driver and hardware. Regression coverage includes LLVM verification, device artifact generation, native and interpreted mock-driver launches, cleanup, CPU fallback, and separate arithmetic/denormal-mode checks. These tests exercise the driver ABI with host-backed mocks; they do not establish execution or performance on physical GPU hardware.
