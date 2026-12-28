use std::io;

use super::Ask;

/// What `gio mount` waits for at the end of `output`, in the C locale (GLib's `gio-tool-mount.c`, linux-integration.md §11):
/// a field (`User [ana]: `, `Domain: `, `Password: `) or a numbered choice ending in `Choice: `. None while it writes.
pub fn waiting_for(output: &str) -> Option<Ask> {
    let text = output.strip_suffix(": ")?;
    let (before, last) = text.rsplit_once('\n').unwrap_or(("", text));
    let lines: Vec<&str> = before
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if last == "Choice" {
        let choices: Vec<String> = lines
            .iter()
            .filter_map(|line| line.strip_prefix('[')?.split_once("] "))
            .map(|(_, choice)| choice.to_owned())
            .collect();
        let message = lines
            .iter()
            .filter(|line| !line.starts_with('['))
            .copied()
            .collect::<Vec<_>>()
            .join("\n");
        return (!choices.is_empty()).then_some(Ask::Choice { message, choices });
    }
    let (label, default) = match last
        .strip_suffix(']')
        .and_then(|rest| rest.split_once(" ["))
    {
        Some((label, default)) => (label, Some(default.to_owned())),
        None => (last, None),
    };
    ["User", "Domain", "Password"]
        .contains(&label)
        .then(|| Ask::Field {
            label: label.to_owned(),
            default,
        })
}

/// The folder of the GVfs FUSE dir a mount of `uri` gave: the one that names it whole, else the one in `after` that
/// `before` lacks, else the one that names its host (`sftp:host=example.org,user=ana`, `smb-share:server=nas,share=docs`).
pub fn share_for(uri: &str, before: &[String], after: &[String]) -> Option<String> {
    let (scheme, rest) = uri.split_once("://")?;
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (user, server) = match authority.rsplit_once('@') {
        Some((user, server)) => (Some(unescaped(user)), server),
        None => (None, authority),
    };
    let (host, port) = server.split_once(':').unwrap_or((server, ""));
    let path = format!("/{}", unescaped(path));
    let names_host = |keys: &[(&str, String)]| {
        find(keys, "host")
            .or_else(|| find(keys, "server"))
            .as_deref()
            == Some(host)
    };
    let whole = |name: &str| {
        let Some((kind, keys)) = spec(name).filter(|(_, keys)| names_host(keys)) else {
            return false;
        };
        let at = |key: &str| find(&keys, key).unwrap_or_default();
        let inside = |top: String| {
            path.strip_prefix(&top)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || top.ends_with('/'))
        };
        let top = match kind {
            "smb-share" => format!("/{}", at("share")),
            _ => at("prefix"),
        };
        kind.starts_with(scheme.trim_end_matches('s'))
            && (kind != "dav" || (at("ssl") == "true") == (scheme == "davs"))
            && user.as_ref().is_none_or(|user| *user == at("user"))
            && (port.is_empty() || port == at("port"))
            && inside(top)
    };
    after
        .iter()
        .find(|name| whole(name))
        .or_else(|| after.iter().find(|name| !before.contains(name)))
        .or_else(|| {
            after
                .iter()
                .find(|name| spec(name).is_some_and(|(_, keys)| names_host(&keys)))
        })
        .cloned()
}

// The keys of a GVfs mount spec folder name, their values unescaped: `sftp:host=nas,port=2222,user=ana` gives `sftp`
// and its pairs, and `prefix=%2Ffiles` is `/files` (GVfs `common/gmountspec.c`).
fn spec(name: &str) -> Option<(&str, Vec<(&str, String)>)> {
    let (kind, keys) = name.split_once(':')?;
    Some((
        kind,
        keys.split(',')
            .filter_map(|key| key.split_once('='))
            .map(|(key, value)| (key, unescaped(value)))
            .collect(),
    ))
}

fn find(keys: &[(&str, String)], wanted: &str) -> Option<String> {
    keys.iter()
        .find(|(key, _)| *key == wanted)
        .map(|(_, value)| value.clone())
}

fn unescaped(text: &str) -> String {
    bk::portal::file_path(&format!("file:///{text}")).map_or_else(
        || text.to_owned(),
        |path| path.to_string_lossy()[1..].to_owned(),
    )
}

