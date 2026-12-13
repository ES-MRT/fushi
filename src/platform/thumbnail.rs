use std::ffi::OsString;
use std::path::Path;

use crate::platform::{desktop_entry, xdg};

/// The first `lines` lines of `text`, each cut to `columns` characters, as a text thumbnail draws them; the first
/// `folded.0` lines lose their last `folded.1` columns, which the page's folded corner covers.
/// shortcut: BK's `overlay_text` centres its block, so blank lines and a last line of figure spaces as wide as
/// `columns` keep the text at the page's top left; give `overlay_text` an alignment if the edge drifts.
pub fn page_text(text: &str, lines: usize, columns: usize, folded: (usize, usize)) -> String {
    let mut page: Vec<String> = text
        .lines()
        .take(lines)
        .enumerate()
        .map(|(index, line)| {
            let room = match index < folded.0 {
                true => columns.saturating_sub(folded.1),
                false => columns,
            };
            line.replace('\t', "    ").chars().take(room).collect()
        })
        .collect();
    page.resize(lines, String::new());
    page.push("\u{2007}".repeat(columns));
    page.join("\n")
}

/// A `.thumbnailer` file's `[Thumbnailer Entry]`: the command and the MIME types it reads (Thumbnail Managing
/// Standard, "Thumbnailers").
pub struct Thumbnailer {
    pub try_exec: Option<String>,
    pub exec: Vec<String>,
    pub mime_types: Vec<String>,
}

impl Thumbnailer {
    pub fn parse(contents: &str) -> Option<Self> {
        let groups = xdg::key_file(contents);
        let entry = xdg::group(&groups, "Thumbnailer Entry")?;
        let exec = desktop_entry::split(&xdg::unescape(entry.get("Exec")?))?;
        (!exec.is_empty()).then(|| Self {
            try_exec: entry.get("TryExec").map(xdg::unescape),
            exec,
            mime_types: xdg::list(entry.get("MimeType").unwrap_or_default(), ';'),
        })
    }

    /// `Exec` with its codes filled: `%s` the size, `%u` the URI, `%i` the file, `%o` the PNG to write, `%%` a `%`.
    pub fn arguments(&self, size: u32, uri: &str, input: &Path, output: &Path) -> Vec<OsString> {
        self.exec
            .iter()
            .map(|arg| {
                let mut filled = OsString::new();
                let mut chars = arg.chars();
                while let Some(char) = chars.next() {
                    if char != '%' {
                        filled.push(char.encode_utf8(&mut [0; 4]));
                        continue;
                    }
                    match chars.next() {
                        Some('s') => filled.push(size.to_string()),
                        Some('u') => filled.push(uri),
                        Some('i') => filled.push(input),
                        Some('o') => filled.push(output),
                        Some('%') => filled.push("%"),
                        _ => {}
                    }
                }
                filled
            })
            .collect()
    }
}

/// The pixel count a PNG, JPEG, GIF, BMP or WebP header declares, read before decoding; None for another format or
/// a broken header.
pub fn declared_pixels(bytes: &[u8]) -> Option<u64> {
    let be = |at: usize, len: usize| {
        let field = bytes.get(at..at + len)?;
        Some(
            field
                .iter()
                .fold(0u64, |sum, byte| sum << 8 | u64::from(*byte)),
        )
    };
    let le = |at: usize, len: usize| {
        let field = bytes.get(at..at + len)?;
        Some(
            field
                .iter()
                .rev()
                .fold(0u64, |sum, byte| sum << 8 | u64::from(*byte)),
        )
    };
    let webp = bytes.get(..4) == Some(b"RIFF") && bytes.get(8..12) == Some(b"WEBP");
    let (width, height) = match bytes {
        [0x89, b'P', b'N', b'G', ..] => (be(16, 4)?, be(20, 4)?),
        [b'G', b'I', b'F', b'8', ..] => (le(6, 2)?, le(8, 2)?),
        // A bottom-up BMP stores its height negative.
        [b'B', b'M', ..] => (
            le(18, 4)?,
            u64::from((le(22, 4)? as u32 as i32).unsigned_abs()),
        ),
        [0xff, 0xd8, ..] => jpeg_size(bytes)?,
        _ if webp => match bytes.get(12..16)? {
            b"VP8 " => (le(26, 2)? & 0x3fff, le(28, 2)? & 0x3fff),
            b"VP8L" => ((le(21, 4)? & 0x3fff) + 1, (le(21, 4)? >> 14 & 0x3fff) + 1),
            b"VP8X" => (le(24, 3)? + 1, le(27, 3)? + 1),
            _ => return None,
        },
        _ => return None,
    };
    Some(width * height)
}

