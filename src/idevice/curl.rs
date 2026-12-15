//! libcurl, opened at run time as libimobiledevice is: the HTTPS requests to Apple that Finder's device page makes
//! (the software catalog, a build manifest, a signing check). Each call blocks; callers run it off the UI thread.

use std::ffi::{CStr, CString, c_char, c_int, c_long, c_void};
use std::io;
use std::ptr;
use std::sync::OnceLock;

type Handle = *mut c_void;
type Write = extern "C" fn(*const c_char, usize, usize, *mut Vec<u8>) -> usize;

struct Library {
    init: unsafe extern "C" fn() -> Handle,
    // curl_easy_setopt and curl_easy_getinfo are variadic: one argument after the option.
    setopt: unsafe extern "C" fn(Handle, c_int, ...) -> c_int,
    getinfo: unsafe extern "C" fn(Handle, c_int, ...) -> c_int,
    perform: unsafe extern "C" fn(Handle) -> c_int,
    cleanup: unsafe extern "C" fn(Handle),
    strerror: unsafe extern "C" fn(c_int) -> *const c_char,
    slist_append: unsafe extern "C" fn(Handle, *const c_char) -> Handle,
    slist_free_all: unsafe extern "C" fn(Handle),
}

// A found symbol as the function pointer type it has.
//
// SAFETY: `symbol` is a function whose C signature `F` declares; `F` is a function pointer, the size of a pointer.
unsafe fn cast<F: Copy>(symbol: Handle) -> F {
    assert_eq!(std::mem::size_of::<F>(), std::mem::size_of::<Handle>());
    // SAFETY: as the function's contract says.
    unsafe { std::mem::transmute_copy(&symbol) }
}

fn library() -> io::Result<&'static Library> {
    static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
    LIBRARY
        .get_or_init(|| {
            crate::platform::CURL.iter().find_map(|file| {
                let file = CString::new(*file).ok()?;
                // SAFETY: a C string; the handle is kept for the life of the process.
                let handle =
                    unsafe { libc::dlopen(file.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
                if handle.is_null() {
                    return None;
                }
                let symbol = |name: &CStr| {
                    // SAFETY: dlsym of a live handle.
                    let found = unsafe { libc::dlsym(handle, name.as_ptr()) };
                    (!found.is_null()).then_some(found)
                };
                // SAFETY: each symbol is the libcurl function its header declares with these signatures.
                unsafe {
                    Some(Library {
                        init: cast(symbol(c"curl_easy_init")?),
                        setopt: cast(symbol(c"curl_easy_setopt")?),
                        getinfo: cast(symbol(c"curl_easy_getinfo")?),
                        perform: cast(symbol(c"curl_easy_perform")?),
                        cleanup: cast(symbol(c"curl_easy_cleanup")?),
                        strerror: cast(symbol(c"curl_easy_strerror")?),
                        slist_append: cast(symbol(c"curl_slist_append")?),
                        slist_free_all: cast(symbol(c"curl_slist_free_all")?),
                    })
                }
            })
        })
        .as_ref()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "libcurl is not installed"))
}

// libcurl's option and info numbers (curl.h).
const URL: c_int = 10002;
const WRITE_DATA: c_int = 10001;
const WRITE_FUNCTION: c_int = 20011;
const FOLLOW_LOCATION: c_int = 52;
const FAIL_ON_ERROR: c_int = 45;
const NO_SIGNAL: c_int = 99;
const TIMEOUT: c_int = 13;
const RANGE: c_int = 10007;
const USER_AGENT: c_int = 10018;
const HTTP_HEADER: c_int = 10023;
const POST_FIELDS: c_int = 10015;
const POST_FIELD_SIZE: c_int = 60;
const RESPONSE_CODE: c_int = 0x200002;

/// One request: a GET, or a POST of `body` with `headers`; `range` asks for those bytes only.
pub struct Request<'a> {
    pub url: &'a str,
    pub range: Option<&'a str>,
    pub body: Option<&'a [u8]>,
    pub headers: &'a [&'a str],
    pub user_agent: &'a str,
}

impl<'a> Request<'a> {
    pub fn get(url: &'a str) -> Self {
        Request {
            url,
            range: None,
            body: None,
            headers: &[],
            user_agent: "Fushi",
        }
    }
}

/// The response body; an HTTP status of 400 or more is an error.
pub fn fetch(request: &Request) -> io::Result<Vec<u8>> {
    extern "C" fn write(
        data: *const c_char,
        size: usize,
        count: usize,
        out: *mut Vec<u8>,
    ) -> usize {
        // SAFETY: libcurl passes `size * count` bytes and the Vec given as WRITEDATA.
        unsafe { (*out).extend_from_slice(std::slice::from_raw_parts(data.cast(), size * count)) };
        size * count
    }
    let library = library()?;
    let text =
        |value: &str| CString::new(value).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput));
    let url = text(request.url)?;
    let agent = text(request.user_agent)?;
    let range = request.range.map(text).transpose()?;
    let headers: Vec<CString> = request
        .headers
        .iter()
        .map(|header| text(header))
        .collect::<io::Result<_>>()?;
    let mut body = Vec::new();
    // SAFETY: one easy handle used on this thread only, every pointer it is given outlives perform, and the
    // header list is freed after the handle.
    unsafe {
        let curl = (library.init)();
        if curl.is_null() {
            return Err(io::Error::other("libcurl could not start"));
        }
        let mut list = ptr::null_mut();
        for header in &headers {
            list = (library.slist_append)(list, header.as_ptr());
        }
        (library.setopt)(curl, URL, url.as_ptr());
        (library.setopt)(curl, USER_AGENT, agent.as_ptr());
        (library.setopt)(curl, FOLLOW_LOCATION, 1 as c_long);
        (library.setopt)(curl, FAIL_ON_ERROR, 1 as c_long);
        (library.setopt)(curl, NO_SIGNAL, 1 as c_long);
        (library.setopt)(curl, TIMEOUT, 120 as c_long);
        (library.setopt)(curl, WRITE_FUNCTION, write as Write);
        (library.setopt)(curl, WRITE_DATA, &mut body as *mut Vec<u8>);
        if let Some(range) = &range {
            (library.setopt)(curl, RANGE, range.as_ptr());
        }
        if !list.is_null() {
            (library.setopt)(curl, HTTP_HEADER, list);
        }
        if let Some(post) = request.body {
            (library.setopt)(curl, POST_FIELD_SIZE, post.len() as c_long);
            (library.setopt)(curl, POST_FIELDS, post.as_ptr());
        }
        let code = (library.perform)(curl);
        let mut status: c_long = 0;
        (library.getinfo)(curl, RESPONSE_CODE, &mut status as *mut c_long);
        (library.cleanup)(curl);
        (library.slist_free_all)(list);
        match code {
            0 => Ok(body),
            code => Err(io::Error::other(format!(
                "{} (HTTP {status})",
                CStr::from_ptr((library.strerror)(code)).to_string_lossy()
            ))),
        }
    }
}
