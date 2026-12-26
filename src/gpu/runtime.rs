//! Synchronous driver launches of freshly compiled, checked GPU workers.
//!
//! The driver libraries are loaded only in `gpu-run`. The argument layout is
//! shared with `gpu::emit_kernel`, and no user-supplied device executable or
//! unchecked buffer dimensions enter this path.
use super::Target;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{NonNull, null_mut};

#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    fn dlclose(handle: *mut c_void) -> c_int;
    fn dlerror() -> *const c_char;
}

struct Library(NonNull<c_void>);

impl Library {
    fn open(names: &[&CStr]) -> Result<Self, String> {
        const RTLD_NOW: c_int = 2;
        let mut last_error = String::new();
        for name in names {
            // SAFETY: The caller opted into using the installed GPU driver.
            let handle = unsafe { dlopen(name.as_ptr(), RTLD_NOW) };
            if let Some(handle) = NonNull::new(handle) {
                return Ok(Self(handle));
            }
            last_error = loader_error();
        }
        Err(format!(
            "GPU driver library {} unavailable: {last_error}",
            names[0].to_string_lossy()
        ))
    }

    fn resolve(&self, name: &CStr) -> Result<NonNull<c_void>, String> {
        // SAFETY: The handle stays live for every symbol invocation.
        let address = unsafe {
            dlerror();
            dlsym(self.0.as_ptr(), name.as_ptr())
        };
        NonNull::new(address).ok_or_else(|| {
            format!(
                "GPU driver symbol {} unavailable: {}",
                name.to_string_lossy(),
                loader_error()
            )
        })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: This handle was obtained from dlopen and is closed once.
        unsafe {
            dlclose(self.0.as_ptr());
        }
    }
}

fn loader_error() -> String {
    // SAFETY: Copy the thread-local loader error before making another call.
    unsafe {
        let message = dlerror();
        if message.is_null() {
            "dynamic loader returned a null address".into()
        } else {
            CStr::from_ptr(message).to_string_lossy().into_owned()
        }
    }
}

// Each caller supplies the actual C function-pointer signature for the symbol.
macro_rules! symbol {
    ($library:expr, $name:expr, $ty:ty) => {{
        let address = $library.resolve($name)?;
        // SAFETY: These are the published CUDA Driver or HIP runtime ABI symbols.
        unsafe { std::mem::transmute::<*mut c_void, $ty>(address.as_ptr()) }
    }};
}

type Handle = *mut c_void;
type ModuleLoad = unsafe extern "C" fn(*mut Handle, *const c_char) -> c_int;
type ModuleUnload = unsafe extern "C" fn(Handle) -> c_int;
type ModuleGetFunction = unsafe extern "C" fn(*mut Handle, Handle, *const c_char) -> c_int;
type KernelLaunch = unsafe extern "C" fn(
    Handle,
    u32,
    u32,
    u32,
    u32,
    u32,
    u32,
    u32,
    Handle,
    *mut *mut c_void,
    *mut *mut c_void,
) -> c_int;
type Synchronize = unsafe extern "C" fn() -> c_int;

fn status(operation: &str, code: c_int) -> Result<(), String> {
    if code == 0 {
        Ok(())
    } else {
        let reason = match code {
            2 => " (device allocation failed)",
            100 => " (no compatible GPU device available)",
            101 => " (invalid GPU device)",
            209 => " (no compatible device executable)",
            _ => "",
        };
        Err(format!(
            "GPU driver call {operation} failed with status {code}{reason}"
        ))
    }
}

struct ModuleApi {
    load: ModuleLoad,
    unload: ModuleUnload,
    function: ModuleGetFunction,
    launch: KernelLaunch,
    synchronize: Synchronize,
}

impl ModuleApi {
    fn open(library: &Library, target: Target) -> Result<Self, String> {
        let (load, unload, function, launch, synchronize) = match target {
            Target::Nvidia => (
                c"cuModuleLoad",
                c"cuModuleUnload",
                c"cuModuleGetFunction",
                c"cuLaunchKernel",
                c"cuCtxSynchronize",
            ),
            Target::Amd => (
                c"hipModuleLoad",
                c"hipModuleUnload",
                c"hipModuleGetFunction",
                c"hipModuleLaunchKernel",
                c"hipDeviceSynchronize",
            ),
        };
        Ok(Self {
            load: symbol!(library, load, ModuleLoad),
            unload: symbol!(library, unload, ModuleUnload),
            function: symbol!(library, function, ModuleGetFunction),
            launch: symbol!(library, launch, KernelLaunch),
            synchronize: symbol!(library, synchronize, Synchronize),
        })
    }
}

