//! The real HTTP transport on Linux: the system's libcurl (its TLS, certificates and proxy settings), found at run
//! time, so that neither the build nor the start of Lag depends on it. Behaves like winhttp.rs; the same tests run
//! on both (transport_tests.rs).
use crate::http::{deliver, Body, HttpClient, Method, Request, Response};
use crate::os::Library;
use std::ffi::{c_char, c_int, c_long, c_void, CStr, CString};
use std::io::{self, Read, Write};
use std::sync::{Mutex, OnceLock};

type Easy = *mut c_void;
type Callback = extern "C" fn(*mut c_char, usize, usize, *mut c_void) -> usize;

// curl/curl.h; the numbers are libcurl's ABI and never change
const LONG: c_int = 0;
const POINTER: c_int = 10_000;
const FUNCTION: c_int = 20_000;
const OFFSET: c_int = 30_000;
const WRITEDATA: c_int = POINTER + 1;
const URL: c_int = POINTER + 2;
const READDATA: c_int = POINTER + 9;
const ERRORBUFFER: c_int = POINTER + 10;
const WRITEFUNCTION: c_int = FUNCTION + 11;
const READFUNCTION: c_int = FUNCTION + 12;
const POSTFIELDS: c_int = POINTER + 15;
const USERAGENT: c_int = POINTER + 18;
const LOW_SPEED_LIMIT: c_int = LONG + 19;
const LOW_SPEED_TIME: c_int = LONG + 20;
const HTTPHEADER: c_int = POINTER + 23;
const HEADERDATA: c_int = POINTER + 29;
const CUSTOMREQUEST: c_int = POINTER + 36;
const UPLOAD: c_int = LONG + 46;
const FOLLOWLOCATION: c_int = LONG + 52;
const MAXREDIRS: c_int = LONG + 68;
const HEADERFUNCTION: c_int = FUNCTION + 79;
const NOSIGNAL: c_int = LONG + 99;
const INFILESIZE_LARGE: c_int = OFFSET + 115;
const POSTFIELDSIZE_LARGE: c_int = OFFSET + 120;
const CONNECTTIMEOUT_MS: c_int = LONG + 156;
const PROTOCOLS_STR: c_int = POINTER + 318;
const REDIR_PROTOCOLS_STR: c_int = POINTER + 319;
const RESPONSE_CODE: c_int = 0x20_0002;
const GLOBAL_ALL: c_long = 3;
const READ_ABORT: usize = 0x1000_0000;
const ERROR_SIZE: usize = 256;

struct Api {
    init: unsafe extern "C" fn() -> Easy,
    reset: unsafe extern "C" fn(Easy),
    cleanup: unsafe extern "C" fn(Easy),
    perform: unsafe extern "C" fn(Easy) -> c_int,
    setopt: unsafe extern "C" fn(Easy, c_int, ...) -> c_int,
    getinfo: unsafe extern "C" fn(Easy, c_int, ...) -> c_int,
    strerror: unsafe extern "C" fn(c_int) -> *const c_char,
    append: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    free_list: unsafe extern "C" fn(*mut c_void),
}

impl Api {
    fn load() -> Result<Self, String> {
        let load = || -> io::Result<Self> {
            let lib = Library::open(c"libcurl.so.4")?;
            // SAFETY: the types are those of curl/curl.h.
            unsafe {
                let global_init: unsafe extern "C" fn(c_long) -> c_int = lib.get(c"curl_global_init")?;
                if global_init(GLOBAL_ALL) != 0 {
                    return Err(io::Error::other("curl_global_init failed"));
                }
                Ok(Self {
                    init: lib.get(c"curl_easy_init")?,
                    reset: lib.get(c"curl_easy_reset")?,
                    cleanup: lib.get(c"curl_easy_cleanup")?,
                    perform: lib.get(c"curl_easy_perform")?,
                    setopt: lib.get(c"curl_easy_setopt")?,
                    getinfo: lib.get(c"curl_easy_getinfo")?,
                    strerror: lib.get(c"curl_easy_strerror")?,
                    append: lib.get(c"curl_slist_append")?,
                    free_list: lib.get(c"curl_slist_free_all")?,
                })
            }
        };
        load().map_err(|e| format!("libcurl: {e}"))
    }
    fn get() -> io::Result<&'static Self> {
        static API: OnceLock<Result<Api, String>> = OnceLock::new();
        API.get_or_init(Self::load).as_ref().map_err(|e| io::Error::other(e.clone()))
    }
    fn status(&self, easy: Easy) -> u16 {
        let mut code: c_long = 0;
        // SAFETY: a live handle and a long to fill, as RESPONSE_CODE asks.
        unsafe { (self.getinfo)(easy, RESPONSE_CODE, &mut code as *mut c_long) };
        u16::try_from(code).unwrap_or(0)
    }
}

