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

#[cfg(test)]
mod tests {
    use super::*;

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
