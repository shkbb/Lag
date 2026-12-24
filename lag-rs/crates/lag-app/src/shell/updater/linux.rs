//! `updater.rs` on Linux: the network through `lag_cloud_drive`. Lag comes as a package of the distribution or its
//! store, which updates it: Lag never replaces itself here.
use lag_cloud_drive::{
    http::{HttpClient, Method, Request},
    NativeHttp,
};
use std::{io::Write, path::Path};

pub(super) fn installed_in(_dir: &Path) -> bool {
    false
}
pub(super) fn run_installer(_installer: &Path) -> bool {
    false
}

struct Counted<'a, W> {
    output: &'a mut W,
    done: u64,
    progress: &'a mut dyn FnMut(u64, Option<u64>),
}
impl<W: Write> Write for Counted<'_, W> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let n = self.output.write(data)?;
        self.done += n as u64;
        (self.progress)(self.done, None);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.output.flush()
    }
}
pub(super) fn download(
    url: &str,
    output: &mut impl Write,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<(), Box<dyn std::error::Error>> {
    if cfg!(test) {
        return Err("network disabled in tests".into());
    }
    let request = Request::new(Method::Get, url).header("User-Agent", "Lag");
    let answer = NativeHttp::new()?.send(request, &mut Counted { output, done: 0, progress })?;
    if !answer.ok() {
        return Err(format!("HTTP {}", answer.status).into());
    }
    Ok(())
}
