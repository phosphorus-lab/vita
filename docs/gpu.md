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

The GPU paths currently produce loadable device artifacts. The Vita host runtime does not dispatch them automatically. There is no device-memory management, synchronization language API, integrated execution or automatic offload yet. GPU execution also requires a compatible CUDA or ROCm driver and hardware.