trait Driver {
    // CUDA's CUdeviceptr is an integer address. HIP uses a C pointer. Preserve
    // the two ABI types, including the kernel argument storage.
    type DevicePtr: Copy;
    fn modules(&self) -> &ModuleApi;
    fn allocate(&self, bytes: usize) -> Result<Self::DevicePtr, String>;
    fn free(&self, pointer: Self::DevicePtr) -> Result<(), String>;
    fn upload(&self, pointer: Self::DevicePtr, source: &[u8]) -> Result<(), String>;
    fn download(&self, pointer: Self::DevicePtr, result: &mut [u8]) -> Result<(), String>;
}

type CudaInit = unsafe extern "C" fn(u32) -> c_int;
type CudaDevice = unsafe extern "C" fn(*mut c_int, c_int) -> c_int;
type CudaContextCreate = unsafe extern "C" fn(*mut Handle, u32, c_int) -> c_int;
type CudaContextDestroy = unsafe extern "C" fn(Handle) -> c_int;
type CudaAllocate = unsafe extern "C" fn(*mut u64, usize) -> c_int;
type CudaFree = unsafe extern "C" fn(u64) -> c_int;
type CudaUpload = unsafe extern "C" fn(u64, *const c_void, usize) -> c_int;
type CudaDownload = unsafe extern "C" fn(*mut c_void, u64, usize) -> c_int;

struct Cuda {
    _library: Library,
    modules: ModuleApi,
    context: Handle,
    destroy_context: CudaContextDestroy,
    allocate: CudaAllocate,
    free: CudaFree,
    upload: CudaUpload,
    download: CudaDownload,
}

impl Cuda {
    fn open(names: &[&CStr]) -> Result<Self, String> {
        let library = Library::open(names)?;
        let init = symbol!(library, c"cuInit", CudaInit);
        let get_device = symbol!(library, c"cuDeviceGet", CudaDevice);
        let create = symbol!(library, c"cuCtxCreate_v2", CudaContextCreate);
        // Resolve all required functions before creating a context.
        let mut driver = Self {
            modules: ModuleApi::open(&library, Target::Nvidia)?,
            context: null_mut(),
            destroy_context: symbol!(library, c"cuCtxDestroy_v2", CudaContextDestroy),
            allocate: symbol!(library, c"cuMemAlloc_v2", CudaAllocate),
            free: symbol!(library, c"cuMemFree_v2", CudaFree),
            upload: symbol!(library, c"cuMemcpyHtoD_v2", CudaUpload),
            download: symbol!(library, c"cuMemcpyDtoH_v2", CudaDownload),
            _library: library,
        };
        let mut device = 0;
        let mut context = null_mut();
        // SAFETY: These operations initialize the driver and create its own context.
        unsafe {
            status("cuInit", init(0))?;
            status("cuDeviceGet", get_device(&mut device, 0))?;
            status("cuCtxCreate_v2", create(&mut context, 0, device))?;
        }
        if context.is_null() {
            return Err("GPU driver returned a null CUDA context".into());
        }
        driver.context = context;
        Ok(driver)
    }

    fn close(&mut self) -> Result<(), String> {
        let context = std::mem::replace(&mut self.context, null_mut());
        if context.is_null() {
            return Ok(());
        }
        // SAFETY: This is the successfully created context and is destroyed once.
        status("cuCtxDestroy_v2", unsafe {
            (self.destroy_context)(context)
        })
    }
}

