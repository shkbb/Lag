//! What Linux gives the sign-in and the storages, the counterpart of win.rs: random bytes from the kernel, SHA-256,
//! the desktop's keyring behind the token store (vault.rs), free space, the user's browser.
use std::ffi::{c_void, CStr, CString};
use std::io;

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
    0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
    0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
    0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
    0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
    0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
    0xc67178f2,
];

/// FIPS 180-4. Only hashes things that are public anyway (the PKCE challenge, names of sidecar notes); not worth a
/// dependency.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] =
        [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut message = data.to_vec();
    message.push(0x80);
    message.resize((message.len() + 8).div_ceil(64) * 64 - 8, 0);
    message.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (w, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *w = u32::from_be_bytes(*bytes);
        }
        for i in 16..64 {
            let (a, b) = (w[i - 15], w[i - 2]);
            let s0 = a.rotate_right(7) ^ a.rotate_right(18) ^ (a >> 3);
            let s1 = b.rotate_right(17) ^ b.rotate_right(19) ^ (b >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let choice = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7].wrapping_add(s1).wrapping_add(choice).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let majority = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            v.rotate_right(1);
            v[4] = v[4].wrapping_add(t1);
            v[0] = t1.wrapping_add(s0).wrapping_add(majority);
        }
        for (h, v) in h.iter_mut().zip(v) {
            *h = h.wrapping_add(v);
        }
    }
    let mut out = [0u8; 32];
    for (out, h) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *out = h.to_be_bytes();
    }
    out
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    let mut filled = 0;
    while filled < N {
        // SAFETY: the pointer and length describe the unfilled rest of `out`.
        let n = unsafe { libc::getrandom(out[filled..].as_mut_ptr().cast(), N - filled, 0) };
        if n > 0 {
            filled += n as usize;
        } else {
            let e = io::Error::last_os_error();
            assert!(e.kind() == io::ErrorKind::Interrupted, "getrandom failed: {e}");
        }
    }
    out
}

/// Free (for this user) and total bytes of the disk or share holding `path`.
pub fn disk_space(path: &std::path::Path) -> Option<lag_cloud::quota::ProviderSpace> {
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: a zeroed statvfs is a valid value to be filled; it is read only when the call succeeded.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let block = s.f_frsize;
    Some(lag_cloud::quota::ProviderSpace { free: s.f_bavail * block, total: Some(s.f_blocks * block) })
}

/// Opens `url` in the default browser.
pub fn open_browser(url: &str) -> io::Result<()> {
    use std::process::{Command, Stdio};
    // never let xdg-open read it as an option or a file
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a web address"));
    }
    let mut child =
        Command::new("xdg-open").arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    // it may live as long as the browser it started: waited for, so it never stays behind as a zombie
    std::thread::spawn(move || {
        if let Ok(status) = child.wait() {
            if !status.success() {
                log::warn!("[Cloud] xdg-open could not open the browser ({status})");
            }
        }
    });
    Ok(())
}

/// A system library looked up while running: Lag starts (and builds) without it, only what needs it is off.
pub(crate) struct Library(*mut c_void);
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

#[cfg(test)]
mod tests {
    use super::*;
    fn hex(data: &[u8]) -> String {
        sha256(data).iter().map(|b| format!("{b:02x}")).collect()
    }
    #[test]
    fn sha256_matches_the_standard() {
        assert_eq!(hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(hex(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        // 56 bytes: the length no longer fits into the first block
        assert_eq!(
            hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(hex(&vec![b'a'; 1_000_000]), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }
    #[test]
    fn random_space_and_what_the_browser_is_never_given() {
        assert_ne!(random_bytes::<32>(), random_bytes::<32>());
        let space = disk_space(std::path::Path::new("/")).unwrap();
        assert!(space.total.unwrap() >= space.free && space.total != Some(0));
        assert!(disk_space(std::path::Path::new("/no/such/folder")).is_none());
        for bad in ["--help", "/etc/passwd", "file:///etc/passwd"] {
            assert!(open_browser(bad).is_err());
        }
    }
}