struct Handle(&'static Api, Easy);
// SAFETY: an easy handle may move between threads as long as one uses it at a time (`&mut` in `perform`).
unsafe impl Send for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: made by curl_easy_init and dropped once.
        unsafe { (self.0.cleanup)(self.1) }
    }
}

struct Headers(&'static Api, *mut c_void);
impl Headers {
    fn add(&mut self, line: &str) -> io::Result<()> {
        let line = text(line)?;
        // SAFETY: a list of ours (null = empty) and a C string, which curl copies.
        let list = unsafe { (self.0.append)(self.1, line.as_ptr()) };
        if list.is_null() {
            return Err(io::ErrorKind::OutOfMemory.into());
        }
        self.1 = list;
        Ok(())
    }
}
impl Drop for Headers {
    fn drop(&mut self) {
        // SAFETY: the list is ours; null is allowed.
        unsafe { (self.0.free_list)(self.1) }
    }
}

/// A C string for curl; a line break in it would start another header.
fn text(s: &str) -> io::Result<CString> {
    if s.contains(['\r', '\n']) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a line break in a request"));
    }
    CString::new(s).map_err(io::Error::other)
}

/// What the callbacks of one request work on.
struct Transfer<'a> {
    api: &'static Api,
    easy: Easy,
    sink: &'a mut dyn Write,
    reader: Option<&'a mut dyn Read>,
    left: u64,
    headers: Vec<(String, String)>,
    error_body: Vec<u8>,
    /// Why a callback stopped the transfer.
    failure: Option<io::Error>,
}

/// # Safety
/// `user` is the `Transfer` of the running request and `data` points to `size * count` bytes (curl's contract).
unsafe fn parts<'t, 'd>(
    data: *mut c_char,
    size: usize,
    count: usize,
    user: *mut c_void,
) -> (&'t mut Transfer<'t>, &'d mut [u8]) {
    let len = size * count;
    let data = if len == 0 { &mut [] } else { std::slice::from_raw_parts_mut(data.cast(), len) };
    (&mut *user.cast(), data)
}

extern "C" fn on_body(data: *mut c_char, size: usize, count: usize, user: *mut c_void) -> usize {
    // SAFETY: curl calls it with what `send` set.
    let (t, data) = unsafe { parts(data, size, count, user) };
    if !(200..300).contains(&t.api.status(t.easy)) {
        if t.error_body.len() < 64 * 1024 {
            t.error_body.extend_from_slice(data);
        }
        return data.len();
    }
    match deliver(t.sink, data) {
        Ok(()) => data.len(),
        Err(e) => {
            t.failure = Some(e);
            // anything but the length stops the transfer
            usize::MAX
        }
    }
}

extern "C" fn on_header(data: *mut c_char, size: usize, count: usize, user: *mut c_void) -> usize {
    // SAFETY: as in on_body.
    let (t, data) = unsafe { parts(data, size, count, user) };
    let line = String::from_utf8_lossy(data);
    if line.starts_with("HTTP/") {
        // the next answer (after "100 Continue" or a redirect): only the last one counts
        t.headers.clear();
    } else if let Some((name, value)) = line.split_once(':') {
        t.headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
    }
    data.len()
}

extern "C" fn on_read(data: *mut c_char, size: usize, count: usize, user: *mut c_void) -> usize {
    // SAFETY: as in on_body.
    let (t, data) = unsafe { parts(data, size, count, user) };
    let want = data.len().min(usize::try_from(t.left).unwrap_or(usize::MAX));
    let Some(reader) = t.reader.as_mut().filter(|_| want > 0) else { return 0 };
    let read = loop {
        match reader.read(&mut data[..want]) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Ok(0) => break Err(io::ErrorKind::UnexpectedEof.into()),
            other => break other,
        }
    };
    match read {
        Ok(n) => {
            t.left -= n as u64;
            n
        }
        Err(e) => {
            t.failure = Some(e);
            READ_ABORT
        }
    }
}

pub struct Curl {
    api: &'static Api,
    /// Idle handles: each keeps its connections open for the next request.
    idle: Mutex<Vec<Handle>>,
}

impl Curl {
    pub fn new() -> io::Result<Self> {
        Ok(Self { api: Api::get()?, idle: Mutex::default() })
    }

    fn handle(&self) -> io::Result<Handle> {
        if let Some(handle) = self.idle.lock().unwrap().pop() {
            return Ok(handle);
        }
        // SAFETY: no arguments; null is checked.
        let easy = unsafe { (self.api.init)() };
        if easy.is_null() {
            return Err(io::Error::other("curl_easy_init failed"));
        }
        Ok(Handle(self.api, easy))
    }
}

