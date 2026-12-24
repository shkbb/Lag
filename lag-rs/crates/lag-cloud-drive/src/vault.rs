//! Where secrets rest, one entry per name. Windows: files encrypted for the current user (DPAPI). Linux: the
//! desktop's keyring (Secret Service: GNOME Keyring, KWallet, KeePassXC) through libsecret. A desktop without a
//! keyring keeps them in memory until Lag is closed: never in plain text on the disk.
use std::io;
use std::path::PathBuf;

pub struct Vault {
    /// Windows: the folder of the files. Linux: only tells the entries of one store from another's.
    place: PathBuf,
}

impl Vault {
    pub fn new(place: impl Into<PathBuf>) -> Self {
        Self { place: place.into() }
    }
}

#[cfg(windows)]
impl Vault {
    pub fn put(&self, name: &str, secret: &str) -> io::Result<()> {
        std::fs::create_dir_all(&self.place)?;
        let sealed = crate::os::protect(secret.as_bytes())?;
        // write-then-rename: a crash never leaves half a file
        let path = self.place.join(name);
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, sealed)?;
        std::fs::rename(&tmp, &path)
    }
    /// Ok(None) = nothing under this name.
    pub fn get(&self, name: &str) -> io::Result<Option<String>> {
        let sealed = match std::fs::read(self.place.join(name)) {
            Ok(sealed) => sealed,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        String::from_utf8(crate::os::unprotect(&sealed)?).map(Some).map_err(io::Error::other)
    }
    pub fn remove(&self, name: &str) {
        let _ = std::fs::remove_file(self.place.join(name));
    }
}

#[cfg(target_os = "linux")]
impl Vault {
    fn key(&self, name: &str) -> (String, String) {
        (self.place.to_string_lossy().into_owned(), name.to_owned())
    }
    pub fn put(&self, name: &str, secret: &str) -> io::Result<()> {
        let key = self.key(name);
        let kept = if TESTING { Err(io::Error::other("a test")) } else { keyring::store(&key.0, name, secret) };
        let mut memory = memory();
        match kept {
            Ok(()) => {
                memory.remove(&key);
            }
            Err(e) => {
                log::warn!("[Cloud] no keyring to keep the sign-in in ({e}): it is forgotten when Lag is closed");
                memory.insert(key, secret.to_owned());
            }
        }
        Ok(())
    }
    /// Ok(None) = nothing under this name.
    pub fn get(&self, name: &str) -> io::Result<Option<String>> {
        let key = self.key(name);
        if let Some(secret) = memory().get(&key) {
            return Ok(Some(secret.clone()));
        }
        if TESTING {
            return Ok(None);
        }
        keyring::lookup(&key.0, name)
    }
    pub fn remove(&self, name: &str) {
        let key = self.key(name);
        memory().remove(&key);
        if TESTING {
            return;
        }
        if let Err(e) = keyring::clear(&key.0, name) {
            log::warn!("[Cloud] the keyring did not remove a sign-in: {e}");
        }
    }
}

/// Unit tests never touch the keyring of whoever runs them.
#[cfg(target_os = "linux")]
const TESTING: bool = cfg!(test);

/// Secrets of this run that no keyring took.
#[cfg(target_os = "linux")]
fn memory() -> std::sync::MutexGuard<'static, std::collections::HashMap<(String, String), String>> {
    static MEMORY: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(String, String), String>>> =
        std::sync::LazyLock::new(Default::default);
    MEMORY.lock().unwrap()
}

/// libsecret's simple password calls. They block while the desktop asks the user to unlock the keyring.
#[cfg(target_os = "linux")]
mod keyring {
    use crate::os::Library;
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::{io, ptr::null_mut, sync::OnceLock};

    // libsecret/secret-schema.h
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Attribute {
        name: *const c_char,
        kind: c_int,
    }
    #[repr(C)]
    struct Schema {
        name: *const c_char,
        flags: c_int,
        attributes: [Attribute; 32],
        reserved: c_int,
        reserved_pointers: [*mut c_void; 7],
    }
    // SAFETY: constant after `schema()` made it; the pointers are to static strings.
    unsafe impl Send for Schema {}
    unsafe impl Sync for Schema {}
    // glib's GError
    #[repr(C)]
    struct GError {
        domain: u32,
        code: c_int,
        message: *mut c_char,
    }
    type Store = unsafe extern "C" fn(
        *const Schema,
        *const c_char,
        *const c_char,
        *const c_char,
        *mut c_void,
        *mut *mut GError,
        ...
    ) -> c_int;
    type Lookup = unsafe extern "C" fn(*const Schema, *mut c_void, *mut *mut GError, ...) -> *mut c_char;
    type Clear = unsafe extern "C" fn(*const Schema, *mut c_void, *mut *mut GError, ...) -> c_int;

    struct Api {
        store: Store,
        lookup: Lookup,
        clear: Clear,
        free: unsafe extern "C" fn(*mut c_char),
        free_error: unsafe extern "C" fn(*mut GError),
        schema: Schema,
    }

