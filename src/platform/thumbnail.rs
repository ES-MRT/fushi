use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::platform::{desktop_entry, xdg};

// The Thumbnail Managing Standard 0.9.0's flavors and the pixels each holds (docs/linux-integration.md §4).
const FLAVORS: [(&str, u32); 4] = [
    ("normal", 128),
    ("large", 256),
    ("x-large", 512),
    ("xx-large", 1024),
];
const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The flavor dir and its pixels for a request of `pixels`: the smallest that covers it, else the largest.
pub fn flavor(pixels: u32) -> (&'static str, u32) {
    FLAVORS
        .into_iter()
        .find(|(_, size)| *size >= pixels)
        .unwrap_or(FLAVORS[FLAVORS.len() - 1])
}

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

/// An opaque white PNG `width` × `height` pixels: a blank page of those proportions.
pub fn blank_page(width: u32, height: u32) -> Vec<u8> {
    let mut pixels = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    // Each scanline: filter type 0, then its RGB pixels.
    let row = [&[0u8][..], &vec![255; 3 * width as usize]].concat();
    let _ = pixels.write_all(&row.repeat(height as usize));
    let header = [
        &width.to_be_bytes()[..],
        &height.to_be_bytes(),
        &[8, 2, 0, 0, 0],
    ]
    .concat();
    [
        SIGNATURE,
        &chunk(b"IHDR", &header),
        &chunk(b"IDAT", &pixels.finish().unwrap_or_default()),
        &chunk(b"IEND", &[]),
    ]
    .concat()
}

/// The file name the spec gives `uri`'s thumbnail in every flavor and in `fail/`: the MD5 of the URI.
pub fn name(uri: &str) -> String {
    let hex: String = md5(uri.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{hex}.png")
}

/// The files that may hold `uri`'s thumbnail under the cache dir, from the flavor that covers `pixels` up.
pub fn candidates(cache: &Path, uri: &str, pixels: u32) -> Vec<PathBuf> {
    let name = name(uri);
    let first = flavor(pixels).1;
    FLAVORS
        .iter()
        .filter(|(_, size)| *size >= first)
        .map(|(flavor, _)| cache.join("thumbnails").join(flavor).join(&name))
        .collect()
}

/// Whether a cached thumbnail, or a failure record, stands for `uri` as last modified at `mtime` (seconds since
/// the epoch): the spec's `Thumb::URI` and `Thumb::MTime` must both match, else it is stale.
pub fn is_current(png: &[u8], uri: &str, mtime: &str) -> bool {
    text(png, "Thumb::URI") == Some(uri) && text(png, "Thumb::MTime") == Some(mtime)
}

/// The text of the PNG `tEXt` chunk `key`, where the spec keeps `Thumb::URI` and `Thumb::MTime`.
pub fn text<'a>(png: &'a [u8], key: &str) -> Option<&'a str> {
    let mut rest = png.strip_prefix(SIGNATURE)?;
    while rest.len() >= 12 {
        let length = u32::from_be_bytes(rest[..4].try_into().ok()?) as usize;
        let data = rest.get(8..8 + length)?;
        if &rest[4..8] == b"tEXt"
            && let Some(value) = data
                .strip_prefix(key.as_bytes())
                .and_then(|after| after.strip_prefix(b"\0"))
        {
            return std::str::from_utf8(value).ok();
        }
        rest = rest.get(12 + length..)?;
    }
    None
}

/// `png` with `Thumb::URI` and `Thumb::MTime` as `tEXt` chunks right after its header; None if it is no PNG.
pub fn with_keys(png: &[u8], uri: &str, mtime: &str) -> Option<Vec<u8>> {
    // The signature and the IHDR chunk, which must come first (PNG spec, 5.6).
    let header = SIGNATURE.len() + 25;
    if png.get(12..16) != Some(b"IHDR") || !png.starts_with(SIGNATURE) || png.len() < header {
        return None;
    }
    Some(
        [
            &png[..header],
            &chunk(b"tEXt", &[b"Thumb::URI\0", uri.as_bytes()].concat()),
            &chunk(b"tEXt", &[b"Thumb::MTime\0", mtime.as_bytes()].concat()),
            &png[header..],
        ]
        .concat(),
    )
}

/// A PDF's page count from poppler's `pdfinfo` output (its `Pages:` line).
pub fn pdf_pages(info: &str) -> Option<u32> {
    info.lines()
        .find_map(|line| line.strip_prefix("Pages:"))?
        .trim()
        .parse()
        .ok()
}

/// The spec's failure record for `uri`: a 1×1 transparent PNG with its keys, kept under `fail/<app>/`.
pub fn failure(uri: &str, mtime: &str) -> Vec<u8> {
    let mut pixel = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    // One scanline: filter type 0, then one RGBA pixel.
    let _ = pixel.write_all(&[0; 5]);
    let png = [
        SIGNATURE,
        &chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]),
        &chunk(b"IDAT", &pixel.finish().unwrap_or_default()),
        &chunk(b"IEND", &[]),
    ]
    .concat();
    with_keys(&png, uri, mtime).unwrap_or(png)
}

fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(data);
    [
        &(data.len() as u32).to_be_bytes()[..],
        kind,
        data,
        &crc.finalize().to_be_bytes(),
    ]
    .concat()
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