impl Drop for Cuda {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

impl Driver for Cuda {
    type DevicePtr = u64;
    fn modules(&self) -> &ModuleApi {
        &self.modules
    }
    fn allocate(&self, bytes: usize) -> Result<u64, String> {
        let mut pointer = 0;
        // SAFETY: The context is live and the output address is writable.
        status("cuMemAlloc_v2", unsafe {
            (self.allocate)(&mut pointer, bytes)
        })?;
        if pointer == 0 {
            return Err("GPU driver returned a null CUDA allocation".into());
        }
        Ok(pointer)
    }
    fn free(&self, pointer: u64) -> Result<(), String> {
        // SAFETY: The caller owns a CUDA allocation that has not been freed.
        status("cuMemFree_v2", unsafe { (self.free)(pointer) })
    }
    fn upload(&self, pointer: u64, source: &[u8]) -> Result<(), String> {
        // SAFETY: The allocation is at least source.len() bytes and the host slice is live.
        status("cuMemcpyHtoD_v2", unsafe {
            (self.upload)(pointer, source.as_ptr().cast(), source.len())
        })
    }
    fn download(&self, pointer: u64, result: &mut [u8]) -> Result<(), String> {
        // SAFETY: The allocation is at least result.len() bytes and the host slice is writable.
        status("cuMemcpyDtoH_v2", unsafe {
            (self.download)(result.as_mut_ptr().cast(), pointer, result.len())
        })
    }
}

type HipInit = unsafe extern "C" fn(u32) -> c_int;
type HipSetDevice = unsafe extern "C" fn(c_int) -> c_int;
type HipAllocate = unsafe extern "C" fn(*mut Handle, usize) -> c_int;
type HipFree = unsafe extern "C" fn(Handle) -> c_int;
type HipMemcpy = unsafe extern "C" fn(Handle, *const c_void, usize, c_int) -> c_int;

struct Hip {
    _library: Library,
    modules: ModuleApi,
    allocate: HipAllocate,
    free: HipFree,
    copy: HipMemcpy,
}

impl Hip {
    fn open(names: &[&CStr]) -> Result<Self, String> {
        let library = Library::open(names)?;
        let init = symbol!(library, c"hipInit", HipInit);
        let set_device = symbol!(library, c"hipSetDevice", HipSetDevice);
        let driver = Self {
            modules: ModuleApi::open(&library, Target::Amd)?,
            allocate: symbol!(library, c"hipMalloc", HipAllocate),
            free: symbol!(library, c"hipFree", HipFree),
            copy: symbol!(library, c"hipMemcpy", HipMemcpy),
            _library: library,
        };
        // SAFETY: Select the primary HIP device on this thread using the runtime ABI.
        unsafe {
            status("hipInit", init(0))?;
            status("hipSetDevice", set_device(0))?;
        }
        Ok(driver)
    }
}

impl Driver for Hip {
    type DevicePtr = Handle;
    fn modules(&self) -> &ModuleApi {
        &self.modules
    }
    fn allocate(&self, bytes: usize) -> Result<Handle, String> {
        let mut pointer = null_mut();
        // SAFETY: The HIP device is selected and the output address is writable.
        status("hipMalloc", unsafe { (self.allocate)(&mut pointer, bytes) })?;
        if pointer.is_null() {
            return Err("GPU driver returned a null HIP allocation".into());
        }
        Ok(pointer)
    }
    fn free(&self, pointer: Handle) -> Result<(), String> {
        // SAFETY: The caller owns an allocation that has not been freed.
        status("hipFree", unsafe { (self.free)(pointer) })
    }
    fn upload(&self, pointer: Handle, source: &[u8]) -> Result<(), String> {
        const HOST_TO_DEVICE: c_int = 1;
        // SAFETY: The destination is allocated for at least source.len() bytes.
        status("hipMemcpy (host to device)", unsafe {
            (self.copy)(
                pointer,
                source.as_ptr().cast(),
                source.len(),
                HOST_TO_DEVICE,
            )
        })
    }
    fn download(&self, pointer: Handle, result: &mut [u8]) -> Result<(), String> {
        const DEVICE_TO_HOST: c_int = 2;
        // SAFETY: The source is allocated for at least result.len() bytes.
        status("hipMemcpy (device to host)", unsafe {
            (self.copy)(
                result.as_mut_ptr().cast(),
                pointer,
                result.len(),
                DEVICE_TO_HOST,
            )
        })
    }
}

struct Resources<'a, D: Driver> {
    driver: &'a D,
    module: Handle,
    allocations: Vec<D::DevicePtr>,
    pending: bool,
}

