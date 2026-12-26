//! Serves the file part of the desktop portal, so an app's Open and Save dialogs are Fushi's panel.
//! https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.impl.portal.FileChooser.html

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::OnceLock;

use zbus::ObjectServer;
use zbus::zvariant::{DeserializeDict, OwnedObjectPath, SerializeDict, Type};

use crate::platform::file_requests::{self, Answer, Choice, Filter, Pattern, Request, Save};

const NAME: &str = "org.freedesktop.impl.portal.desktop.fushi";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SUCCESS: u32 = 0;
const CANCELLED: u32 = 1;
const GLOB: u32 = 0;

type RawFilter = (String, Vec<(u32, String)>);
type RawChoice = (String, String, Vec<(String, String)>, String);

#[derive(Debug, Default, DeserializeDict, Type)]
#[zvariant(signature = "dict")]
struct Options {
    accept_label: Option<String>,
    multiple: Option<bool>,
    directory: Option<bool>,
    filters: Option<Vec<RawFilter>>,
    current_filter: Option<RawFilter>,
    choices: Option<Vec<RawChoice>>,
    current_folder: Option<Vec<u8>>,
    current_file: Option<Vec<u8>>,
    current_name: Option<String>,
    files: Option<Vec<Vec<u8>>>,
}

/// A byte string of the portal ends in a NUL.
fn text(mut bytes: Vec<u8>) -> OsString {
    bytes.pop_if(|last| *last == 0);
    OsString::from_vec(bytes)
}

#[derive(Debug, Default, PartialEq, SerializeDict, Type)]
#[zvariant(signature = "dict")]
struct Results {
    uris: Option<Vec<String>>,
    choices: Option<Vec<(String, String)>>,
    current_filter: Option<RawFilter>,
}

impl Options {
    /// The filters offered: a current filter outside the list, or without one, is offered too.
    fn filters(&self) -> (Vec<RawFilter>, usize) {
        let mut filters = self.filters.clone().unwrap_or_default();
        let Some(current) = &self.current_filter else {
            return (filters, 0);
        };
        let at = filters.iter().position(|filter| filter == current);
        let at = at.unwrap_or_else(|| {
            filters.push(current.clone());
            filters.len() - 1
        });
        (filters, at)
    }

    /// The file `SaveFile` proposes: the one saved before, or a name, which never leads out of the chosen folder.
    fn save(&self) -> Save {
        let file = self
            .current_file
            .clone()
            .map(|file| PathBuf::from(text(file)));
        let name = file
            .as_deref()
            .and_then(|file| file.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .or_else(|| self.current_name.clone());
        Save::File(name.unwrap_or_default().replace('/', "-"))
    }

    /// The names of `SaveFiles`, or none when one of them is not a plain file name.
    fn names(&self) -> Option<Vec<OsString>> {
        let names: Vec<OsString> = self.files.iter().flatten().cloned().map(text).collect();
        let plain = |name: &OsString| std::path::Path::new(name).file_name() == Some(name);
        (!names.is_empty() && names.iter().all(plain)).then_some(names)
    }

    fn request(self, app: String, parent: String, title: String, save: Option<Save>) -> Request {
        let (filters, filter) = self.filters();
        let beside = self
            .current_file
            .map(|file| PathBuf::from(text(file)))
            .filter(|_| save.is_some())
            .and_then(|file| Some(file.parent()?.to_path_buf()));
        Request {
            app,
            parent,
            title,
            // GTK and Qt mark the access key with an underscore.
            accept_label: self
                .accept_label
                .map(|label| label.replacen('_', "", 1))
                .filter(|label| !label.is_empty()),
            multiple: save.is_none() && self.multiple.unwrap_or(false),
            folders: match save {
                Some(Save::Files(_)) => true,
                Some(Save::File(_)) => false,
                None => self.directory.unwrap_or(false),
            },
            filters: filters
                .into_iter()
                .map(|(name, patterns)| Filter {
                    name,
                    patterns: patterns
                        .into_iter()
                        .map(|(kind, pattern)| match kind {
                            GLOB => Pattern::Glob(pattern),
                            _ => Pattern::Mime(pattern),
                        })
                        .collect(),
                })
                .collect(),
            filter,
            choices: self
                .choices
                .unwrap_or_default()
                .into_iter()
                .map(|(id, label, options, initial)| Choice {
                    id,
                    label,
                    options,
                    initial,
                })
                .collect(),
            folder: beside.or_else(|| Some(PathBuf::from(text(self.current_folder?)))),
            save,
        }
    }
}

fn results(answer: Answer, filters: Vec<RawFilter>) -> Results {
    Results {
        uris: Some(
            answer
                .paths
                .iter()
                .map(|path| bk::portal::file_uri(path))
                .collect(),
        ),
        choices: Some(answer.choices),
        current_filter: filters.into_iter().nth(answer.filter),
    }
}

struct FileChooser(Box<dyn Fn(u64) + Send + Sync>);

impl FileChooser {
    /// Asks the person with a panel, until they answer or the app takes the request back.
    async fn ask(
        &self,
        server: &ObjectServer,
        handle: OwnedObjectPath,
        request: Request,
        filters: Vec<RawFilter>,
    ) -> zbus::fdo::Result<(u32, Results)> {
        let (id, answered) = file_requests::ask(request);
        server.at(&handle, Asked(id)).await?;
        (self.0)(id);
        let answer = blocking::unblock(move || answered.recv()).await;
        let _ = server.remove::<Asked, _>(&handle).await;
        Ok(match answer {
            Ok(answer) => (SUCCESS, results(answer, filters)),
            Err(_) => (CANCELLED, Results::default()),
        })
    }
}

#[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FileChooser {
    #[zbus(out_args("response", "results"))]
    async fn open_file(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        options: Options,
    ) -> zbus::fdo::Result<(u32, Results)> {
        let (filters, _) = options.filters();
        self.ask(
            server,
            handle,
            options.request(app_id, parent_window, title, None),
            filters,
        )
        .await
    }

