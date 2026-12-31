//! The requests to Apple that Finder's device page makes (the software catalog, a build manifest, a signing check):
//! plain HTTP through Fushi's own HTTP/1.1 client, HTTPS through libcurl, opened at run time. Fushi's TLS client
//! speaks only the device's cipher suites, which Apple's catalog server refuses (docs/ios-devices.md). Each call
//! blocks; callers run it off the UI thread.

use std::ffi::{CStr, CString, c_char, c_int, c_long, c_void};
use std::io::{self, Read, Write as _};
use std::net::TcpStream;
use std::ptr;
use std::sync::OnceLock;
use std::time::Duration;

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
const REDIRECT_PROTOCOLS: c_int = 182;
const HTTPS: c_long = 1 << 1;

/// The most one answer holds: the catalog, the largest thing asked for, is 6 MB. A server that sends more is cut off.
pub const LIMIT: u64 = 64 << 20;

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

/// The response body, after up to five redirects; an HTTP status of 400 or more is an error.
pub fn fetch(request: &Request) -> io::Result<Vec<u8>> {
    let mut url = request.url.to_owned();
    for _ in 0..5 {
        let Some(rest) = url.strip_prefix("http://") else {
            // A redirect or the catalog names this address: libcurl would also read `file:` or speak `gopher:`.
            if !url.starts_with("https://") {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            return libcurl(&Request {
                url: &url,
                ..*request
            });
        };
        let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let address = match host.contains(':') {
            true => host.to_owned(),
            false => format!("{host}:80"),
        };
        let mut stream = TcpStream::connect(address)?;
        stream.set_read_timeout(Some(Duration::from_secs(60)))?;
        stream.write_all(&head(request, host, path))?;
        stream.write_all(request.body.unwrap_or_default())?;
        let mut reply = Vec::new();
        stream.take(LIMIT).read_to_end(&mut reply)?;
        if reply.len() as u64 == LIMIT {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        match answer(&reply)? {
            Answer::Body(body) => return Ok(body),
            Answer::Moved(to) if to.starts_with('/') => url = format!("http://{host}{to}"),
            Answer::Moved(to) => url = to,
        }
    }
    Err(io::Error::other("too many redirects"))
}

// The request line and headers; a header with no value (`Expect:`) is libcurl's way to leave one out.
fn head(request: &Request, host: &str, path: &str) -> Vec<u8> {
    let method = if request.body.is_some() {
        "POST"
    } else {
        "GET"
    };
    let path = if path.is_empty() { "/" } else { path };
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: {}\r\nConnection: close\r\n",
        request.user_agent
    );
    if let Some(range) = request.range {
        head += &format!("Range: bytes={range}\r\n");
    }
    if let Some(body) = request.body {
        head += &format!("Content-Length: {}\r\n", body.len());
    }
    for header in request
        .headers
        .iter()
        .filter(|header| !header.ends_with(':'))
    {
        head += &format!("{header}\r\n");
    }
    head += "\r\n";
    head.into_bytes()
}

#[derive(Debug, PartialEq)]
enum Answer {
    Body(Vec<u8>),
    Moved(String),
}

// A whole HTTP/1.1 response read to its close: the body, unchunked, or where it moved.
fn answer(reply: &[u8]) -> io::Result<Answer> {
    let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("HTTP: {what}"));
    let split = reply
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| bad("no end of headers"))?;
    let head = String::from_utf8_lossy(&reply[..split]);
    let mut lines = head.split("\r\n");
    let status: u16 = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| bad("no status"))?;
    let headers: Vec<(String, &str)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim()))
        .collect();
    let header = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| *value)
    };
    if (300..400).contains(&status)
        && let Some(location) = header("location")
    {
        return Ok(Answer::Moved(location.to_owned()));
    }
    if status >= 400 {
        return Err(io::Error::other(format!("HTTP {status}")));
    }
    let mut body = &reply[split + 4..];
    if let Some(length) = header("content-length").and_then(|length| length.parse().ok()) {
        body = body.get(..length).ok_or_else(|| bad("short body"))?;
    }
    if header("transfer-encoding").is_some_and(|coding| coding.eq_ignore_ascii_case("chunked")) {
        return unchunk(body)
            .ok_or_else(|| bad("broken chunks"))
            .map(Answer::Body);
    }
    Ok(Answer::Body(body.to_vec()))
}

