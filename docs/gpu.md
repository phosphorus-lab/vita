# GPU kernels (experimental)

Vita can compile independent floating-point elementwise operations to NVIDIA PTX and AMDGPU HSA code objects. Device code is generated from Checked IR through the same scalar ABI and local promotion used by native CPU builds. GPU code generation is explicit because Vita's shared, checked managed values require a different runtime than device-resident buffers.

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

Use an architecture supported by your GPU and LLVM. Artifact emission requires Linux and LLVM `llc` with the appropriate target enabled. AMD also requires `ld.lld`. The `--emit-llvm` option produces inspectable target-specific LLVM IR without those tools. Except for LLVM's own instruction selection, floating-point arithmetic keeps source operation order, uses no fast-math flags and requests IEEE denormal behavior.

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

The selected function must have at least one parameter, with each parameter and the result being a scalar `f32` or `f64`. The backend accepts straight-line local initialization and updates, numeric literals, local reads, negation, addition, subtraction, multiplication and division after scalar ABI lowering. It rejects managed cells, externally observable shared mutation, indirect or direct function calls, control flow, integer arithmetic that requires overflow diagnostics, arrays inside the worker, and other runtime operations. Rejected functions still work through the ordinary compiler where supported by Vita.

The GPU paths currently produce loadable device artifacts and support explicit, synchronous execution using `gpu-run`. GPU device memory and synchronization are owned by that launcher. A general Vita language API for device-resident values, persistent buffers, asynchronous execution, and automatic offload is future work. GPU execution requires a compatible CUDA or ROCm driver and hardware.
