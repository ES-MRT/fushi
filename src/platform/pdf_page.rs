use std::ffi::OsString;
use std::path::Path;
use std::process::Child;
use std::time::{Duration, Instant};

use simple::thumbnailing::pdf::Document;

/// The hidden subcommand that renders a PDF page in a child process, so a hostile file cannot reach the window:
/// `fushi --render-pdf FILE PAGE PIXELS OUT` writes the page's PNG to OUT and prints the page count.
pub const RENDER_PDF: &str = "--render-pdf";
// A child that hangs is killed, so the queue moves on.
const TIMEOUT: Duration = Duration::from_secs(30);
// A hostile file that asks for gigabytes fails in the child, not in the desktop's memory.
const MEMORY: libc::rlim_t = 1 << 30;

/// The child's side of `RENDER_PDF`: its exit code.
pub fn render(arguments: &[String]) -> i32 {
    let [input, index, pixels, output] = arguments else {
        return 2;
    };
    let limit = libc::rlimit {
        rlim_cur: MEMORY,
        rlim_max: MEMORY,
    };
    // macOS refuses a cap below the address space it already maps, so there only the timeout bounds the child.
    // SAFETY: `limit` is a valid rlimit that outlives the call.
    let _ = unsafe { libc::setrlimit(libc::RLIMIT_AS, &limit) };
    let (Ok(index), Ok(pixels)) = (index.parse::<usize>(), pixels.parse::<u32>()) else {
        return 2;
    };
    let rendered = std::fs::read(input).ok().and_then(|bytes| {
        let document = Document::new(&bytes).ok()?;
        let png = document.page(index)?.thumbnail(pixels).ok()?;
        std::fs::write(output, png).ok()?;
        Some(document.page_count())
    });
    match rendered {
        Some(pages) => {
            println!("{pages}");
            0
        }
        None => 1,
    }
}

/// The arguments of `RENDER_PDF` for page `index` (from 0) of `input`, its longer side `pixels`.
pub fn arguments(input: &Path, index: u32, pixels: u32, output: &Path) -> Vec<OsString> {
    vec![
        RENDER_PDF.into(),
        input.into(),
        index.to_string().into(),
        pixels.to_string().into(),
        output.into(),
    ]
}

/// Waits for `child` up to `TIMEOUT`, killing it past that; true when it exits successfully.
pub fn finished(child: &mut Child) -> bool {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    }
}