    #[zbus(out_args("response", "results"))]
    async fn save_file(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        options: Options,
    ) -> zbus::fdo::Result<(u32, Results)> {
        let (filters, _) = options.filters();
        let save = options.save();
        let request = options.request(app_id, parent_window, title, Some(save));
        self.ask(server, handle, request, filters).await
    }

    #[zbus(out_args("response", "results"))]
    async fn save_files(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        handle: OwnedObjectPath,
        app_id: String,
        parent_window: String,
        title: String,
        options: Options,
    ) -> zbus::fdo::Result<(u32, Results)> {
        let names = options.names().ok_or_else(|| {
            zbus::fdo::Error::InvalidArgs("`files` holds the names of the files to save".into())
        })?;
        let request = options.request(app_id, parent_window, title, Some(Save::Files(names)));
        self.ask(server, handle, request, Vec::new()).await
    }
}

/// The request object the portal closes when the app goes away.
struct Asked(u64);

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl Asked {
    async fn close(&self) {
        file_requests::withdraw(self.0);
    }
}

// The connection runs its own executor thread; keeping it here keeps the name for the life of the process.
static SERVER: OnceLock<zbus::blocking::Connection> = OnceLock::new();

pub fn serve(on_request: impl Fn(u64) + Send + Sync + 'static) -> zbus::Result<()> {
    let connection = zbus::blocking::connection::Builder::session()?
        .serve_at(PATH, FileChooser(Box::new(on_request)))?
        .name(NAME)?
        .build()?;
    let _ = SERVER.set(connection);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::os::unix::net::UnixStream;
    use std::sync::mpsc::channel;

    use zbus::blocking::connection::Builder;
    use zbus::zvariant::{ObjectPath, OwnedValue, Value};

    use super::*;

    /// A FileChooser and the portal's end of a private connection to it.
    fn served() -> (
        zbus::blocking::Connection,
        zbus::blocking::Connection,
        std::sync::mpsc::Receiver<u64>,
    ) {
        let (here, there) = UnixStream::pair().unwrap();
        let (sender, asked) = channel();
        let sender = std::sync::Mutex::new(sender);
        let chooser = FileChooser(Box::new(move |id| {
            let _ = crate::platform::lock(&sender).send(id);
        }));
        let guid = zbus::Guid::generate();
        let server = std::thread::spawn(move || {
            Builder::async_io_unix_stream(here)
                .server(guid)
                .unwrap()
                .p2p()
                .serve_at(PATH, chooser)
                .unwrap()
                .build()
                .unwrap()
        });
        let portal = Builder::async_io_unix_stream(there).p2p().build().unwrap();
        (server.join().unwrap(), portal, asked)
    }

    type Reply = (u32, HashMap<String, OwnedValue>);

    fn open(portal: &zbus::blocking::Connection, options: HashMap<&str, Value>) -> Reply {
        call(portal, "OpenFile", options).unwrap()
    }

    fn call(
        portal: &zbus::blocking::Connection,
        method: &str,
        options: HashMap<&str, Value>,
    ) -> zbus::Result<Reply> {
        let handle = ObjectPath::try_from("/org/freedesktop/portal/desktop/request/1/a").unwrap();
        portal
            .call_method(
                None::<&str>,
                PATH,
                Some("org.freedesktop.impl.portal.FileChooser"),
                method,
                &(handle, "org.app", "wayland:a", "Open", options),
            )?
            .body()
            .deserialize()
    }

    #[test]
    fn a_save_starts_at_the_file_saved_before_and_a_proposed_name_stays_in_its_folder() {
        let (_server, portal, asked) = served();
        let person = std::thread::spawn(move || {
            [(); 3].map(|()| {
                let id = asked.recv().unwrap();
                let request = file_requests::request(id).unwrap();
                file_requests::finish(id, None);
                assert_eq!(request.parent, "wayland:a");
                (request.save.unwrap(), request.folder, request.folders)
            })
        });
        let before = HashMap::from([
            ("current_file", Value::from(b"/home/a/old.txt\0".to_vec())),
            ("current_name", Value::from("new.txt")),
            ("current_folder", Value::from(b"/tmp\0".to_vec())),
        ]);
        let named = HashMap::from([
            ("current_name", Value::from("../../.bashrc")),
            ("current_folder", Value::from(b"/tmp\0".to_vec())),
        ]);
        let files = |names: &[&[u8]]| {
            let names: Vec<Vec<u8>> = names.iter().map(|name| name.to_vec()).collect();
            HashMap::from([("files", Value::from(names))])
        };
        assert_eq!(call(&portal, "SaveFile", before).unwrap().0, CANCELLED);
        assert_eq!(call(&portal, "SaveFile", named).unwrap().0, CANCELLED);
        for unsafe_name in [&b"../a\0"[..], b"..\0", b"/etc/a\0", b"\0"] {
            assert!(call(&portal, "SaveFiles", files(&[b"a\0", unsafe_name])).is_err());
        }
        assert!(call(&portal, "SaveFiles", HashMap::new()).is_err());
        let two = files(&[b"a\0", b"b\0"]);
        assert_eq!(call(&portal, "SaveFiles", two).unwrap().0, CANCELLED);
        let tmp = Some(PathBuf::from("/tmp"));
        assert_eq!(
            person.join().unwrap(),
            [
                (Save::File("old.txt".into()), Some("/home/a".into()), false),
                (Save::File("..-..-.bashrc".into()), tmp, false),
                (Save::Files(vec!["a".into(), "b".into()]), None, true),
            ]
        );
    }

    #[test]
    fn an_app_gets_the_uris_choices_and_filter_the_panel_answers() {
        let (_server, portal, asked) = served();
        let pictures: RawFilter = ("Pictures".into(), vec![(1, "image/*".into())]);
        let all: RawFilter = ("All".into(), vec![(0, "*".into())]);
        let choice: RawChoice = ("ro".into(), "Read only".into(), Vec::new(), "true".into());
        let options = HashMap::from([
            ("accept_label", Value::from("_Attach")),
            ("multiple", Value::from(true)),
            ("filters", Value::from(vec![all, pictures.clone()])),
            ("current_filter", Value::from(pictures.clone())),
            ("choices", Value::from(vec![choice])),
            ("current_folder", Value::from(b"/tmp\0".to_vec())),
            ("unknown", Value::from(7u32)),
        ]);
        let person = std::thread::spawn(move || {
            let id = asked.recv().unwrap();
            let request = file_requests::request(id).unwrap();
            assert_eq!(request.accept_label.as_deref(), Some("Attach"));
            assert_eq!((request.app.as_str(), request.multiple), ("org.app", true));
            assert_eq!(request.filter, 1);
            assert_eq!(
                request.filters[1].patterns,
                [Pattern::Mime("image/*".into())]
            );
            assert_eq!(request.folder, Some(PathBuf::from("/tmp")));
            let answer = Answer {
                paths: vec![PathBuf::from("/tmp/a b.png")],
                choices: vec![("ro".into(), "false".into())],
                filter: 1,
            };
            file_requests::finish(id, Some(answer));
        });
        let (response, mut results) = open(&portal, options);
        person.join().unwrap();
        assert_eq!(response, SUCCESS);
        let mut take = |key: &str| results.remove(key).unwrap();
        assert_eq!(
            Vec::<String>::try_from(take("uris")).unwrap(),
            ["file:///tmp/a%20b.png"]
        );
        assert_eq!(
            Vec::<(String, String)>::try_from(take("choices")).unwrap(),
            [("ro".to_owned(), "false".to_owned())]
        );
        assert_eq!(
            RawFilter::try_from(take("current_filter")).unwrap(),
            pictures
        );
    }

    #[test]
    fn a_closed_request_is_cancelled_and_a_second_one_can_reuse_its_handle() {
        let (_server, portal, asked) = served();
        for _ in 0..2 {
            let app = {
                let portal = portal.clone();
                std::thread::spawn(move || open(&portal, HashMap::new()))
            };
            asked.recv().unwrap();
            portal
                .call_method(
                    None::<&str>,
                    "/org/freedesktop/portal/desktop/request/1/a",
                    Some("org.freedesktop.impl.portal.Request"),
                    "Close",
                    &(),
                )
                .unwrap();
            assert_eq!(app.join().unwrap(), (CANCELLED, HashMap::new()));
        }
    }
}
