// Both lowering and execution can visit several Vita functions on the Rust call stack.
// Leave room to report the error and unwind live bindings on the current thread.
pub(crate) struct StackBudget {
    origin: usize,
    available: usize,
}

impl StackBudget {
    pub(crate) fn current() -> Self {
        let marker = 0u8;
        let origin = std::ptr::from_ref(&marker).addr();
        let available = 768 * 1024;
        #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
        let available = {
            unsafe extern "C" {
                fn vita_stack_base() -> usize;
            }
            // The host shim takes no arguments and returns an address or zero.
            let base = unsafe { vita_stack_base() };
            if base != 0 && base < origin {
                (origin - base).saturating_sub(128 * 1024)
            } else {
                available
            }
        };
        Self { origin, available }
    }

    pub(crate) fn has_margin(&self, margin: usize) -> bool {
        let marker = 0u8;
        let used = self.origin.abs_diff(std::ptr::from_ref(&marker).addr());
        self.available.saturating_sub(used) >= margin
    }

    pub(crate) fn exhausted(&self) -> bool {
        let marker = 0u8;
        self.origin.abs_diff(std::ptr::from_ref(&marker).addr()) >= self.available
    }
}