// RFC 1321, section 3: the spec names a thumbnail by the MD5 of its URI.
fn md5(message: &[u8]) -> [u8; 16] {
    const SHIFTS: [u32; 16] = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];
    let sines: Vec<u32> = (1..=64)
        .map(|i| (f64::from(i).sin().abs() * 4_294_967_296.0) as u32)
        .collect();
    let mut padded = message.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&((message.len() as u64).wrapping_mul(8)).to_le_bytes());
    let mut state: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for block in padded.as_chunks::<64>().0 {
        let words: Vec<u32> = block
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word))
            .collect();
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (mix, index) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let sum = mix
                .wrapping_add(a)
                .wrapping_add(sines[i])
                .wrapping_add(words[index]);
            (a, d, c) = (d, c, b);
            b = b.wrapping_add(sum.rotate_left(SHIFTS[(i / 16) * 4 + i % 4]));
        }
        for (word, add) in state.iter_mut().zip([a, b, c, d]) {
            *word = word.wrapping_add(add);
        }
    }
    let mut digest = [0u8; 16];
    for (chunk, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        *chunk = word.to_le_bytes();
    }
    digest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_page_has_its_size() {
        assert_eq!(bk::symbol::pixel_size(&blank_page(3, 4)), Some((3, 4)));
    }

    #[test]
    fn pdfinfo_gives_the_page_count() {
        let info =
            "Producer:        GPL Ghostscript 10.05\nPages:           4\nEncrypted:       no\n";
        assert_eq!(pdf_pages(info), Some(4));
        assert_eq!(
            pdf_pages("Syntax Error: Couldn't find trailer dictionary\n"),
            None
        );
    }

    #[test]
    fn a_page_keeps_its_lines_at_the_top_left() {
        let page = page_text("año\tuno\ndos dos dos\n", 3, 6, (1, 2));
        assert_eq!(
            page,
            "año \ndos do\n\n\u{2007}\u{2007}\u{2007}\u{2007}\u{2007}\u{2007}"
        );
    }

    fn hex(message: &str) -> String {
        md5(message.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    #[test]
    fn md5_matches_the_test_suite_of_rfc_1321() {
        assert_eq!(hex(""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex("a"), "0cc175b9c0f1b6a831c399e269772661");
        assert_eq!(hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(hex("message digest"), "f96b697d7cb7938d525a2f31aaf161d0");
        assert_eq!(
            hex("abcdefghijklmnopqrstuvwxyz"),
            "c3fcd3d76192e4007dfb496cca67e13b"
        );
        assert_eq!(
            hex(&"1234567890".repeat(8)),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
    }

    #[test]
    fn candidates_start_at_the_flavor_that_covers_the_pixels() {
        let files = candidates(Path::new("/c"), "file:///home/a/b.png", 200);
        let name = format!("{}.png", hex("file:///home/a/b.png"));
        assert_eq!(files.len(), 3);
        assert_eq!(files[0], Path::new("/c/thumbnails/large").join(&name));
        assert_eq!(files[2], Path::new("/c/thumbnails/xx-large").join(&name));
        assert_eq!(candidates(Path::new("/c"), "x", 4096).len(), 1);
        assert_eq!(flavor(1), ("normal", 128));
        assert_eq!(flavor(129), ("large", 256));
        assert_eq!(flavor(5000), ("xx-large", 1024));
    }

    #[test]
    fn text_reads_a_text_chunk_and_skips_the_others() {
        let png = [
            SIGNATURE,
            &chunk(b"IHDR", &[0; 13]),
            &chunk(b"tEXt", b"Thumb::URI\0file:///a"),
            &chunk(b"tEXt", b"Thumb::MTime\x001700000000"),
            &chunk(b"IEND", &[]),
        ]
        .concat();
        assert_eq!(text(&png, "Thumb::MTime"), Some("1700000000"));
        assert_eq!(text(&png, "Thumb::URI"), Some("file:///a"));
        assert_eq!(text(&png, "Thumb::Size"), None);
        assert_eq!(text(b"not a png", "Thumb::URI"), None);
    }

    #[test]
    fn a_chunk_ends_with_the_crc_of_its_kind_and_data() {
        // The IEND chunk is the same in every PNG (PNG spec, 11.2.5).
        assert_eq!(chunk(b"IEND", &[]), b"\0\0\0\0IEND\xae\x42\x60\x82");
    }

    #[test]
    fn the_cache_is_current_only_for_the_same_uri_and_mtime() {
        let png = [SIGNATURE, &chunk(b"IHDR", &[0; 13]), &chunk(b"IEND", &[])].concat();
        let keyed = with_keys(&png, "file:///a", "17").unwrap();
        assert_eq!(&keyed[12..16], b"IHDR");
        assert!(is_current(&keyed, "file:///a", "17"));
        assert!(!is_current(&keyed, "file:///a", "18"));
        assert!(!is_current(&keyed, "file:///b", "17"));
        assert!(!is_current(&png, "file:///a", "17"));
        assert_eq!(with_keys(b"not a png", "file:///a", "17"), None);
        let failed = failure("file:///a", "17");
        assert_eq!(&failed[12..16], b"IHDR");
        assert!(is_current(&failed, "file:///a", "17"));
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
