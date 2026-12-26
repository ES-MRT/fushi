//! What apps ask the open panel for, waiting for its windows: the portal's thread puts them in, a window takes them.

use std::ffi::{CString, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use bk::app::Publisher;

/// What an app asks for, as `org.freedesktop.impl.portal.FileChooser` gives it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub app: String,
    /// The app's window, as the portals name it; empty when it gives none.
    pub parent: String,
    pub title: String,
    pub accept_label: Option<String>,
    pub multiple: bool,
    pub folders: bool,
    pub filters: Vec<Filter>,
    pub filter: usize,
    pub choices: Vec<Choice>,
    pub folder: Option<PathBuf>,
    pub save: Option<Save>,
}

/// What an app saves: one file with the name it proposes, or files that keep their names in the chosen folder.
#[derive(Clone, Debug, PartialEq)]
pub enum Save {
    File(String),
    Files(Vec<OsString>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub name: String,
    pub patterns: Vec<Pattern>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pattern {
    Glob(String),
    /// A MIME type, or a whole kind as `image/*`.
    Mime(String),
}

/// An extra control the app asks for: a checkbox without `options`, whose values are "true" and "false".
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub options: Vec<(String, String)>,
    pub initial: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub paths: Vec<PathBuf>,
    pub choices: Vec<(String, String)>,
    pub filter: usize,
}

struct Pending {
    id: u64,
    request: Request,
    answer: Sender<Answer>,
    closing: Option<Publisher<bool>>,
}

static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Queues `request` for a window; the receiver fails when the person cancels.
pub fn ask(request: Request) -> (u64, Receiver<Answer>) {
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (answer, answered) = channel();
    super::lock(&PENDING).push(Pending {
        id,
        request,
        answer,
        closing: None,
    });
    (id, answered)
}

/// `closing` tells the window of `id` that its request is gone, at once when it already is.
pub fn attach(id: u64, closing: Publisher<bool>) {
    let mut pending = super::lock(&PENDING);
    match pending.iter_mut().find(|pending| pending.id == id) {
        Some(pending) => pending.closing = Some(closing),
        None => closing.send(true),
    }
}

/// The app took its request back: its window closes.
pub fn withdraw(id: u64) {
    let closing = take(id).and_then(|pending| pending.closing);
    if let Some(closing) = closing {
        closing.send(true);
    }
}

pub fn request(id: u64) -> Option<Request> {
    super::lock(&PENDING)
        .iter()
        .find(|pending| pending.id == id)
        .map(|pending| pending.request.clone())
}

fn take(id: u64) -> Option<Pending> {
    let mut pending = super::lock(&PENDING);
    let at = pending.iter().position(|pending| pending.id == id)?;
    Some(pending.swap_remove(at))
}

/// Answers the app, or cancels without an `answer`; a request already finished stays so.
pub fn finish(id: u64, answer: Option<Answer>) {
    if let (Some(pending), Some(answer)) = (take(id), answer) {
        let _ = pending.answer.send(answer);
    }
}

impl Pattern {
    pub fn matches(&self, path: &Path) -> bool {
        match self {
            Self::Glob(glob) => {
                let name = path.file_name().unwrap_or_default().as_bytes();
                let (Ok(glob), Ok(name)) = (CString::new(glob.as_str()), CString::new(name)) else {
                    return false;
                };
                // SAFETY: both strings are NUL-terminated and outlive the call.
                unsafe { libc::fnmatch(glob.as_ptr(), name.as_ptr(), 0) == 0 }
            }
            Self::Mime(wanted) => {
                super::content_types(path)
                    .iter()
                    .any(|kind| match wanted.strip_suffix('*') {
                        Some(whole) => kind.starts_with(whole),
                        None => kind == wanted,
                    })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_window_cancels_and_an_answer_reaches_only_its_request() {
        let (first, cancelled) = ask(Request::default());
        let (second, answered) = ask(Request::default());
        let answer = Answer {
            paths: vec![PathBuf::from("/a")],
            choices: Vec::new(),
            filter: 0,
        };
        finish(second, Some(answer.clone()));
        finish(first, None);
        assert_eq!(answered.recv(), Ok(answer));
        assert!(cancelled.recv().is_err());
    }
}
