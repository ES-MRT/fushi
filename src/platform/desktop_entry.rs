//! KDE service menus and xdg-terminal-exec's list; the entries themselves are ctappearance's.

use std::path::PathBuf;

pub use ctappearance::desktop_entry::{DesktopEntry, split};

use crate::platform::xdg;

/// The desktop file IDs of an `xdg-terminals.list`, in order: `#` lines skipped, `-id` (kept out of the fallback)
/// skipped, `+id` taken as `id`, and an `id:action` taken as its entry.
// shortcut: an entry's action is dropped and the terminal's main Exec runs; honor `:action` if a list names one.
pub fn terminal_list(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with('-'))
        .map(|line| {
            let id = line.strip_prefix('+').unwrap_or(line);
            id.split_once(':').map_or(id, |(id, _)| id).to_owned()
        })
        .collect()
}

/// A KDE service menu (`Type=Service` with `MimeType` and `Actions`, which Dolphin reads from `kio/servicemenus`):
/// its MIME patterns and one launchable entry per `[Desktop Action x]`, its id `file#x`.
pub fn service_menu(
    id: &str,
    path: PathBuf,
    contents: &str,
    languages: &[String],
) -> Option<(Vec<String>, Vec<DesktopEntry>)> {
    let groups = xdg::key_file(contents);
    let group = xdg::group(&groups, "Desktop Entry")?;
    if group.get("Type") != Some("Service") || group.flag("Hidden") {
        return None;
    }
    let mimes = xdg::list(group.get("MimeType")?, ';');
    let actions = xdg::list(group.get("Actions")?, ';')
        .into_iter()
        .filter_map(|action| {
            let found = xdg::group(&groups, &format!("Desktop Action {action}"))?;
            Some(DesktopEntry {
                id: format!("{id}#{action}"),
                path: path.clone(),
                name: found.localized("Name", languages).map(xdg::unescape)?,
                exec: found.get("Exec").map(xdg::unescape)?,
                icon: found.get("Icon").map(xdg::unescape),
                ..DesktopEntry::default()
            })
        })
        .collect();
    Some((mimes, actions))
}

/// Whether a service menu's `MimeType` patterns take `mime`: the type itself, `group/*`, `all/all`, or `all/allfiles`
/// for anything but a folder.
pub fn mime_matches(patterns: &[String], mime: &str) -> bool {
    patterns.iter().any(|pattern| match pattern.as_str() {
        "all/all" => true,
        "all/allfiles" => mime != "inode/directory",
        _ => {
            pattern == mime
                || pattern
                    .strip_suffix("/*")
                    .is_some_and(|group| mime.split('/').next() == Some(group))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_menu_gives_one_entry_per_action_and_matches_its_types() {
        let file = "[Desktop Entry]\nType=Service\nMimeType=image/*;application/pdf;\nActions=rotate;shrink\n\n\
                    [Desktop Action rotate]\nName=Rotate\nName[es]=Girar\nIcon=object-rotate-right\n\
                    Exec=convert -rotate 90 %f %f\n\n[Desktop Action shrink]\nName=Shrink\nExec=shrink %F\n";
        let (mimes, actions) = service_menu(
            "tools.desktop",
            PathBuf::from("/s/tools.desktop"),
            file,
            &["es".into()],
        )
        .unwrap();
        assert_eq!(actions.len(), 2);
        assert_eq!(
            (actions[0].id.as_str(), actions[0].name.as_str()),
            ("tools.desktop#rotate", "Girar")
        );
        assert_eq!(
            actions[1].command_lines(&[PathBuf::from("/a.png")]).len(),
            1
        );
        assert!(mime_matches(&mimes, "image/png"));
        assert!(mime_matches(&mimes, "application/pdf"));
        assert!(!mime_matches(&mimes, "text/plain"));
        assert!(mime_matches(&["all/allfiles".into()], "text/plain"));
        assert!(!mime_matches(&["all/allfiles".into()], "inode/directory"));
        let app = "[Desktop Entry]\nType=Application\nMimeType=image/*;\nActions=a\n";
        assert_eq!(service_menu("app.desktop", PathBuf::new(), app, &[]), None);
    }

    #[test]
    fn terminal_list_reads_ids_and_skips_comments_and_excluded_entries() {
        let list = "# mine\n+foot.desktop\n-xterm.desktop\n\nkitty.desktop:new-window\n";
        assert_eq!(terminal_list(list), ["foot.desktop", "kitty.desktop"]);
    }
}