impl<D: Driver> Resources<'_, D> {
    fn allocate(&mut self, size: usize) -> Result<D::DevicePtr, String> {
        let pointer = self.driver.allocate(size)?;
        self.allocations.push(pointer);
        Ok(pointer)
    }
    fn synchronize(&mut self) -> Result<(), String> {
        // SAFETY: A kernel was launched on this context/device's default stream.
        status("kernel synchronization", unsafe {
            (self.driver.modules().synchronize)()
        })?;
        self.pending = false;
        Ok(())
    }
    fn close(&mut self) -> Result<(), String> {
        let mut result = if self.pending {
            self.synchronize()
        } else {
            Ok(())
        };
        self.pending = false;
        // Always release everything, retaining the first cleanup error.
        while let Some(pointer) = self.allocations.pop() {
            let freed = self.driver.free(pointer);
            result = result.and(freed);
        }
        if !self.module.is_null() {
            let module = std::mem::replace(&mut self.module, null_mut());
            // SAFETY: The module was loaded once. Synchronization was attempted above, and the driver reports any cleanup error.
            let unloaded = status("module unload", unsafe {
                (self.driver.modules().unload)(module)
            });
            result = result.and(unloaded);
        }
        result
    }
}

impl<D: Driver> Drop for Resources<'_, D> {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn execute<D: Driver>(
    driver: &D,
    artifact: &Path,
    input: &[Vec<u8>],
    mut count: u64,
    blocks: u32,
    result: &mut [u8],
) -> Result<(), String> {
    let path = artifact.canonicalize().map_err(|error| error.to_string())?;
    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| "GPU artifact path contains a null byte".to_string())?;
    let mut resources = Resources {
        driver,
        module: null_mut(),
        allocations: Vec::with_capacity(input.len() + 1),
        pending: false,
    };
    let mut module = null_mut();
    let mut function = null_mut();
    let api = driver.modules();
    // SAFETY: The freshly compiled module is retained until after launch and synchronization.
    unsafe {
        status("module load", (api.load)(&mut module, path.as_ptr()))?;
        if module.is_null() {
            return Err("GPU driver returned a null module".into());
        }
        resources.module = module;
        status(
            "kernel lookup",
            (api.function)(&mut function, resources.module, c"vita_kernel".as_ptr()),
        )?;
        if function.is_null() {
            return Err("GPU driver returned a null kernel".into());
        }
    }
    let output = resources.allocate(result.len())?;
    for bytes in input {
        let pointer = resources.allocate(bytes.len())?;
        driver.upload(pointer, bytes)?;
    }
    // Keep typed argument storage live until the synchronous launch completes.
    let mut addresses = resources.allocations.clone();
    let mut address_ptrs = addresses
        .iter_mut()
        .map(|pointer| std::ptr::from_mut(pointer).cast::<c_void>());
    let mut arguments = vec![
        address_ptrs.next().expect("output allocation"),
        std::ptr::from_mut(&mut count).cast::<c_void>(),
    ];
    arguments.extend(address_ptrs);
    // SAFETY: The checked signature determined the number, widths, and order of
    // these buffers. Each device allocation covers count complete elements.
    // Both drivers copy the parameter values from the provided host addresses.
    status("kernel launch", unsafe {
        (api.launch)(
            function,
            blocks,
            1,
            1,
            256,
            1,
            1,
            0,
            null_mut(),
            arguments.as_mut_ptr(),
            null_mut(),
        )
    })?;
    resources.pending = true;
    resources.synchronize()?;
    driver.download(output, result)?;
    resources.close()
}

