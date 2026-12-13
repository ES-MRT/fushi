use std::path::{Path, PathBuf};

pub use ctappearance::xdg::{group, key_file, list, locales, unescape};

/// The `XDG_*_DIR` entries of a `user-dirs.dirs` file, as (`DESKTOP`, path); a folder set to `$HOME` is disabled and left out.
pub fn user_dirs(contents: &str, home: &Path) -> Vec<(String, PathBuf)> {
    contents
        .lines()
        .filter_map(|line| {
            let (key, value) = line.trim().split_once('=')?;
            let name = key.strip_prefix("XDG_")?.strip_suffix("_DIR")?;
            let value = value.strip_prefix('"')?.strip_suffix('"')?;
            // xdg-user-dirs-update writes `\`, `"`, `$` and `` ` `` with a backslash before them, as the shell reads it.
            let mut escaped = false;
            let value: String = value
                .chars()
                .filter(|&c| {
                    let kept = escaped || c != '\\';
                    escaped = !escaped && c == '\\';
                    kept
                })
                .collect();
            let path = match value.strip_prefix("$HOME") {
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None if value.starts_with('/') => PathBuf::from(value),
                None => return None,
            };
            (path != home).then(|| (name.to_owned(), path))
        })
        .collect()
}

/// The unescaped value of an XML attribute.
pub fn attribute(element: &quick_xml::events::BytesStart, name: &[u8]) -> Option<String> {
    element
        .attributes()
        .flatten()
        .find(|attribute| attribute.key.as_ref() == name)
        .and_then(|attribute| {
            attribute
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()
        })
        .map(|value| value.into_owned())
}

/// The text of an XML entity reference: `&#233;`, `&#xE9;` or one of the five named ones.
pub fn entity(reference: &quick_xml::events::BytesRef) -> Option<String> {
    match reference.resolve_char_ref().ok()? {
        Some(char) => Some(char.to_string()),
        None => quick_xml::escape::unescape(&format!("&{};", reference.decode().ok()?))
            .ok()
            .map(|text| text.into_owned()),
    }
}

/// `contents` with `key` of `group` set to `value`, or removed for None; a missing group is added at the end.
pub fn set_key(contents: &str, group: &str, key: &str, value: Option<&str>) -> String {
    let header = format!("[{group}]");
    let entry = value.map(|value| format!("{key}={value}"));
    let mut current = String::new();
    let mut set = false;
    let mut lines = Vec::new();
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            current = trimmed.to_owned();
        }
        let same_key = trimmed
            .split_once('=')
            .is_some_and(|(name, _)| name.trim_end() == key);
        if current == header && same_key {
            continue;
        }
        lines.push(line.to_owned());
        if trimmed == header
            && let Some(entry) = &entry
        {
            lines.push(entry.clone());
            set = true;
        }
    }
    if let (false, Some(entry)) = (set, entry) {
        lines.extend([header, entry]);
    }
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// `PRETTY_HOSTNAME` of a machine-info(5) file, its shell quotes removed: the name hostnamed shows; none when unset.
pub fn pretty_hostname(contents: &str) -> Option<String> {
    let value = contents
        .lines()
        .find_map(|line| line.trim().strip_prefix("PRETTY_HOSTNAME="))?;
    let unquoted = ['"', '\'']
        .iter()
        .find_map(|&quote| value.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(value);
    (!unquoted.is_empty()).then(|| unquoted.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_key_replaces_adds_and_removes_one_key_of_one_group() {
        let file = "[Desktop Entry]\nIcon=folder-red\nName=Work\n[Other]\nIcon=x\n";
        let blue = set_key(file, "Desktop Entry", "Icon", Some("folder-blue"));
        assert_eq!(
            blue,
            "[Desktop Entry]\nIcon=folder-blue\nName=Work\n[Other]\nIcon=x\n"
        );
        let none = set_key(file, "Desktop Entry", "Icon", None);
        assert_eq!(none, "[Desktop Entry]\nName=Work\n[Other]\nIcon=x\n");
        assert_eq!(
            set_key("", "Desktop Entry", "Icon", Some("folder-red")),
            "[Desktop Entry]\nIcon=folder-red\n"
        );
    }

    #[test]
    fn pretty_hostname_reads_the_quoted_or_bare_name() {
        let file = "# hostnamed\nICON_NAME=computer-laptop\nPRETTY_HOSTNAME=\"Ana's Laptop\"\n";
        assert_eq!(pretty_hostname(file), Some("Ana's Laptop".to_owned()));
        assert_eq!(
            pretty_hostname("PRETTY_HOSTNAME=box"),
            Some("box".to_owned())
        );
        assert_eq!(pretty_hostname("PRETTY_HOSTNAME=\"\"\nCHASSIS=vm"), None);
    }

    #[test]
    fn reads_home_relative_and_absolute_dirs_and_skips_disabled_ones() {
        let file = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_MUSIC_DIR=\"/srv/music\"\nXDG_TEMPLATES_DIR=\"$HOME/\"\nXDG_VIDEOS_DIR=relative\nXDG_PUBLICSHARE_DIR=\"$HOME/My \\\"Mix\\\" \\\\ \\$5\"\n";
        let dirs = user_dirs(file, Path::new("/home/ana"));
        assert_eq!(
            dirs,
            vec![
                ("DESKTOP".to_owned(), PathBuf::from("/home/ana/Desktop")),
                ("MUSIC".to_owned(), PathBuf::from("/srv/music")),
                (
                    "PUBLICSHARE".to_owned(),
                    PathBuf::from("/home/ana/My \"Mix\" \\ $5")
                ),
            ]
        );
    }
}
