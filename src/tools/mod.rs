//! The tools Fushi serves to AI clients over `org.malaysia.Tools1` (docs/linux-integration.md §16): the catalog,
//! the arguments and paths every tool reads, and the MCP results they answer with.

pub mod files;
pub mod windows;

use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use serde_json::{Map, Value, json};

static CATALOG: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("catalog.json")).unwrap_or_default());

/// `ListTools`: the MCP Tool objects, as JSON.
pub fn list() -> String {
    CATALOG["tools"].to_string()
}

/// `CallTool`: runs the tool `name` with the JSON object `arguments` and answers an MCP `CallToolResult`.
pub fn call(name: &str, arguments: &str) -> String {
    let arguments = match arguments.trim() {
        "" => "{}",
        text => text,
    };
    let result = match serde_json::from_str(arguments) {
        Ok(Value::Object(map)) => run(name, &Args(map)),
        _ => Err(message("bad-arguments")),
    };
    answer(result).to_string()
}

fn run(name: &str, args: &Args) -> Reply {
    match name {
        "front_location" => windows::front_location(),
        "selection" => windows::selection(args),
        "list_windows" => windows::list_windows(),
        "open_window" => windows::open_window(args),
        "reveal" => windows::reveal(args),
        "set_view" => windows::set_view(args),
        "empty_trash" => windows::empty_trash(),
        "list_folder" => files::list_folder(args),
        "get_info" => files::get_info(args),
        "search" => files::search(args),
        "read_text" => files::read_text(args),
        "new_folder" => files::new_folder(args),
        "new_file" => files::new_file(args),
        "write_text" => files::write_text(args),
        "rename" => files::rename(args),
        "duplicate" => files::duplicate(args),
        "copy" => files::transfer(args, false),
        "move" => files::transfer(args, true),
        "compress" => files::compress(args),
        "expand" => files::expand(args),
        "set_tags" => files::set_tags(args),
        "open" => files::open(args),
        "open_with_apps" => files::open_with_apps(args),
        "move_to_trash" => files::move_to_trash(args),
        "list_trash" => files::list_trash(),
        "restore_from_trash" => files::restore_from_trash(args),
        "list_devices" => files::list_devices(),
        "eject" => files::eject(args),
        _ => Err(message("unknown-tool")),
    }
}

fn answer(result: Reply) -> Value {
    match result {
        Ok(value) => json!({
            "content": [{ "type": "text", "text": value.to_string() }],
            "structuredContent": value,
            "isError": false,
        }),
        Err(Failure(text)) => json!({
            "content": [{ "type": "text", "text": text }],
            "isError": true,
        }),
    }
}

/// Why a tool failed, as the text the caller reads.
#[derive(Debug)]
pub struct Failure(String);

pub type Reply = Result<Value, Failure>;

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Failure(error.to_string())
    }
}

/// The catalog's message `id`.
pub fn message(id: &str) -> Failure {
    Failure(CATALOG["messages"][id].as_str().unwrap_or(id).to_owned())
}

fn about(id: &str, subject: impl std::fmt::Display) -> Failure {
    let Failure(text) = message(id);
    Failure(format!("{text}: {subject}"))
}

fn about_item(path: &Path, Failure(text): Failure) -> Failure {
    Failure(format!("{}: {text}", path.display()))
}

pub struct Args(Map<String, Value>);

impl Args {
    fn text(&self, key: &str) -> Result<&str, Failure> {
        self.optional_text(key).ok_or_else(|| about("missing", key))
    }

    fn optional_text(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(Value::as_str)
    }