// JPEG segments run marker by marker up to the frame header (SOFn), which holds the height, then the width.
fn jpeg_size(bytes: &[u8]) -> Option<(u64, u64)> {
    let field = |at: usize| {
        Some(u64::from(u16::from_be_bytes([
            *bytes.get(at)?,
            *bytes.get(at + 1)?,
        ])))
    };
    let mut at = 2;
    loop {
        match *bytes.get(at..at + 2)? {
            [0xff, 0xff] => at += 1,
            [0xff, 0xc0..=0xcf] if ![0xc4, 0xc8, 0xcc].contains(&bytes[at + 1]) => {
                return Some((field(at + 7)?, field(at + 5)?));
            }
            [0xff, _] => at += 2 + field(at + 2)? as usize,
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_declares_its_pixels_in_its_header() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(40_000u32.to_be_bytes());
        png.extend(40_000u32.to_be_bytes());
        assert_eq!(declared_pixels(&png), Some(1_600_000_000));
        let jpeg = [
            0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0xff, 0xc2, 0, 17, 8, 0, 16, 0, 32,
        ];
        assert_eq!(declared_pixels(&jpeg), Some(16 * 32));
        assert_eq!(declared_pixels(b"GIF89a\x0a\0\x05\0"), Some(50));
        let mut bmp = vec![0; 26];
        bmp[..2].copy_from_slice(b"BM");
        bmp[18..22].copy_from_slice(&4i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-3i32).to_le_bytes());
        assert_eq!(declared_pixels(&bmp), Some(12));
        let webp = b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\0\0\0\0\x09\0\0\x04\0\0";
        assert_eq!(declared_pixels(webp), Some(50));
        assert_eq!(declared_pixels(b"<svg"), None);
    }

    #[test]
    fn a_page_keeps_its_lines_at_the_top_left() {
        let page = page_text("año\tuno\ndos dos dos\n", 3, 6, (1, 2));
        assert_eq!(
            page,
            "año \ndos do\n\n\u{2007}\u{2007}\u{2007}\u{2007}\u{2007}\u{2007}"
        );
    }

    #[test]
    fn a_thumbnailer_entry_fills_its_field_codes() {
        let entry = Thumbnailer::parse(
            "[Thumbnailer Entry]\nTryExec=gdk-pixbuf-thumbnailer\n\
             Exec=gdk-pixbuf-thumbnailer -s %s --input=%i \"%u\" %o 100%%\nMimeType=image/png;image/jpeg;\n",
        )
        .unwrap();
        assert_eq!(entry.try_exec.as_deref(), Some("gdk-pixbuf-thumbnailer"));
        assert_eq!(entry.mime_types, ["image/png", "image/jpeg"]);
        let arguments = entry.arguments(
            256,
            "file:///a%20b.png",
            Path::new("/a b.png"),
            Path::new("/t/o.png"),
        );
        assert_eq!(
            arguments,
            [
                "gdk-pixbuf-thumbnailer",
                "-s",
                "256",
                "--input=/a b.png",
                "file:///a%20b.png",
                "/t/o.png",
                "100%"
            ]
        );
        assert!(Thumbnailer::parse("[Desktop Entry]\nExec=x %o\n").is_none());
        assert!(Thumbnailer::parse("[Thumbnailer Entry]\nExec=\n").is_none());
    }
}