fn unchunk(mut body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let end = body.windows(2).position(|window| window == b"\r\n")?;
        let size = std::str::from_utf8(&body[..end])
            .ok()?
            .split(';')
            .next()?
            .trim();
        let size = usize::from_str_radix(size, 16).ok()?;
        if size == 0 {
            return Some(out);
        }
        let rest = body.get(end + 2..)?;
        out.extend_from_slice(rest.get(..size)?);
        body = rest[size..].get(2..)?;
    }
}

fn libcurl(request: &Request) -> io::Result<Vec<u8>> {
    extern "C" fn write(
        data: *const c_char,
        size: usize,
        count: usize,
        out: *mut Vec<u8>,
    ) -> usize {
        // SAFETY: libcurl passes `size * count` bytes and the Vec given as WRITEDATA, which outlives the transfer.
        let (out, data) = unsafe {
            (
                &mut *out,
                std::slice::from_raw_parts(data.cast(), size * count),
            )
        };
        if (out.len() + data.len()) as u64 > LIMIT {
            // Any count but the whole one ends the transfer with an error.
            return 0;
        }
        out.extend_from_slice(data);
        data.len()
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
        // Else a redirect may leave for HTTP or FTP, where nobody checks who answers.
        (library.setopt)(curl, REDIRECT_PROTOCOLS, HTTPS);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_web_is_fetched() {
        for url in ["file:///dev/null", "gopher://127.0.0.1:1/"] {
            let refused = fetch(&Request::get(url)).unwrap_err();
            assert_eq!(refused.kind(), io::ErrorKind::InvalidInput, "{url}");
        }
    }

    #[test]
    fn a_ranged_get_and_a_post_say_what_they_ask() {
        let ranged = head(
            &Request {
                range: Some("-65536"),
                ..Request::get("http://example.invalid/a.ipsw")
            },
            "example.invalid",
            "/a.ipsw",
        );
        let ranged = String::from_utf8(ranged).unwrap();
        assert!(ranged.starts_with("GET /a.ipsw HTTP/1.1\r\nHost: example.invalid\r\n"));
        assert!(ranged.contains("Range: bytes=-65536\r\n") && ranged.ends_with("\r\n\r\n"));
        let post = head(
            &Request {
                body: Some(b"abc"),
                headers: &["Expect:", "Cache-Control: no-cache"],
                ..Request::get("http://example.invalid")
            },
            "example.invalid",
            "",
        );
        let post = String::from_utf8(post).unwrap();
        assert!(post.starts_with("POST / HTTP/1.1"));
        assert!(post.contains("Content-Length: 3\r\n") && post.contains("Cache-Control: no-cache"));
        assert!(!post.contains("Expect"));
    }

    #[test]
    fn answers_read_as_body_redirect_or_error() {
        let plain = b"HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\n\r\nhello";
        assert_eq!(answer(plain).unwrap(), Answer::Body(b"hello".to_vec()));
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6;x=y\r\n world\r\n0\r\n\r\n";
        assert_eq!(
            answer(chunked).unwrap(),
            Answer::Body(b"hello world".to_vec())
        );
        let moved = b"HTTP/1.1 302 Moved\r\nLocation: https://example.invalid/v\r\n\r\n";
        assert_eq!(
            answer(moved).unwrap(),
            Answer::Moved("https://example.invalid/v".to_owned())
        );
        assert!(answer(b"HTTP/1.1 404 Not Found\r\n\r\n").is_err());
        assert!(answer(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nshort").is_err());
        for size in ["zz", "ffffffffffffffff", "6"] {
            let reply =
                format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{size}\r\nhello");
            assert!(answer(reply.as_bytes()).is_err(), "{size}");
        }
    }

    #[test]
    fn fetches_from_a_local_server() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for reply in [
                &b"HTTP/1.1 301 Moved\r\nLocation: /moved\r\n\r\n"[..],
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok",
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).unwrap();
                stream.write_all(reply).unwrap();
            }
        });
        assert_eq!(fetch(&Request::get(&url)).unwrap(), b"ok");
    }

    #[test]
    fn an_answer_without_end_is_cut_off() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let sent = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0u8; 1024]).unwrap();
            let piece = vec![0; 1 << 20];
            (0..200)
                .take_while(|_| stream.write_all(&piece).is_ok())
                .count()
        });
        let refused = fetch(&Request::get(&url)).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::FileTooLarge);
        assert!(sent.join().unwrap() < 200);
    }
}