    const STORE: &CStr = c"store";
    const ENTRY: &CStr = c"entry";

    fn schema() -> Schema {
        let mut attributes = [Attribute { name: std::ptr::null(), kind: 0 }; 32];
        attributes[0].name = STORE.as_ptr();
        attributes[1].name = ENTRY.as_ptr();
        Schema {
            name: c"io.github.shkbb.Lag".as_ptr(),
            flags: 0,
            attributes,
            reserved: 0,
            reserved_pointers: [null_mut(); 7],
        }
    }

    fn api() -> io::Result<&'static Api> {
        static API: OnceLock<Result<Api, String>> = OnceLock::new();
        API.get_or_init(|| {
            let load = || -> io::Result<Api> {
                let lib = Library::open(c"libsecret-1.so.0")?;
                // SAFETY: the types are those of libsecret/secret-password.h and glib's gerror.h.
                unsafe {
                    Ok(Api {
                        store: lib.get(c"secret_password_store_sync")?,
                        lookup: lib.get(c"secret_password_lookup_sync")?,
                        clear: lib.get(c"secret_password_clear_sync")?,
                        free: lib.get(c"secret_password_free")?,
                        free_error: lib.get(c"g_error_free")?,
                        schema: schema(),
                    })
                }
            };
            load().map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| io::Error::other(e.clone()))
    }

    impl Api {
        fn check(&self, error: *mut GError) -> io::Result<()> {
            if error.is_null() {
                return Ok(());
            }
            // SAFETY: a GError the library just made; freed once, after its text is copied.
            unsafe {
                let text = CStr::from_ptr((*error).message).to_string_lossy().into_owned();
                (self.free_error)(error);
                Err(io::Error::other(text))
            }
        }
    }

    const END: *const c_char = std::ptr::null();

    pub fn store(store: &str, entry: &str, secret: &str) -> io::Result<()> {
        let api = api()?;
        let label = CString::new(format!("Lag cloud sign-in ({entry})"))?;
        let (store, entry, secret) = (CString::new(store)?, CString::new(entry)?, CString::new(secret)?);
        let mut error = null_mut();
        // SAFETY: C strings that outlive the call; the attributes are name/value pairs ended by a null.
        let stored = unsafe {
            (api.store)(
                &api.schema,
                std::ptr::null(),
                label.as_ptr(),
                secret.as_ptr(),
                null_mut(),
                &mut error,
                STORE.as_ptr(),
                store.as_ptr(),
                ENTRY.as_ptr(),
                entry.as_ptr(),
                END,
            )
        };
        api.check(error)?;
        if stored == 0 {
            return Err(io::Error::other("the keyring refused"));
        }
        Ok(())
    }

    pub fn lookup(store: &str, entry: &str) -> io::Result<Option<String>> {
        let api = api()?;
        let (store, entry) = (CString::new(store)?, CString::new(entry)?);
        let mut error = null_mut();
        // SAFETY: as in `store`; the answer is copied and then freed by the library that made it.
        unsafe {
            let secret = (api.lookup)(
                &api.schema,
                null_mut(),
                &mut error,
                STORE.as_ptr(),
                store.as_ptr(),
                ENTRY.as_ptr(),
                entry.as_ptr(),
                END,
            );
            api.check(error)?;
            if secret.is_null() {
                return Ok(None);
            }
            let text = CStr::from_ptr(secret).to_str().map(str::to_owned);
            (api.free)(secret);
            text.map(Some).map_err(io::Error::other)
        }
    }

    pub fn clear(store: &str, entry: &str) -> io::Result<()> {
        let api = api()?;
        let (store, entry) = (CString::new(store)?, CString::new(entry)?);
        let mut error = null_mut();
        // SAFETY: as in `store`. The result only says whether there was anything to remove.
        unsafe {
            (api.clear)(
                &api.schema,
                null_mut(),
                &mut error,
                STORE.as_ptr(),
                store.as_ptr(),
                ENTRY.as_ptr(),
                entry.as_ptr(),
                END,
            )
        };
        api.check(error)
    }

    #[cfg(test)]
    mod tests {
        /// Needs a Secret Service: tools/linux-keyring-test.sh starts a private one.
        #[test]
        #[ignore]
        fn live_keyring_round_trip() {
            let place = format!("lag-test-{}", std::process::id());
            assert_eq!(super::lookup(&place, "a").unwrap(), None);
            super::store(&place, "a", "very-secret ї").unwrap();
            super::store(&place, "b", "other").unwrap();
            super::store(&place, "a", "newer").unwrap();
            assert_eq!(super::lookup(&place, "a").unwrap().as_deref(), Some("newer"));
            assert_eq!(super::lookup(&place, "b").unwrap().as_deref(), Some("other"));
            assert_eq!(super::lookup("another-place", "a").unwrap(), None);
            super::clear(&place, "a").unwrap();
            super::clear(&place, "a").unwrap();
            assert_eq!(super::lookup(&place, "a").unwrap(), None);
            super::clear(&place, "b").unwrap();
        }
    }
}
