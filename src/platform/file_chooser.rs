//! Serves the file part of the desktop portal, so an app's Open dialog is Fushi's panel.
//! https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.impl.portal.FileChooser.html

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::OnceLock;

use zbus::ObjectServer;
use zbus::zvariant::{DeserializeDict, OwnedObjectPath, SerializeDict, Type};

use crate::platform::file_requests::{self, Answer, Choice, Filter, Pattern, Request};

const NAME: &str = "org.freedesktop.impl.portal.desktop.fushi";
const PATH: &str = "/org/freedesktop/portal/desktop";
const SUCCESS: u32 = 0;
const CANCELLED: u32 = 1;
const GLOB: u32 = 0;

type RawFilter = (String, Vec<(u32, String)>);
type RawChoice = (String, String, Vec<(String, String)>, String);

#[derive(Debug, Default, DeserializeDict, Type)]
#[zvariant(signature = "dict")]
struct OpenOptions {
    accept_label: Option<String>,
    multiple: Option<bool>,
    directory: Option<bool>,
    filters: Option<Vec<RawFilter>>,
    current_filter: Option<RawFilter>,
    choices: Option<Vec<RawChoice>>,
    current_folder: Option<Vec<u8>>,
}

#[derive(Debug, Default, PartialEq, SerializeDict, Type)]
#[zvariant(signature = "dict")]
struct Results {
    uris: Option<Vec<String>>,
    choices: Option<Vec<(String, String)>>,
    current_filter: Option<RawFilter>,
}

impl OpenOptions {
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

    fn request(self, app: String, title: String) -> Request {
        let (filters, filter) = self.filters();
        Request {
            app,
            title,
            // GTK and Qt mark the access key with an underscore.
            accept_label: self
                .accept_label
                .map(|label| label.replacen('_', "", 1))
                .filter(|label| !label.is_empty()),
            multiple: self.multiple.unwrap_or(false),
            folders: self.directory.unwrap_or(false),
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
            // A byte string of the portal ends in a NUL.
            folder: self.current_folder.map(|bytes| {
                let path = bytes.strip_suffix(&[0]).unwrap_or(&bytes);
                PathBuf::from(OsStr::from_bytes(path))
            }),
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

#[zbus::interface(name = "org.freedesktop.impl.portal.FileChooser")]
impl FileChooser {
    // shortcut: the panel does not attach to `parent_window`; it needs the kit to import an xdg-foreign handle.
    #[zbus(out_args("response", "results"))]
    async fn open_file(
        &self,
        #[zbus(object_server)] server: &ObjectServer,
        handle: OwnedObjectPath,
        app_id: String,
        _parent_window: String,
        title: String,
        options: OpenOptions,
    ) -> zbus::fdo::Result<(u32, Results)> {
        let (filters, _) = options.filters();
        let (id, answered) = file_requests::ask(options.request(app_id, title));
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
        let handle = ObjectPath::try_from("/org/freedesktop/portal/desktop/request/1/a").unwrap();
        portal
            .call_method(
                None::<&str>,
                PATH,
                Some("org.freedesktop.impl.portal.FileChooser"),
                "OpenFile",
                &(handle, "org.app", "", "Open", options),
            )
            .unwrap()
            .body()
            .deserialize()
            .unwrap()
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