    fn flag(&self, key: &str) -> bool {
        self.0.get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    fn number(&self, key: &str) -> Option<u64> {
        self.0.get(key).and_then(Value::as_u64)
    }

    fn texts(&self, key: &str) -> Result<Vec<String>, Failure> {
        self.0
            .get(key)
            .and_then(Value::as_array)
            .and_then(|list| {
                list.iter()
                    .map(|value| value.as_str().map(str::to_owned))
                    .collect()
            })
            .ok_or_else(|| about("missing", key))
    }

    fn path(&self, key: &str) -> Result<PathBuf, Failure> {
        resolve(self.text(key)?)
    }

    fn paths(&self, key: &str) -> Result<Vec<PathBuf>, Failure> {
        let paths: Vec<PathBuf> = self
            .texts(key)?
            .iter()
            .map(|text| resolve(text))
            .collect::<Result<_, _>>()?;
        match paths.is_empty() {
            true => Err(about("missing", key)),
            false => Ok(paths),
        }
    }
}

/// A path as the tools take it: absolute, `~` or `~/…` for the home folder, or a `file://` URI; `.` and `..` are
/// resolved by name.
pub fn resolve(text: &str) -> Result<PathBuf, Failure> {
    let path = match text {
        "~" => crate::window::home(),
        _ if text.starts_with("file://") => {
            bk::portal::file_path(text).ok_or_else(|| about("relative", text))?
        }
        _ => match text.strip_prefix("~/") {
            Some(rest) => crate::window::home().join(rest),
            None => PathBuf::from(text),
        },
    };
    match path.is_absolute() {
        true => Ok(normalized(&path)),
        false => Err(about("relative", text)),
    }
}

fn normalized(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            part => clean.push(part),
        }
    }
    clean
}

/// The folders the tools change items in, as real paths: the home folder, the temporary folder and the mount
/// folders of volumes (`/run/media`, `/media`, `/mnt`, GVfs's).
fn roots() -> Vec<PathBuf> {
    [
        Some(crate::window::home()),
        Some(std::env::temp_dir()),
        Some(PathBuf::from("/run/media")),
        Some(PathBuf::from("/media")),
        Some(PathBuf::from("/mnt")),
        gvfs(),
    ]
    .into_iter()
    .flatten()
    .filter_map(|root| std::fs::canonicalize(root).ok())
    .collect()
}

/// GVfs's folder, where each network share is a folder of one FUSE mount.
fn gvfs() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join("gvfs"))
}

/// `path` with the links of its folders followed, but not a link it names itself.
fn real(path: &Path) -> PathBuf {
    let Some((parent, name)) = path.parent().zip(path.file_name()) else {
        return path.to_path_buf();
    };
    let existing = parent
        .ancestors()
        .find(|folder| folder.exists())
        .unwrap_or(Path::new("/"));
    let missing = parent.strip_prefix(existing).unwrap_or(Path::new(""));
    std::fs::canonicalize(existing)
        .unwrap_or_else(|_| existing.to_path_buf())
        .join(missing)
        .join(name)
}

/// Whether the tools may change what lies at `path`: inside one of `roots` and under no hidden name there (an
/// app's launchers, autostart and settings run code), and not inside the home trash, which only Move to Trash and
/// Put Back change.
fn reachable(path: &Path) -> bool {
    let real = real(path);
    let trash =
        bk::trash::trash_directory().and_then(|files| std::fs::canonicalize(files.parent()?).ok());
    trash.is_none_or(|trash| !real.starts_with(trash))
        && roots().iter().any(|root| {
            real.strip_prefix(root).is_ok_and(|inside| {
                !inside
                    .iter()
                    .any(|name| name.as_encoded_bytes().starts_with(b"."))
            })
        })
}

/// `path` when the tools may change it, else the refusal.
fn changeable(path: &Path) -> Result<&Path, Failure> {
    match reachable(path) {
        true => Ok(path),
        false => Err(about("outside", path.display())),
    }
}

/// The real path of `path`, every link followed, when the tools may change what lies there: for a folder they put
/// items in, or an item whose content or tags they change.
fn reached(path: &Path) -> Result<PathBuf, Failure> {
    let real = std::fs::canonicalize(path).map_err(|error| about_item(path, error.into()))?;
    changeable(&real)?;
    Ok(real)
}