/// The name a share folder shows, as Finder names a server's volume: a cloud account's service, an SMB share's name,
/// else its host.
pub fn share_label(name: &str) -> Option<String> {
    let (kind, keys) = spec(name)?;
    if kind == "onedrive" {
        return Some("OneDrive".to_owned());
    }
    ["share", "host", "server"]
        .iter()
        .find_map(|key| find(&keys, key))
}

/// The bytes the last line of `gio copy --progress` counts in the C locale (GLib's `gio-tool-copy.c`), rounded as
/// `g_format_size` writes them: "Copied 262.1 kB out of 3.0 MB (…)".
pub fn copied(output: &str) -> Option<u64> {
    let mut words = output.rsplit_once("Copied ")?.1.split_whitespace();
    let number: f64 = words.next()?.parse().ok()?;
    let unit = match words.next()? {
        "byte" | "bytes" => 1.0,
        "kB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        _ => return None,
    };
    Some((number * unit) as u64)
}

/// Why `gio copy`, `gio mount` or `gio rename` failed, from its error output in the C locale (`gio: URI: message`,
/// `gio: message`). A server with no room left answers 507 Insufficient Storage, and OneDrive in its own words, which
/// GVfs hands on as text.
pub fn copy_error(output: &str) -> io::Error {
    let line = output.lines().rfind(|line| line.starts_with("gio: "));
    let message = line.map_or(output.trim(), |line| {
        let message = line.trim_start_matches("gio: ");
        match message.split_once(": ") {
            Some((uri, message)) if uri.contains("://") => message,
            _ => message,
        }
    });
    match message {
        _ if ["Insufficient Storage", "Insufficient Space", "No space"]
            .iter()
            .any(|full| message.contains(full)) =>
        {
            io::ErrorKind::StorageFull.into()
        }
        // The top of a OneDrive account holds its drives and takes nothing else.
        _ if message == "Operation not supported" => io::ErrorKind::PermissionDenied.into(),
        _ if message.contains("same name already exists") => io::ErrorKind::AlreadyExists.into(),
        // GVfs has no reason to give when the server went away midway or refused the password.
        _ if message.contains("(null)") => io::ErrorKind::ConnectionAborted.into(),
        _ => io::Error::other(message.to_owned()),
    }
}