pub(super) fn launch(
    target: Target,
    artifact: &Path,
    input: &[Vec<u8>],
    count: u64,
    blocks: u32,
    result: &mut [u8],
) -> Result<(), String> {
    match target {
        Target::Nvidia => {
            let mut driver = Cuda::open(&[c"libcuda.so.1"])?;
            let result = execute(&driver, artifact, input, count, blocks, result);
            result.and(driver.close())
        }
        Target::Amd => {
            let driver = Hip::open(&[
                c"libamdhip64.so.7",
                c"libamdhip64.so.6",
                c"libamdhip64.so.5",
                c"libamdhip64.so",
            ])?;
            execute(&driver, artifact, input, count, blocks, result)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    type Inspect = unsafe extern "C" fn() -> c_int;
    type FailUpload = unsafe extern "C" fn(c_int);

    fn verify_driver<D: Driver>(
        driver: &D,
        artifact: &Path,
        library: &Library,
        context_count: c_int,
    ) -> Result<(), String> {
        let resources = symbol!(library, c"mock_resources", Inspect);
        let fail_upload = symbol!(library, c"mock_fail_upload", FailUpload);
        let count = 257;
        let input = vec![
            (0..count).flat_map(|i| (i as f32).to_le_bytes()).collect(),
            (0..count).flat_map(|_| 2.0_f32.to_le_bytes()).collect(),
        ];
        let mut output = vec![0; count * 4];
        execute(driver, artifact, &input, count as u64, 2, &mut output).unwrap();
        let expected: Vec<u8> = (0..count)
            .flat_map(|i| (2.0 * i as f32 + 1.0).to_le_bytes())
            .collect();
        assert_eq!(output, expected);
        // SAFETY: The test fixture exports these functions with the declared ABI.
        unsafe {
            assert_eq!(resources(), context_count);
            fail_upload(1);
        }
        let error = execute(driver, artifact, &input, count as u64, 2, &mut output).unwrap_err();
        assert!(error.contains("GPU driver call"));
        // SAFETY: The function reports the fixture's tracked outstanding resources.
        unsafe {
            assert_eq!(resources(), context_count);
            fail_upload(0);
        }
        Ok(())
    }

    fn verify_tensor<D: Driver>(
        driver: &D,
        artifact: &Path,
        library: &Library,
        context_count: c_int,
    ) -> Result<(), String> {
        type Configure = unsafe extern "C" fn(c_int, u64, u64, u64);
        let configure = symbol!(library, c"mock_tensor", Configure);
        let resources = symbol!(library, c"mock_resources", Inspect);
        let bytes = |values: &[f32]| {
            values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect::<Vec<_>>()
        };
        // SAFETY: Configure the fixture's typed argument checks for the shaped
        // matmul ABI. The kernel artifact is still validated separately by LLVM.
        unsafe {
            configure(1, 2, 3, 2);
        }
        let input = vec![
            bytes(&[1., 2., 3., 4., 5., 6.]),
            bytes(&[7., 8., 9., 10., 11., 12.]),
        ];
        let mut output = vec![0; 4 * 4];
        execute(driver, artifact, &input, 4, 1, &mut output)?;
        assert_eq!(output, bytes(&[58., 64., 139., 154.]));
        // SAFETY: Inspect the fixture's outstanding resources and switch to its
        // row-sum ABI, which has one input buffer and a different output size.
        unsafe {
            assert_eq!(resources(), context_count);
            configure(2, 2, 0, 3);
        }
        let mut reduction = vec![0; 2 * 4];
        execute(driver, artifact, &input[..1], 2, 1, &mut reduction)?;
        assert_eq!(reduction, bytes(&[6., 15.]));
        // SAFETY: Restore the ordinary pointwise mock before subsequent tests.
        unsafe {
            assert_eq!(resources(), context_count);
            configure(0, 0, 0, 0);
        }
        Ok(())
    }

    #[test]
    fn mock_cuda_and_hip_launch_and_release_resources() -> Result<(), String> {
        let temporary = crate::incremental::TempDir::new(&std::env::temp_dir())?;
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/gpu_driver.c");
        let library_path = temporary.0.join("libmockgpu.so");
        let compile = Command::new("clang")
            .args(["-shared", "-fPIC", "-o"])
            .arg(&library_path)
            .arg(fixture)
            .status()
            .map_err(|error| error.to_string())?;
        assert!(compile.success());
        let artifact = temporary.0.join("kernel");
        std::fs::write(&artifact, []).unwrap();
        let name = CString::new(library_path.as_os_str().as_bytes()).unwrap();
        let mock = Library::open(&[&name])?;
        let inspect = symbol!(mock, c"mock_resources", Inspect);
        let mut cuda = Cuda::open(&[&name])?;
        verify_driver(&cuda, &artifact, &mock, 1)?;
        verify_tensor(&cuda, &artifact, &mock, 1)?;
        cuda.close()?;
        // SAFETY: The fixture reports resources from the mock driver.
        assert_eq!(unsafe { inspect() }, 0);
        let hip = Hip::open(&[&name])?;
        verify_driver(&hip, &artifact, &mock, 0)?;
        verify_tensor(&hip, &artifact, &mock, 0)?;
        assert_eq!(unsafe { inspect() }, 0);
        Ok(())
    }

    #[test]
    fn missing_driver_library_returns_diagnostic() {
        let error = Library::open(&[c"/nonexistent-vita-test-driver/libcuda.so.1"])
            .err()
            .unwrap();
        assert!(error.contains("GPU driver library"));
        assert!(error.contains("unavailable"));
    }
}