/// `path` when the tools may move, rename or trash the item itself: never a disk's root, a network share's, one of
/// `roots` or a trash.
fn movable(path: &Path) -> Result<&Path, Failure> {
    let real = real(path);
    let share = gvfs()
        .and_then(|gvfs| std::fs::canonicalize(gvfs).ok())
        .is_some_and(|gvfs| real.parent() == Some(&gvfs));
    let guarded = crate::ops::is_mount_point(path)
        || share
        || roots().contains(&real)
        || path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with(".Trash"));
    match guarded {
        true => Err(about("protected", path.display())),
        false => changeable(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_resolve_home_uris_and_dots_and_refuse_relative_ones() {
        let home = crate::window::home();
        assert_eq!(resolve("~").unwrap(), home);
        assert_eq!(resolve("~/a/../b/./c").unwrap(), home.join("b/c"));
        assert_eq!(resolve("file:///tmp/a%20b").unwrap(), Path::new("/tmp/a b"));
        assert_eq!(resolve("/a/../../etc").unwrap(), Path::new("/etc"));
        assert!(resolve("a/b").is_err());
        assert!(resolve("http://example.org/a").is_err());
    }

    #[test]
    fn only_home_temp_and_volumes_are_changed_and_disks_never_moved() {
        assert!(reachable(&std::env::temp_dir().join("new/deeper")));
        assert!(!reachable(Path::new("/etc/passwd")));
        assert!(!reachable(Path::new("/usr/../etc")));
        let home = crate::window::home();
        assert!(!reachable(
            &home.join(".local/share/applications/x.desktop")
        ));
        assert!(!reachable(&home.join(".bashrc")));
        assert!(movable(Path::new("/")).is_err());
        assert!(movable(&crate::window::home()).is_err());
        assert!(movable(&std::env::temp_dir()).is_err());
        let dir = std::env::temp_dir().join(format!("fushi-reach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink("/etc", dir.join("etc")).unwrap();
        assert!(!reachable(&dir.join("etc/passwd")));
        assert!(movable(&dir.join("etc")).is_ok());
        assert!(reached(&dir.join("etc")).is_err());
        assert!(reached(&dir).is_ok());
        if let Some(trash) = bk::trash::trash_directory().filter(|trash| trash.exists()) {
            assert!(!reachable(&trash.join("a")));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_listed_tool_runs_and_bad_calls_come_back_as_errors() {
        let tools: Vec<Value> = serde_json::from_str(&list()).unwrap();
        assert_eq!(tools.len(), 28);
        for tool in &tools {
            let name = tool["name"].as_str().unwrap();
            assert!(
                name.len() <= 40 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            );
            assert!(tool["description"].as_str().unwrap().len() > 40);
            assert_eq!(tool["inputSchema"]["type"], "object");
            let readonly = tool["annotations"]["readOnlyHint"].as_bool().unwrap();
            assert!(readonly || tool["annotations"]["destructiveHint"].is_boolean());
            let called: Value = serde_json::from_str(&call(name, "[]")).unwrap();
            assert_eq!(called["isError"], true);
            // A tool with required arguments fails on the first one missing, which proves `run` knows its name.
            if tool["inputSchema"]["required"].is_array() {
                let Err(Failure(missing)) = run(name, &Args(Default::default())) else {
                    panic!("{name} ran with no arguments");
                };
                assert_ne!(missing, message("unknown-tool").0, "{name}");
            }
        }
        let unknown: Value = serde_json::from_str(&call("format_disk", "{}")).unwrap();
        assert_eq!(unknown["isError"], true);
    }

    #[test]
    fn tools_that_can_run_code_ask_the_person_and_readers_do_not() {
        let tools: Vec<Value> = serde_json::from_str(&list()).unwrap();
        let hints = |name: &str| {
            tools.iter().find(|tool| tool["name"] == name).unwrap()["annotations"].clone()
        };
        // Malaysia asks before a tool whose readOnlyHint is not true and whose destructiveHint is not false.
        let asks = |name: &str| {
            hints(name)["readOnlyHint"] != true && hints(name)["destructiveHint"] != false
        };
        for name in ["new_file", "open", "write_text", "move_to_trash"] {
            assert!(asks(name), "{name}");
        }
        for name in [
            "read_text",
            "list_folder",
            "get_info",
            "search",
            "open_with_apps",
        ] {
            assert!(!asks(name), "{name}");
        }
    }
}