impl HttpClient for Curl {
    fn send(&self, request: Request, sink: &mut dyn Write) -> io::Result<Response> {
        let handle = self.handle()?;
        let (api, easy) = (self.api, handle.1);
        let check = |code: c_int| match code {
            0 => Ok(()),
            // SAFETY: returns a constant string for every code.
            _ => Err(io::Error::other(unsafe { CStr::from_ptr((api.strerror)(code)) }.to_string_lossy().into_owned())),
        };
        // SAFETY (all three): the option's number says which of the types it takes; pointers outlive `perform`.
        let number = |option: c_int, value: c_long| check(unsafe { (api.setopt)(easy, option, value) });
        let offset = |option: c_int, value: u64| check(unsafe { (api.setopt)(easy, option, value as i64) });
        let pointer = |option: c_int, value: *const c_void| check(unsafe { (api.setopt)(easy, option, value) });
        let callback = |option: c_int, value: Callback| check(unsafe { (api.setopt)(easy, option, value) });

        // SAFETY: a live handle; connections stay open.
        unsafe { (api.reset)(easy) };
        let mut message = [0 as c_char; ERROR_SIZE];
        pointer(ERRORBUFFER, message.as_mut_ptr().cast())?;
        number(NOSIGNAL, 1)?;
        let url = text(&request.url)?;
        pointer(URL, url.as_ptr().cast())?;
        // curl speaks much more than HTTP; before 7.85 there is no such option, and http(s) + ftp is its default
        let web = c"http,https";
        let _ = pointer(PROTOCOLS_STR, web.as_ptr().cast());
        let _ = pointer(REDIR_PROTOCOLS_STR, web.as_ptr().cast());
        pointer(USERAGENT, c"Lag-Cloud".as_ptr().cast())?;
        number(FOLLOWLOCATION, request.follow_redirects as c_long)?;
        number(MAXREDIRS, 10)?;
        // as winhttp.rs: a stalled upload chunk fails after 2 min and is retried
        number(CONNECTTIMEOUT_MS, 60_000)?;
        number(LOW_SPEED_LIMIT, 1)?;
        number(LOW_SPEED_TIME, 120)?;

        let mut headers = Headers(api, std::ptr::null_mut());
        for (name, value) in &request.headers {
            // "name:" would remove the header; "name;" is curl's way to send an empty one
            headers.add(&if value.is_empty() { format!("{name};") } else { format!("{name}: {value}") })?;
        }
        // what curl adds by itself and WinHTTP does not
        headers.add("Expect:")?;
        if !request.headers.iter().any(|(n, _)| n.eq_ignore_ascii_case("content-type")) {
            headers.add("Content-Type:")?;
        }
        pointer(HTTPHEADER, headers.1)?;

        let mut transfer = Transfer {
            api,
            easy,
            sink,
            reader: None,
            left: 0,
            headers: Vec::new(),
            error_body: Vec::new(),
            failure: None,
        };
        let method = text(request.method.as_str())?;
        let bytes;
        let own_method = match request.body {
            Body::Empty if !matches!(request.method, Method::Post | Method::Put | Method::Patch) => Method::Get,
            Body::Stream { reader, len } => {
                transfer.reader = Some(reader);
                transfer.left = len;
                number(UPLOAD, 1)?;
                offset(INFILESIZE_LARGE, len)?;
                callback(READFUNCTION, on_read)?;
                Method::Put
            }
            // an empty PUT still says "Content-Length: 0" (how an unfinished upload is asked about)
            body => {
                bytes = if let Body::Bytes(b) = body { b } else { Vec::new() };
                offset(POSTFIELDSIZE_LARGE, bytes.len() as u64)?;
                pointer(POSTFIELDS, if bytes.is_empty() { c"".as_ptr().cast() } else { bytes.as_ptr().cast() })?;
                Method::Post
            }
        };
        if request.method != own_method {
            pointer(CUSTOMREQUEST, method.as_ptr().cast())?;
        }
        callback(WRITEFUNCTION, on_body)?;
        callback(HEADERFUNCTION, on_header)?;
        let user: *mut Transfer = &mut transfer;
        for option in [WRITEDATA, HEADERDATA, READDATA] {
            pointer(option, user.cast())?;
        }
        // SAFETY: everything the options point to lives until here; the callbacks only run inside this call.
        let result = check(unsafe { (api.perform)(easy) });
        let status = api.status(easy);
        if let Err(e) = result {
            // the handle (and its half-done connection) is dropped
            return Err(transfer.failure.take().unwrap_or_else(|| {
                // SAFETY: curl ends the message with a NUL inside the buffer; it was zeroed before.
                let detail = unsafe { CStr::from_ptr(message.as_ptr()) }.to_string_lossy();
                io::Error::other(if detail.is_empty() { e.to_string() } else { detail.into_owned() })
            }));
        }
        let Transfer { headers: answered, error_body, .. } = transfer;
        // SAFETY: a live handle; it must not keep pointers into this call.
        unsafe { (api.reset)(easy) };
        self.idle.lock().unwrap().push(handle);
        Ok(Response { status, headers: answered, error_body })
    }
}
