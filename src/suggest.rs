//! Settings ▸ General «Suggest file names» (macOS 27): names offered while an item is renamed, from the file's
//! content and the names of the other files in its folder. Finder asks an Apple Intelligence model; Fushi keeps
//! what can be read locally: a text file's own title, and the next name of a numbered series beside it.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::ops::split_extension;

/// Finder's drop-down holds a couple of names (MacStories, macOS 27 review).
const SHOWN: usize = 3;
/// A title past this is cut at a word, as a name should stay readable in the icon view.
const TITLE_CHARACTERS: usize = 60;
/// Enough of a file for its first lines; a rename never waits on a large read.
const READ_BYTES: u64 = 8 * 1024;

/// The names to offer for `path`, none of them its own name or a sibling's.
pub fn names(path: &Path, is_dir: bool, siblings: &[String]) -> Vec<String> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let extension = split_extension(&name, is_dir).1.to_owned();
    let titled = (!is_dir)
        .then(|| head(path))
        .flatten()
        .and_then(|text| title(&text, &extension))
        .map(|title| format!("{title}{extension}"));
    let mut offered: Vec<String> = Vec::new();
    for candidate in titled
        .into_iter()
        .chain(next_in_series(siblings, &extension))
    {
        if candidate != name && !siblings.contains(&candidate) && !offered.contains(&candidate) {
            offered.push(candidate);
        }
    }
    offered.truncate(SHOWN);
    offered
}

fn head(path: &Path) -> Option<String> {
    // A FIFO or device would block the UI thread until a writer comes.
    std::fs::metadata(path)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(READ_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    let text = String::from_utf8_lossy(&bytes);
    // A binary file is no text to title from.
    (!text.contains('\u{0}') && text.chars().filter(|c| *c == '\u{fffd}').count() < 4)
        .then(|| text.into_owned())
}

/// A text's own title: an HTML `<title>`, else its first line with any Markdown heading marks, cut to a name.
pub fn title(text: &str, extension: &str) -> Option<String> {
    let html = matches!(extension, ".html" | ".htm" | ".xhtml");
    let raw = match html {
        true => {
            // ASCII-only lowering keeps the byte offsets of `text`.
            let lower = text.to_ascii_lowercase();
            let start = lower.find("<title>")? + "<title>".len();
            let end = start + lower[start..].find("</title>")?;
            text.get(start..end)?.to_owned()
        }
        false => text
            .lines()
            .map(|line| line.trim().trim_start_matches('#').trim())
            .find(|line| !line.is_empty())?
            .to_owned(),
    };
    let words: Vec<&str> = raw
        .split(|c: char| c.is_whitespace() || c == '/' || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    let mut title = String::new();
    for word in words {
        let grown = title.chars().count() + word.chars().count() + usize::from(!title.is_empty());
        if grown > TITLE_CHARACTERS && !title.is_empty() {
            break;
        }
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(word);
    }
    let title = title.trim_start_matches('.').trim().to_owned();
    (!title.is_empty()).then_some(title)
}

/// The next name of the folder's commonest numbered series with `extension`: «Informe 3.txt» after «Informe 1.txt»
/// and «Informe 2.txt», its digits padded as theirs.
pub fn next_in_series(siblings: &[String], extension: &str) -> Option<String> {
    let mut series: Vec<(String, u64, usize, usize)> = Vec::new();
    for sibling in siblings {
        let Some(stem) = sibling
            .strip_suffix(extension)
            .filter(|_| !extension.is_empty())
            .or((extension.is_empty() && !sibling.contains('.')).then_some(sibling.as_str()))
        else {
            continue;
        };
        let digits = stem.chars().rev().take_while(char::is_ascii_digit).count();
        if digits == 0 || digits == stem.len() {
            continue;
        }
        let (prefix, number) = stem.split_at(stem.len() - digits);
        let Ok(number) = number.parse::<u64>() else {
            continue;
        };
        match series.iter_mut().find(|(known, ..)| known == prefix) {
            Some(entry) => {
                entry.1 = entry.1.max(number);
                entry.2 += 1;
                entry.3 = entry.3.max(digits);
            }
            None => series.push((prefix.to_owned(), number, 1, digits)),
        }
    }
    let (prefix, last, _, width) = series
        .into_iter()
        .filter(|(_, _, count, _)| *count >= 2)
        .max_by_key(|(_, last, count, _)| (*count, *last))?;
    Some(format!("{prefix}{:0width$}{extension}", last + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names_of(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn a_markdown_heading_or_first_line_titles_the_file() {
        assert_eq!(
            title("\n# Viaje a Lima\nnotas", ".md").as_deref(),
            Some("Viaje a Lima")
        );
        assert_eq!(
            title("  hola mundo  \n", ".txt").as_deref(),
            Some("hola mundo")
        );
        assert_eq!(title("a/b\tc", ".txt").as_deref(), Some("a b c"));
        assert_eq!(title("\n\n", ".txt"), None);
    }

    #[test]
    fn an_html_title_names_the_page_and_a_long_line_stops_at_a_word() {
        let page = "<html><head><TITLE>Informe anual</TITLE></head>";
        assert_eq!(title(page, ".html").as_deref(), Some("Informe anual"));
        // «İ» grows when lowercased; the title must still be found where it is.
        let turkish = "<p>İİİİ</p><title>Gezi</title>";
        assert_eq!(title(turkish, ".html").as_deref(), Some("Gezi"));
        let long = "palabra ".repeat(20);
        let cut = title(&long, ".txt").unwrap();
        assert!(cut.chars().count() <= TITLE_CHARACTERS && cut.ends_with("palabra"));
    }

    #[test]
    fn the_next_name_of_a_numbered_series_keeps_its_padding_and_extension() {
        let siblings = names_of(&["Informe 01.txt", "Informe 02.txt", "foto.png", "Otro 7.txt"]);
        assert_eq!(
            next_in_series(&siblings, ".txt").as_deref(),
            Some("Informe 03.txt")
        );
        assert_eq!(next_in_series(&siblings, ".png"), None);
        let folders = names_of(&["Semana 1", "Semana 2", "Semana 3"]);
        assert_eq!(next_in_series(&folders, "").as_deref(), Some("Semana 4"));
    }

    #[test]
    fn offered_names_skip_the_own_name_and_those_taken() {
        let dir = std::env::temp_dir().join(format!("fushi-suggest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("untitled.txt");
        std::fs::write(&file, "Lista de compras\nleche").unwrap();
        let siblings = names_of(&["Lista de compras.txt", "Nota 1.txt", "Nota 2.txt"]);
        assert_eq!(
            names(&file, false, &siblings),
            vec!["Nota 3.txt".to_string()]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
