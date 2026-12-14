//! Search: names from the desktop's search service (`bk::search`), contents from LocalSearch, and the walk of
//! docs/linux-integration.md section 9 where the service does not answer.

use std::collections::{HashSet, VecDeque};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use bk::search::{MetadataItem, MetadataQuery, Update};

use crate::folder::{self, Item};
use crate::platform::sys;
use crate::search::{self, Comparison, Criterion, DateField, Kind};

/// How often a walk hands over what it found.
const BATCH: Duration = Duration::from_millis(100);
/// How long a caller waits for the search service's first answer before it walks instead.
const ANSWER: Duration = Duration::from_secs(5);

/// A search under way; dropping it stops its query and its walk at the next folder.
pub struct Search(Arc<AtomicBool>);

impl Drop for Search {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Finds what under `scope` (home for This Mac) matches `query`, on its own thread: `found` gets each batch, then an
/// empty one with `true` once the first answer is complete, then what appears later while the search lives. The
/// search service answers names; LocalSearch adds what only contents match; the walk covers what the service does
/// not, so a search never stays blank without it, as Nautilus pairs its engines (docs/linux-integration.md, section
/// 9). Every result meets the query's criteria.
pub fn search(
    query: search::Query,
    scope: PathBuf,
    found: impl Fn(Vec<Item>, bool) + Send + 'static,
) -> Search {
    let cancelled = Arc::new(AtomicBool::new(false));
    let stop = cancelled.clone();
    std::thread::spawn(move || {
        let meets = |path: &Path| meets(path, &query.criteria, sys::mime_type, sys::tags);
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut hand_over = |items: Vec<Item>| {
            let fresh: Vec<Item> = items
                .into_iter()
                .filter(|item| meets(&item.path) && seen.insert(item.path.clone()))
                .collect();
            if !fresh.is_empty() {
                found(fresh, false);
            }
        };
        let known = match has_tag(&query) {
            true => bk::search::tags(None).unwrap_or_default(),
            false => Vec::new(),
        };
        let (sender, updates) = mpsc::channel();
        let _names = MetadataQuery::start(&names_query(&query, &scope, &known), move |update| {
            let _ = sender.send(update);
        });
        let mut complete = false;
        while let Some(update) = next(&updates, &stop, ANSWER) {
            match update {
                Update::Added(items) => {
                    hand_over(items.into_iter().filter_map(found_item).collect())
                }
                Update::Gathered { complete: covered } => {
                    complete = covered;
                    break;
                }
                Update::Failed(_) => break,
                Update::Changed(_) | Update::Removed(_) => {}
            }
        }
        // shortcut: LocalSearch gets the words only and its rows are checked against the criteria here; push the
        // criteria into the SPARQL when a criteria-only search over a big index shows the cost.
        if !query.words.is_empty() && !stop.load(Ordering::Relaxed) {
            let contents = sys::content_matches(&query.words.join(" "), &scope);
            hand_over(
                contents
                    .iter()
                    .filter_map(|path| folder::found_at(path))
                    .collect(),
            );
        }
        if !complete {
            let named = |path: &Path| name_has_words(path, &query.words);
            walk(&scope, &stop, named, |batch| {
                hand_over(
                    batch
                        .iter()
                        .filter_map(|path| folder::found_at(path))
                        .collect(),
                )
            });
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
        found(Vec::new(), true);
        // shortcut: only new items arrive live; a removed or renamed one stays listed until the search runs again.
        while let Some(update) = next(&updates, &stop, Duration::MAX) {
            if let Update::Added(items) = update {
                hand_over(items.into_iter().filter_map(found_item).collect());
            }
        }
    });
    Search(cancelled)
}

/// What the search service finds for `query`, once its index covers all of `query.scope`; none without the service,
/// with a partial index or when it does not answer in time, so the caller walks instead.
pub fn gather(query: &bk::search::Query) -> Option<Vec<MetadataItem>> {
    let (sender, updates) = mpsc::channel();
    let _running = MetadataQuery::start(query, move |update| {
        let _ = sender.send(update);
    });
    let mut items = Vec::new();
    while let Ok(update) = updates.recv_timeout(ANSWER) {
        match update {
            Update::Added(added) => items.extend(added),
            Update::Gathered { complete } => return complete.then_some(items),
            Update::Failed(_) => return None,
            Update::Changed(_) | Update::Removed(_) => {}
        }
    }
    None
}

// The next update, checking `stop` between waits; none once the search stops, the query ends or `wait` passes.
fn next(updates: &mpsc::Receiver<Update>, stop: &AtomicBool, wait: Duration) -> Option<Update> {
    let started = Instant::now();
    while !stop.load(Ordering::Relaxed) && started.elapsed() < wait {
        match updates.recv_timeout(BATCH) {
            Ok(update) => return Some(update),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
        }
    }
    None
}

// A file from its size and mtime with no stat; a folder or a link is stat'ed, as the service keeps no folder date
// and a link's own type.
fn found_item(item: MetadataItem) -> Option<Item> {
    match item.kind {
        bk::search::Kind::File => folder::found(&item.path, false, item.size, item.modified),
        _ => folder::found_at(&item.path),
    }
}

fn has_tag(query: &search::Query) -> bool {
    query
        .criteria
        .iter()
        .any(|criterion| matches!(criterion, Criterion::Tag(_)))
}

/// The entries under `scope` that `matches` takes, shallow ones first. The walk skips hidden entries, follows no
/// links and stays on `scope`'s device; it stops between folders once `cancelled` holds.
pub fn walk(
    scope: &Path,
    cancelled: &AtomicBool,
    matches: impl Fn(&Path) -> bool,
    mut found: impl FnMut(Vec<PathBuf>),
) {
    let Ok(device) = scope.metadata().map(|metadata| metadata.dev()) else {
        return;
    };
    let mut folders = VecDeque::from([scope.to_path_buf()]);
    let (mut batch, mut since) = (Vec::new(), Instant::now());
    while let Some(folder) = folders.pop_front() {
        if cancelled.load(Ordering::Relaxed) {
            return;
        }
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if matches(&entry.path()) {
                batch.push(entry.path());
            }
            // The type comes with the entry; only a folder needs a stat for its device.
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && entry
                    .metadata()
                    .is_ok_and(|metadata| metadata.dev() == device)
            {
                folders.push_back(entry.path());
            }
        }
        if !batch.is_empty() && since.elapsed() >= BATCH {
            found(std::mem::take(&mut batch));
            since = Instant::now();
        }
    }
    if !batch.is_empty() {
        found(batch);
    }
}

/// The search service's query for a search under `scope`: its words, and the criteria the service can narrow by
/// itself (`kind:folder`, and a tag when `known` spells it one way only, as a tag criterion ignores case). The
/// criteria are still checked on each hit.
fn names_query(query: &search::Query, scope: &Path, known: &[String]) -> bk::search::Query {
    let folders = query.criteria.contains(&Criterion::Kind(Kind::Folder));
    let tag = query.criteria.iter().find_map(|criterion| match criterion {
        Criterion::Tag(tag) => {
            let mut spelled = known
                .iter()
                .filter(|known| known.to_lowercase() == tag.to_lowercase());
            match (spelled.next(), spelled.next()) {
                (Some(only), None) => Some(only.clone()),
                _ => None,
            }
        }
        _ => None,
    });
    bk::search::Query {
        text: query.words.join(" "),
        kinds: match folders {
            true => vec![bk::search::Kind::Folder],
            false => Vec::new(),
        },
        tag,
        scope: Some(scope.to_path_buf()),
        ..bk::search::Query::default()
    }
}

/// Whether `path`'s name holds every word, without case, as the walk matches names.
pub fn name_has_words(path: &Path, words: &[String]) -> bool {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    words.iter().all(|word| name.contains(&word.to_lowercase()))
}

/// Whether `path` meets every criterion; `mime` gives its MIME type and `tags` its tags, both read only when asked.
pub fn meets(
    path: &Path,
    criteria: &[Criterion],
    mime: impl Fn(&Path) -> String,
    tags: impl Fn(&Path) -> Vec<String>,
) -> bool {
    criteria
        .iter()
        .all(|criterion| meets_one(path, criterion, &mime, &tags))
}

fn meets_one(
    path: &Path,
    criterion: &Criterion,
    mime: &impl Fn(&Path) -> String,
    tags: &impl Fn(&Path) -> Vec<String>,
) -> bool {
    match criterion {
        Criterion::Kind(Kind::Folder) => path.is_dir(),
        Criterion::Kind(kind) => !path.is_dir() && is_kind(&mime(path), *kind),
        Criterion::Tag(tag) => tags(path).iter().any(|name| name.eq_ignore_ascii_case(tag)),
        Criterion::Name(text) => name_has_words(path, std::slice::from_ref(text)),
        Criterion::Date(field, comparison, day) => std::fs::metadata(path)
            .and_then(|metadata| match field {
                DateField::Modified => metadata.modified(),
                DateField::Created => metadata.created(),
            })
            .is_ok_and(|time| holds(*comparison, search::day_of(time), *day)),
        Criterion::Not(inner) => !meets_one(path, inner, mime, tags),
        Criterion::Any(any) => any.iter().any(|one| meets_one(path, one, mime, tags)),
    }
}

fn holds(comparison: Comparison, day: i64, against: i64) -> bool {
    match comparison {
        Comparison::Before => day < against,
        Comparison::OnOrBefore => day <= against,
        Comparison::On => day == against,
        Comparison::OnOrAfter => day >= against,
        Comparison::After => day > against,
    }
}

// A `kind:` by the shared MIME database's type (shared-mime-info's media types).
fn is_kind(mime: &str, kind: Kind) -> bool {
    const ARCHIVES: [&str; 9] = [
        "application/zip",
        "application/x-tar",
        "application/gzip",
        "application/x-compressed-tar",
        "application/x-7z-compressed",
        "application/x-xz",
        "application/x-bzip2",
        "application/vnd.rar",
        "application/x-rar",
    ];
    let office = mime.contains("opendocument")
        || mime.contains("officedocument")
        || mime == "application/msword"
        || (mime.starts_with("application/vnd.ms-") && mime != "application/vnd.ms-fontobject");
    match kind {
        // A PIE executable (every modern binary) and a shared library carry their own types.
        Kind::Application => [
            "application/x-desktop",
            "application/x-executable",
            "application/x-pie-executable",
            "application/x-sharedlib",
        ]
        .contains(&mime),
        Kind::Archive => ARCHIVES.contains(&mime),
        Kind::Document => mime.starts_with("text/") || mime == "application/pdf" || office,
        Kind::Folder => mime == "inode/directory",
        Kind::Image => mime.starts_with("image/"),
        Kind::Movie => mime.starts_with("video/"),
        Kind::Music => mime.starts_with("audio/"),
        Kind::Pdf => mime == "application/pdf",
        Kind::Presentation => mime.contains("presentation") || mime.contains("powerpoint"),
        Kind::Text => mime.starts_with("text/"),
    }
}

/// A saved search as Fushi's `.fushi-search` key file (desktop-entry syntax): the search field's text and its scope
/// as a file URI (settings-search-plan.md, agreed with the Linux session).
pub fn saved_search_file(text: &str, scope_uri: &str) -> String {
    format!(
        "[Fushi Search]\nVersion=1\nQuery={}\nScope={}\n",
        escape_value(text),
        escape_value(scope_uri)
    )
}

/// The text and scope URI of a `.fushi-search` file; None without its group or keys.
pub fn read_saved_search_file(contents: &str) -> Option<(String, String)> {
    let mut lines = contents.lines().map(str::trim_end);
    lines.find(|line| *line == "[Fushi Search]")?;
    let (mut query, mut scope) = (None, None);
    for line in lines.take_while(|line| !line.starts_with('[')) {
        match line.split_once('=') {
            Some(("Query", value)) => query = Some(unescape_value(value)),
            Some(("Scope", value)) => scope = Some(unescape_value(value)),
            _ => {}
        }
    }
    Some((query?, scope?))
}

// The Desktop Entry Specification's string escapes: `\\`, `\n`, `\t`, `\r` and `\s` for a leading space.
fn escape_value(text: &str) -> String {
    let escaped = text
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
        .replace('\r', "\\r");
    match escaped.strip_prefix(' ') {
        Some(rest) => format!("\\s{rest}"),
        None => escaped,
    }
}

fn unescape_value(text: &str) -> String {
    let (mut plain, mut chars) = (String::new(), text.chars());
    while let Some(char) = chars.next() {
        if char != '\\' {
            plain.push(char);
            continue;
        }
        plain.push(match chars.next() {
            Some('s') => ' ',
            Some('n') => '\n',
            Some('t') => '\t',
            Some('r') => '\r',
            Some(other) => other,
            None => '\\',
        });
    }
    plain
}

/// The typed text as full-text terms LocalSearch's `fts:match` takes: each run of letters and digits becomes a
/// prefix term (`report*`), so FTS operators, quotes and punctuation in the text cannot change the match. None when
/// the text has no word.
pub fn fts_terms(query: &str) -> Option<String> {
    let terms: Vec<String> = query
        .split(|char: char| !char.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| format!("{}*", word.to_lowercase()))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

/// The first column of each row of a TinySPARQL cursor stream, as `org.freedesktop.Tracker3.Endpoint.Query` writes it:
/// per row an `i32` column count, the columns' types, each column's end offset, then the NUL-ended strings, all in
/// host byte order (tinysparql `tracker-endpoint-dbus.c`).
pub fn cursor_rows(bytes: &[u8]) -> Vec<String> {
    let int = |at: usize| Some(i32::from_ne_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let mut rows = Vec::new();
    let mut at = 0;
    while let Some(columns) = int(at)
        .and_then(|count| usize::try_from(count).ok())
        .filter(|&count| count > 0)
    {
        let offsets = at + 4 + 4 * columns;
        let strings = offsets + 4 * columns;
        let (Some(first_end), Some(last_end)) = (int(offsets), int(offsets + 4 * (columns - 1)))
        else {
            break;
        };
        let (Ok(first_end), Ok(last_end)) = (usize::try_from(first_end), usize::try_from(last_end))
        else {
            break;
        };
        let Some(first) = bytes.get(strings..strings + first_end) else {
            break;
        };
        rows.push(String::from_utf8_lossy(first).into_owned());
        at = strings + last_end + 1;
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn walk_matches_names_shallow_first_and_skips_hidden_entries() {
        let root = std::env::temp_dir().join(format!("fushi-search-{}", std::process::id()));
        for path in [
            "Notes/old notes.txt",
            "notes.md",
            ".hidden/notes",
            "Photos/a.png",
        ] {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        let words = ["NOTES".to_owned()];
        let mut results = Vec::new();
        walk(
            &root,
            &AtomicBool::new(false),
            |path| name_has_words(path, &words),
            |batch| results.extend(batch),
        );
        let names: Vec<_> = results
            .iter()
            .map(|path| path.strip_prefix(&root).unwrap().to_owned())
            .collect();
        assert_eq!(names.len(), 3);
        assert_eq!(names.last(), Some(&PathBuf::from("Notes/old notes.txt")));
        assert!(
            names.contains(&PathBuf::from("Notes")) && names.contains(&PathBuf::from("notes.md"))
        );
        let mut nothing = Vec::new();
        walk(
            &root,
            &AtomicBool::new(true),
            |_| true,
            |batch| nothing.extend(batch),
        );
        assert!(nothing.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_names_query_carries_words_folders_and_a_known_tag() {
        let query = |words: &[&str], criteria: Vec<Criterion>| search::Query {
            words: words.iter().map(|word| (*word).to_owned()).collect(),
            criteria,
        };
        let known = ["Work".to_owned(), "red".to_owned(), "Red".to_owned()];
        let asked = names_query(
            &query(
                &["tax", "2024"],
                vec![Criterion::Kind(Kind::Folder), Criterion::Tag("WORK".into())],
            ),
            Path::new("/home/ana"),
            &known,
        );
        assert_eq!(asked.text, "tax 2024");
        assert_eq!(asked.kinds, [bk::search::Kind::Folder]);
        assert_eq!(asked.tag.as_deref(), Some("Work"));
        assert_eq!(asked.scope.as_deref(), Some(Path::new("/home/ana")));
        let unsure = names_query(
            &query(&[], vec![Criterion::Tag("red".into())]),
            Path::new("/"),
            &known,
        );
        assert_eq!(
            (unsure.tag, unsure.kinds),
            (None, Vec::new()),
            "two spellings: each hit's tags decide"
        );
        let negated = names_query(
            &query(
                &[],
                vec![Criterion::Not(Box::new(Criterion::Kind(Kind::Folder)))],
            ),
            Path::new("/"),
            &known,
        );
        assert!(negated.kinds.is_empty());
    }

    #[test]
    fn office_types_are_documents_and_binaries_are_applications_but_ms_named_ones_are_neither() {
        for mime in [
            "application/msword",
            "application/vnd.ms-excel",
            "application/vnd.oasis.opendocument.text",
        ] {
            assert!(is_kind(mime, Kind::Document), "{mime}");
        }
        for mime in [
            "application/x-ms-dos-executable",
            "application/vnd.ms-fontobject",
            "application/x-ms-shortcut",
        ] {
            assert!(!is_kind(mime, Kind::Document), "{mime}");
        }
        for mime in ["application/x-pie-executable", "application/x-sharedlib"] {
            assert!(is_kind(mime, Kind::Application), "{mime}");
        }
    }

    #[test]
    fn criteria_check_kind_tag_name_and_date() {
        let root = std::env::temp_dir().join(format!("fushi-criteria-{}", std::process::id()));
        fs::create_dir_all(root.join("Fotos")).unwrap();
        let report = root.join("Old Report.pdf");
        fs::write(&report, "").unwrap();
        let mime = |path: &Path| match path.extension() {
            Some(_) => "application/pdf".to_owned(),
            None => "inode/directory".to_owned(),
        };
        let tags = |_: &Path| vec!["Rojo".to_owned()];
        let today = search::day_of(std::time::SystemTime::now());
        let meets_all = |path: &Path, criteria: &[Criterion]| meets(path, criteria, mime, tags);
        assert!(meets_all(
            &report,
            &[
                Criterion::Kind(Kind::Pdf),
                Criterion::Kind(Kind::Document),
                Criterion::Tag("rojo".into()),
                Criterion::Name("REPORT".into()),
                Criterion::Date(DateField::Modified, Comparison::OnOrAfter, today - 1),
            ]
        ));
        assert!(!meets_all(&report, &[Criterion::Kind(Kind::Image)]));
        let image_or_pdf = Criterion::Any(vec![
            Criterion::Kind(Kind::Image),
            Criterion::Kind(Kind::Pdf),
        ]);
        assert!(meets_all(&report, &[image_or_pdf]));
        assert!(!meets_all(
            &report,
            &[Criterion::Not(Box::new(Criterion::Kind(Kind::Pdf)))]
        ));
        assert!(!meets_all(&report, &[Criterion::Kind(Kind::Folder)]));
        assert!(meets_all(
            &root.join("Fotos"),
            &[Criterion::Kind(Kind::Folder)]
        ));
        assert!(!meets_all(
            &report,
            &[Criterion::Date(
                DateField::Modified,
                Comparison::Before,
                today - 1
            )]
        ));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_saved_search_file_round_trips_its_text_and_scope() {
        let text = " kind:pdf \"a\\b\"\nnext";
        let file = saved_search_file(text, "file:///home/me/Fotos");
        assert!(file.starts_with("[Fushi Search]\nVersion=1\nQuery=\\s"));
        assert_eq!(
            read_saved_search_file(&file),
            Some((text.to_owned(), "file:///home/me/Fotos".to_owned()))
        );
        assert_eq!(
            read_saved_search_file("[Desktop Entry]\nQuery=x\nScope=y\n"),
            None
        );
    }

    #[test]
    fn fts_terms_keeps_only_words_as_prefix_terms() {
        assert_eq!(
            fts_terms("Tax report-2024!").as_deref(),
            Some("tax* report* 2024*")
        );
        assert_eq!(
            fts_terms("\"x\" OR NEAR(y)").as_deref(),
            Some("x* or* near* y*")
        );
        assert_eq!(fts_terms("año").as_deref(), Some("año*"));
        assert_eq!(fts_terms(" -* "), None);
    }

    #[test]
    fn cursor_rows_reads_the_first_column_of_each_row() {
        let mut stream = Vec::new();
        for row in [["file:///a", "x"], ["file:///b%20c", ""]] {
            stream.extend(2i32.to_ne_bytes());
            stream.extend([0i32, 0].iter().flat_map(|kind| kind.to_ne_bytes()));
            let first = row[0].len() as i32;
            stream.extend(first.to_ne_bytes());
            stream.extend((first + 1 + row[1].len() as i32).to_ne_bytes());
            for value in row {
                stream.extend(value.as_bytes());
                stream.push(0);
            }
        }
        assert_eq!(cursor_rows(&stream), ["file:///a", "file:///b%20c"]);
        assert_eq!(cursor_rows(&stream[..10]), Vec::<String>::new());
    }
}
