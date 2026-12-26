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

/// The folder of the GVfs FUSE dir a mount added: the one in `after` that `before` lacks, else the one whose
/// mount spec names `uri`'s host (`sftp:host=example.org,user=ana`, `smb-share:server=nas,share=docs`).
pub fn share_for(uri: &str, before: &[String], after: &[String]) -> Option<String> {
    if let Some(added) = after.iter().find(|name| !before.contains(name)) {
        return Some(added.clone());
    }
    let authority = uri.split_once("://")?.1.split('/').next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    after
        .iter()
        .find(|name| {
            name.split_once(':').is_some_and(|(_, spec)| {
                spec.split(',')
                    .any(|key| key == format!("host={host}") || key == format!("server={host}"))
            })
        })
        .cloned()
}

// The keys of a GVfs mount spec folder name: `sftp:host=nas,port=2222,user=ana` gives `sftp` and its pairs.
fn spec(name: &str) -> Option<(&str, Vec<(&str, &str)>)> {
    let (kind, keys) = name.split_once(':')?;
    Some((
        kind,
        keys.split(',')
            .filter_map(|key| key.split_once('='))
            .collect(),
    ))
}

/// The name a share folder shows, as Finder names a server's volume: a cloud account's service, an SMB share's name,
/// else its host.
pub fn share_label(name: &str) -> Option<String> {
    let (kind, keys) = spec(name)?;
    if kind == "onedrive" {
        return Some("OneDrive".to_owned());
    }
    let find = |wanted: &str| {
        keys.iter()
            .find(|(key, _)| *key == wanted)
            .map(|(_, value)| value.to_string())
    };
    find("share")
        .or_else(|| find("host"))
        .or_else(|| find("server"))
}

/// The URI `gio mount -u` takes for a share folder: `sftp://ana@nas:2222/`, `smb://nas/docs`.
pub fn share_uri(name: &str) -> Option<String> {
    let (kind, keys) = spec(name)?;
    let find = |wanted: &str| {
        keys.iter()
            .find(|(key, _)| *key == wanted)
            .map(|(_, value)| *value)
    };
    let host = find("host").or_else(|| find("server"))?;
    let user = find("user").map_or_else(String::new, |user| format!("{user}@"));
    let port = find("port").map_or_else(String::new, |port| format!(":{port}"));
    let (scheme, path) = match kind {
        "smb-share" => ("smb", find("share")?.to_owned()),
        "dav" if find("ssl") == Some("true") => (
            "davs",
            find("prefix")
                .unwrap_or_default()
                .trim_start_matches('/')
                .to_owned(),
        ),
        "dav" => (
            "dav",
            find("prefix")
                .unwrap_or_default()
                .trim_start_matches('/')
                .to_owned(),
        ),
        other => (other, String::new()),
    };
    Some(format!("{scheme}://{user}{host}{port}/{path}"))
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
    fn a_share_folder_gives_its_name_and_its_uri() {
        let sftp = "sftp:host=127.0.0.1,port=2222,user=root";
        assert_eq!(share_label(sftp).as_deref(), Some("127.0.0.1"));
        assert_eq!(
            share_uri(sftp).as_deref(),
            Some("sftp://root@127.0.0.1:2222/")
        );
        let smb = "smb-share:server=nas,share=docs,user=ana";
        assert_eq!(share_label(smb).as_deref(), Some("docs"));
        assert_eq!(share_uri(smb).as_deref(), Some("smb://ana@nas/docs"));
        let dav = "dav:host=example.org,ssl=true,prefix=/files";
        assert_eq!(share_uri(dav).as_deref(), Some("davs://example.org/files"));
        let onedrive = "onedrive:host=example.org,user=ana";
        assert_eq!(share_label(onedrive).as_deref(), Some("OneDrive"));
        assert_eq!(
            share_uri(onedrive).as_deref(),
            Some("onedrive://ana@example.org/")
        );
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
