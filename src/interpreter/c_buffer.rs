use super::{CellMap, CellMapStorage, Scalar, Value};
use std::path::Path;
use std::rc::Rc;

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod linux;

/// An explicitly selected native library implementing Vita's C adapter ABIs.
pub struct CBufferLibrary {
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    library: linux::Library,
}

impl CBufferLibrary {
    /// Opens a C adapter library from a path.
    ///
    /// # Safety
    ///
    /// The caller must trust the library and its dependencies to run native code in this
    /// process, including initialization and destruction. Every resolved buffer function
    /// must implement Vita's ABI for its symbol's scalar type and access mode. It may
    /// access only the scratch elements in bounds for the duration of the call, must leave
    /// read buffers unchanged, and must not unwind or retain the pointer.
    /// Text functions must honor their pointer/length ABI, including keeping their
    /// result readable until copied. They must not unwind, mutate the input, or retain
    /// either input parameter pointer beyond the call.
    pub unsafe fn open(path: &Path) -> Result<Self, String> {
        #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
        {
            // SAFETY: The caller supplies the library trust and ABI guarantees.
            unsafe { linux::Library::open(path) }.map(|library| Self { library })
        }
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
        {
            let _ = path;
            Err("C adapter libraries require x86-64 GNU/Linux".into())
        }
    }

    pub(super) fn text(&self, symbol: &str, input: &str) -> Result<Option<Rc<str>>, String> {
        #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
        {
            self.library.text(symbol, input)
        }
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
        {
            let _ = (symbol, input);
            Err("C text libraries require x86-64 GNU/Linux".into())
        }
    }

    pub(super) fn changes(
        &self,
        map: &CellMap,
        symbol: &str,
        element: Scalar,
        writable: bool,
    ) -> Result<Vec<(usize, Value)>, String> {
        #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
        {
            self.library.changes(map, symbol, element, writable)
        }
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
        {
            let _ = (map, symbol, element, writable);
            Err("C buffer libraries require x86-64 GNU/Linux".into())
        }
    }
}

pub(super) fn apply_changes(map: &mut CellMap, shared: bool, changes: Vec<(usize, Value)>) {
    if changes.is_empty() {
        return;
    }
    if shared {
        let storage = map.borrow();
        for (index, value) in changes {
            let Value::Cell(cell, _) = &storage[index] else {
                unreachable!("checked C buffer element");
            };
            *cell.borrow_mut() = value;
        }
    } else {
        // Detach the map once and leave its unchanged element cells shared.
        let storage = Rc::make_mut(map).get_mut();
        let CellMapStorage::Entries(entries) = Rc::make_mut(storage) else {
            unreachable!("checked write to nonempty C buffer");
        };
        for (index, value) in changes {
            let Value::Cell(cell, _) = &mut entries[index] else {
                unreachable!("checked C buffer element");
            };
            *Rc::make_mut(cell).get_mut() = value;
        }
    }
}
