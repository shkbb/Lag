//! A system library looked up while running: Lag builds and starts without it, only what needs it is off.
use std::{
    ffi::{c_void, CStr},
    io,
};

pub struct Library(*mut c_void);
// SAFETY: a dlopen handle is process-wide and is never closed here.
unsafe impl Send for Library {}
unsafe impl Sync for Library {}
impl Library {
    pub fn open(name: &CStr) -> io::Result<Self> {
        // SAFETY: loads a system library by its soname; its initialisers are as trusted as the linked ones.
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if handle.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} is not installed", name.to_string_lossy()),
            ));
        }
        Ok(Self(handle))
    }
    /// The function `name` (also of the libraries this one depends on).
    /// # Safety
    /// `F` must be the `extern "C"` function pointer type of that function.
    pub unsafe fn get<F: Copy>(&self, name: &CStr) -> io::Result<F> {
        const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
        let symbol = libc::dlsym(self.0, name.as_ptr());
        if symbol.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no {} in the library", name.to_string_lossy()),
            ));
        }
        Ok(std::mem::transmute_copy(&symbol))
    }
}

/// The functions Lag uses of one library, as a struct of function pointers filled by `load`.
#[macro_export]
macro_rules! library {
    ($(#[$doc:meta])* $vis:vis struct $name:ident = $so:literal { $(fn $f:ident($($a:ident: $t:ty),* $(,)?) $(-> $r:ty)?;)* }) => {
        $(#[$doc])*
        $vis struct $name { $(pub $f: unsafe extern "C" fn($($a: $t),*) $(-> $r)?,)* _library: $crate::dl::Library }
        impl $name {
            fn load() -> std::io::Result<Self> {
                let library = $crate::dl::Library::open($so)?;
                // SAFETY: the types above are written after the library's own headers.
                unsafe { Ok(Self {
                    $($f: library.get(
                        std::ffi::CStr::from_bytes_with_nul(concat!(stringify!($f), "\0").as_bytes()).unwrap()
                    )?,)*
                    _library: library,
                }) }
            }
            /// The loaded library, or why there is none; asked for only once.
            $vis fn get() -> std::result::Result<&'static Self, &'static str> {
                static LOADED: std::sync::OnceLock<std::result::Result<$name, String>> = std::sync::OnceLock::new();
                LOADED.get_or_init(|| Self::load().map_err(|e| e.to_string())).as_ref().map_err(String::as_str)
            }
        }
    };
}