/// What `gio list -a standard::display-name,standard::target-uri` prints: each entry's display name and target URI.
/// A value runs to the next attribute, so names keep their spaces; an entry with no target is left out.
pub fn network_entries(output: &str) -> Vec<(String, String)> {
    const NAME: &str = "standard::display-name=";
    const TARGET: &str = "standard::target-uri=";
    output
        .lines()
        .filter_map(|line| {
            let attributes = line.splitn(4, '\t').nth(3)?;
            let value = |key: &str| {
                let rest = &attributes[attributes.find(key)? + key.len()..];
                let end = [NAME, TARGET]
                    .iter()
                    .filter_map(|next| rest.find(&format!(" {next}")))
                    .min()
                    .unwrap_or(rest.len());
                Some(rest[..end].to_owned())
            };
            Some((value(NAME)?, value(TARGET)?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEXTCLOUD: &str =
        "dav:host=example.org,ssl=true,user=ana%40example.org,prefix=%2Fremote.php%2Fwebdav";

    #[test]
    fn an_accounts_uri_finds_its_own_share_among_others_of_its_host() {
        let shares = [
            "sftp:host=example.org,user=ana",
            "dav:host=example.org,ssl=true,user=eva,prefix=%2Fremote.php%2Fwebdav",
            "dav:host=example.org,ssl=false,user=ana%40example.org,prefix=%2Fremote.php%2Fwebdav",
            NEXTCLOUD,
            "onedrive:host=example.org,user=ana",
            "smb-share:server=nas,share=docs",
            "smb-share:server=nas,share=mis%20docs",
        ]
        .map(str::to_owned);
        for (uri, share) in [
            ("davs://ana%40example.org@example.org/remote.php/webdav", 3),
            (
                "davs://ana%40example.org@example.org/remote.php/webdav/Fotos",
                3,
            ),
            ("onedrive://ana@example.org/", 4),
            ("smb://nas/docs", 5),
            ("smb://nas/mis%20docs/a", 6),
            ("sftp://example.org", 0),
        ] {
            let found = share_for(uri, &shares, &shares);
            assert_eq!(found.as_ref(), Some(&shares[share]), "{uri}");
        }
    }

    #[test]
    fn gio_copy_tells_its_bytes_and_why_it_failed() {
        let output = "\r\u{1b}[KCopied 5 bytes (average: 6.0 kB/s)\r\u{1b}[KCopied 262.1\u{a0}kB out of 3.0\u{a0}MB (4 bytes/s)";
        assert_eq!(copied(output), Some(262_100));
        assert_eq!(copied(""), None);
        let failed =
            |message: &str| copy_error(&format!("gio: file:///home/ana/a%20b: {message}\n"));
        let full = failed("HTTP Error: Insufficient Storage");
        assert_eq!(full.kind(), io::ErrorKind::StorageFull);
        let cut = failed("HTTP Error: (null)");
        assert_eq!(cut.kind(), io::ErrorKind::ConnectionAborted);
        assert_eq!(failed("Not: found").to_string(), "Not: found");
        let full = copy_error("gio: onedrive://ana@example.org/a: Insufficient Space Available\n");
        assert_eq!(full.kind(), io::ErrorKind::StorageFull);
        let taken = copy_error("gio: An item with the same name already exists under the parent\n");
        assert_eq!(taken.kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn network_entries_keep_names_with_spaces_and_leave_out_entries_without_a_target() {
        let output = "smb-root\t0\t(mountable)\tstandard::display-name=Windows Network standard::target-uri=smb:///\n\
                      nas.local\t0\t(shortcut)\tstandard::target-uri=sftp://nas.local/ standard::display-name=NAS de casa\n\
                      lost\t0\t(regular)\tstandard::display-name=Nothing\n";
        assert_eq!(
            network_entries(output),
            vec![
                ("Windows Network".to_owned(), "smb:///".to_owned()),
                ("NAS de casa".to_owned(), "sftp://nas.local/".to_owned()),
            ]
        );
    }

    #[test]
    fn a_share_folder_gives_its_name() {
        for (name, label) in [
            ("sftp:host=127.0.0.1,port=2222,user=root", "127.0.0.1"),
            ("smb-share:server=nas,share=mis%20docs,user=ana", "mis docs"),
            (NEXTCLOUD, "example.org"),
            ("onedrive:host=example.org,user=ana", "OneDrive"),
        ] {
            assert_eq!(share_label(name).as_deref(), Some(label));
        }
        assert_eq!(share_label("not a share"), None);
    }

    #[test]
    fn gio_mount_waits_for_a_field_or_a_choice() {
        let asked = "Authentication Required\nEnter user and password for share “docs” on “nas”:\nUser [ana]: ";
        assert_eq!(
            waiting_for(asked),
            Some(Ask::Field {
                label: "User".into(),
                default: Some("ana".into())
            })
        );
        assert_eq!(
            waiting_for("Password: "),
            Some(Ask::Field {
                label: "Password".into(),
                default: None
            })
        );
        let question = "Can’t verify the identity of “nas”.\nThe fingerprint is 9c:…\n[1] Log In Anyway\n[2] Cancel\nChoice: ";
        assert_eq!(
            waiting_for(question),
            Some(Ask::Choice {
                message: "Can’t verify the identity of “nas”.\nThe fingerprint is 9c:…".into(),
                choices: vec!["Log In Anyway".into(), "Cancel".into()]
            })
        );
        assert_eq!(waiting_for("Authentication Required\n"), None);
        assert_eq!(waiting_for("Error: no such host: "), None);
    }

    #[test]
    fn the_share_is_the_new_folder_else_the_one_naming_the_host() {
        let before = vec!["ftp:host=old.example".to_owned()];
        let after = vec![
            "ftp:host=old.example".to_owned(),
            "sftp:host=nas,port=2222,user=ana".to_owned(),
        ];
        assert_eq!(
            share_for("sftp://ana@nas:2222/home", &before, &after).as_deref(),
            Some("sftp:host=nas,port=2222,user=ana")
        );
        let mounted = vec!["smb-share:server=nas,share=docs".to_owned()];
        assert_eq!(
            share_for("smb://nas/docs", &mounted, &mounted).as_deref(),
            Some("smb-share:server=nas,share=docs")
        );
        assert_eq!(share_for("smb://other/docs", &mounted, &mounted), None);
    }
}
