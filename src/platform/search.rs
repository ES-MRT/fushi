//! Search: names and contents from the desktop's search service (`bk::search`: Haibara on Malaysia, Spotlight on
//! macOS), contents from LocalSearch where it runs, and the walk of docs/linux-integration.md section 9 where the
//! service does not answer.

use std::collections::{HashSet, VecDeque};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use bk::search::{MetadataItem, MetadataQuery, Update};

use crate::folder::{self, Item};
use crate::platform::sys;
use std::io;

use crate::search::{self, Comparison, Criterion, DateField, Kind, Query, iso_date};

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

/// Finds what under `scope` (home for This Mac) matches `query`, on its own thread: `found` gets each batch of new
/// items with the paths gone since the last one, then an empty batch with `true` once the first answer is complete,
/// then what changes later while the search lives: an item renamed, moved, retagged or rewritten comes back gone and
/// new. The search service answers names and contents; LocalSearch adds the contents it alone indexes; the walk
/// covers what the service does not, so a search never stays blank without it, as Nautilus pairs its engines
/// (docs/linux-integration.md, section 9). Every result meets the query's criteria.
pub fn search(
    query: search::Query,
    scope: PathBuf,
    found: impl Fn(Vec<Item>, Vec<PathBuf>, bool) + Send + 'static,
) -> Search {
    let cancelled = Arc::new(AtomicBool::new(false));
    let stop = cancelled.clone();
    std::thread::spawn(move || {
        let meets = |path: &Path| meets(path, &query.criteria, sys::mime_type, sys::tags);
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut hand_over = |items: Vec<Item>, gone: Vec<PathBuf>| {
            let gone: Vec<PathBuf> = gone.into_iter().filter(|path| seen.remove(path)).collect();
            let fresh: Vec<Item> = items
                .into_iter()
                .filter(|item| meets(&item.path) && seen.insert(item.path.clone()))
                .collect();
            if !fresh.is_empty() || !gone.is_empty() {
                found(fresh, gone, false);
            }
        };
        let (sender, updates) = mpsc::channel();
        let _names = MetadataQuery::start(&names_query(&query, &scope), move |update| {
            let _ = sender.send(update);
        });
        let mut complete = false;
        while let Some(update) = next(&updates, &stop, ANSWER) {
            match update {
                Update::Gathered { complete: covered } => {
                    complete = covered;
                    break;
                }
                Update::Failed(_) => break,
                update => apply(update, &mut hand_over),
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
                Vec::new(),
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
                    Vec::new(),
                )
            });
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
        found(Vec::new(), Vec::new(), true);
        while let Some(update) = next(&updates, &stop, Duration::MAX) {
            apply(update, &mut hand_over);
        }
    });
    Search(cancelled)
}

// An update as new items and gone paths: a changed item is gone and new, so it is read again and checked again.
fn apply(update: Update, hand_over: &mut impl FnMut(Vec<Item>, Vec<PathBuf>)) {
    match update {
        Update::Added(items) => hand_over(
            items.into_iter().filter_map(found_item).collect(),
            Vec::new(),
        ),
        Update::Changed(items) => {
            let gone = items.iter().map(|item| item.path.clone()).collect();
            hand_over(items.into_iter().filter_map(found_item).collect(), gone);
        }
        Update::Removed(paths) => hand_over(Vec::new(), paths),
        Update::Gathered { .. } | Update::Failed(_) => {}
    }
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

/// The search service's query for a search under `scope`: the predicate this platform's service reads whole, or the
/// part Malaysia's holds. The criteria are still checked on each hit.
fn names_query(query: &search::Query, scope: &Path) -> bk::search::Query {
    let predicate = spotlight_predicate(query, sys::SEARCH_SERVICE_READS_ALL);
    bk::search::Query {
        predicate: bk::search::Query::parse(&predicate)
            .ok()
            .and_then(|parsed| parsed.predicate),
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

/// Every word (in a name or in the contents) and criterion of `query` as a Spotlight predicate, as a `.savedSearch`'s
/// `RawQuery` holds it; without `everything`, only the criteria Malaysia's search service holds (`service_holds`), as
/// `meets` checks the rest.
pub fn spotlight_predicate(query: &Query, everything: bool) -> String {
    let words = query.words.iter().map(|word| {
        let text = spotlight_text(word);
        format!("(kMDItemFSName == \"*{text}*\"cd || kMDItemTextContent == \"{text}*\"cdw)")
    });
    let criteria = query
        .criteria
        .iter()
        .filter(|criterion| everything || service_holds(criterion))
        .map(criterion_predicate);
    words.chain(criteria).collect::<Vec<_>>().join(" && ")
}

// Kinds other than folders come from the extension in the service and from the MIME type in `meets`, so they stay out.
fn service_holds(criterion: &Criterion) -> bool {
    match criterion {
        Criterion::Kind(kind) => *kind == Kind::Folder,
        Criterion::Tag(_) | Criterion::Name(_) => true,
        Criterion::Date(field, _, _) => *field == DateField::Modified,
        Criterion::Not(inner) => service_holds(inner),
        Criterion::Any(any) => any.iter().all(service_holds),
    }
}

// User text sits inside a quoted Spotlight string: escaped, it cannot end the string or add a wildcard.
fn spotlight_text(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('*', "\\*")
        .replace('?', "\\?")
}

fn criterion_predicate(criterion: &Criterion) -> String {
    match criterion {
        Criterion::Kind(Kind::Document) => {
            "(kMDItemContentTypeTree == \"public.composite-content\" || kMDItemContentTypeTree == \"public.text\")"
                .to_owned()
        }
        Criterion::Kind(kind) => format!("kMDItemContentTypeTree == \"{}\"", content_type(*kind)),
        Criterion::Tag(tag) => format!("kMDItemUserTags == \"{}\"cd", spotlight_text(tag)),
        Criterion::Name(name) => format!("kMDItemFSName == \"*{}*\"cd", spotlight_text(name)),
        Criterion::Date(field, comparison, day) => {
            let attribute = match field {
                DateField::Modified => "kMDItemFSContentChangeDate",
                DateField::Created => "kMDItemFSCreationDate",
            };
            let at = |sign: &str, day: i64| format!("{attribute} {sign} $time.iso({})", iso_date(day));
            match comparison {
                Comparison::Before => at("<", *day),
                Comparison::OnOrBefore => at("<", day + 1),
                Comparison::On => format!("({} && {})", at(">=", *day), at("<", day + 1)),
                Comparison::OnOrAfter => at(">=", *day),
                Comparison::After => at(">=", day + 1),
            }
        }
        Criterion::Not(inner) => format!("!({})", criterion_predicate(inner)),
        Criterion::Any(any) => format!(
            "({})",
            any.iter().map(criterion_predicate).collect::<Vec<_>>().join(" || ")
        ),
    }
}

// The uniform type each `kind:` names; a file's `kMDItemContentTypeTree` holds every type it conforms to.
fn content_type(kind: Kind) -> &'static str {
    match kind {
        Kind::Application => "com.apple.application",
        Kind::Archive => "public.archive",
        Kind::Document => "public.composite-content",
        Kind::Folder => "public.folder",
        Kind::Image => "public.image",
        Kind::Movie => "public.movie",
        Kind::Music => "public.audio",
        Kind::Pdf => "com.adobe.pdf",
        Kind::Presentation => "public.presentation",
        Kind::Text => "public.text",
    }
}

/// Writes a search to `path` as Finder's `.savedSearch`: its `RawQuery` and scope keys, so Finder opens it, and the
/// search field's text and scope under Fushi's own keys, so Fushi opens it as typed.
pub fn save_search(path: &Path, text: &str, scope: &Path) -> io::Result<()> {
    let today = search::day_of(std::time::SystemTime::now());
    let predicate = spotlight_predicate(&search::parse(text, today), true);
    std::fs::write(
        path,
        saved_search_plist(text, &scope.to_string_lossy(), &predicate),
    )
}

/// A `.savedSearch`'s text and scope from its `string` values by key path (`RawQueryDict/SearchScopes` gives an
/// array's first): Fushi's own keys as typed, else Finder's `RawQuery` turned into the keywords Fushi's search reads
/// (`predicate_keywords`) and its first search scope.
pub fn saved_search(
    string: impl Fn(&str) -> Option<String>,
    today: i64,
) -> Option<(String, PathBuf)> {
    if let (Some(text), Some(scope)) = (string("FushiQuery"), string("FushiScope")) {
        return Some((text, PathBuf::from(scope)));
    }
    let text = predicate_keywords(&string("RawQuery")?, today);
    let scope = string("RawQueryDict/SearchScopes")
        .or_else(|| string("SearchCriteria/FXScopeArrayOfPaths"));
    Some((text, saved_scope(scope.as_deref())))
}

// A saved search's scope: a folder path, the user's files (`kMDQueryScopeHome`, `kMDQueryScopeMyFiles`) as home, else
// the whole computer.
fn saved_scope(scope: Option<&str>) -> PathBuf {
    match scope {
        Some(path) if path.starts_with('/') => PathBuf::from(path),
        Some("kMDQueryScopeHome" | "kMDQueryScopeMyFiles") => {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
        }
        _ => crate::platform::this_computer(),
    }
}

/// A Finder `RawQuery` as the keywords Fushi's search reads: each top-level `&&` clause on a kind, a name, the
/// contents, a tag or a modified or created date, an `||` group of them as `OR`, and `!=` or `!(…)` as `-`. A clause
/// Fushi cannot express (another attribute, or a group with one) is left out whole, so the search finds more than
/// Finder's would, never less.
fn predicate_keywords(raw: &str, today: i64) -> String {
    raw.split("&&")
        .filter_map(|clause| clause_keyword(clause.trim(), today))
        .collect::<Vec<_>>()
        .join(" ")
}

fn clause_keyword(clause: &str, today: i64) -> Option<String> {
    let clause = clause
        .strip_prefix('(')
        .and_then(|inner| inner.strip_suffix(')'))
        .unwrap_or(clause)
        .trim();
    if let Some(negated) = clause.strip_prefix('!') {
        return match negated.contains("||") {
            true => None,
            false => clause_keyword(negated.trim(), today).map(|keyword| format!("-{keyword}")),
        };
    }
    if clause.contains("||") {
        let any: Option<Vec<String>> = clause
            .split("||")
            .map(|one| clause_keyword(one.trim(), today))
            .collect();
        return any.map(|any| any.join(" OR "));
    }
    if let Some((attribute, value)) = clause.split_once("!=") {
        return clause_keyword(&format!("{attribute}={value}"), today)
            .map(|keyword| format!("-{keyword}"));
    }
    let (at, sign) = [">=", "<=", "!=", "==", "=", "<", ">"]
        .iter()
        .find_map(|sign| Some((clause.find(sign)?, *sign)))?;
    let attribute = clause[..at].trim();
    let value = clause[at + sign.len()..].trim();
    // A quoted value may carry Spotlight's modifiers after its closing quote (`"x*"cdw`).
    let value = match value.strip_prefix('"') {
        Some(quoted) => &quoted[..quoted.rfind('"')?],
        None => value,
    };
    let text = value.trim_matches('*').replace('"', "");
    let equals = sign == "=" || sign == "==";
    match attribute {
        "kMDItemContentTypeTree" if equals => kind_of(value).map(|kind| format!("kind:{kind}")),
        "kMDItemDisplayName" | "kMDItemFSName" if equals && !text.is_empty() => {
            Some(format!("name:\"{text}\""))
        }
        "kMDItemTextContent" | "**" | "*" if equals && !text.is_empty() => {
            Some(format!("\"{text}\""))
        }
        "kMDItemUserTags" if equals && !text.is_empty() => Some(format!("tag:\"{text}\"")),
        "kMDItemFSContentChangeDate" | "kMDItemContentModificationDate" => {
            date_keyword("modified", sign, value, today)
        }
        "kMDItemFSCreationDate" | "kMDItemContentCreationDate" => {
            date_keyword("created", sign, value, today)
        }
        _ => None,
    }
}

// The `kind:` value of a uniform type `content_type` names.
fn kind_of(content_type: &str) -> Option<&'static str> {
    Some(match content_type {
        "com.apple.application" | "com.apple.application-bundle" => "application",
        "public.archive" => "archive",
        "public.composite-content" | "public.content" => "document",
        "public.folder" => "folder",
        "public.image" => "image",
        "public.movie" => "movie",
        "public.audio" => "music",
        "com.adobe.pdf" => "pdf",
        "public.presentation" => "presentation",
        "public.text" => "text",
        _ => return None,
    })
}

// A date clause's keyword: `$time.iso(YYYY-MM-DD…)`, `$time.today` or `$time.today(N)` (days from today).
fn date_keyword(key: &str, sign: &str, value: &str, today: i64) -> Option<String> {
    let day = match value.strip_prefix("$time.iso(") {
        Some(iso) => iso.get(..10)?.to_owned(),
        None => {
            let offset = match value.strip_prefix("$time.today") {
                Some("") => 0,
                Some(rest) => rest
                    .strip_prefix('(')?
                    .strip_suffix(')')?
                    .trim()
                    .parse::<i64>()
                    .ok()?,
                None => return None,
            };
            search::iso_date(today + offset)
        }
    };
    let sign = match sign {
        "=" | "==" => "",
        "!=" => return None,
        sign => sign,
    };
    Some(format!("{key}:{sign}{day}"))
}

fn saved_search_plist(text: &str, scope: &str, predicate: &str) -> String {
    let (text, scope, predicate) = (escape_xml(text), escape_xml(scope), escape_xml(predicate));
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CompatibleVersion</key>
	<integer>1</integer>
	<key>FushiQuery</key>
	<string>{text}</string>
	<key>FushiScope</key>
	<string>{scope}</string>
	<key>RawQuery</key>
	<string>{predicate}</string>
	<key>RawQueryDict</key>
	<dict>
		<key>RawQuery</key>
		<string>{predicate}</string>
		<key>SearchScopes</key>
		<array>
			<string>{scope}</string>
		</array>
	</dict>
	<key>SearchCriteria</key>
	<dict>
		<key>FXScopeArrayOfPaths</key>
		<array>
			<string>{scope}</string>
		</array>
	</dict>
</dict>
</plist>
"#
    )
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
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
    fn the_service_query_holds_words_in_names_or_contents_tags_folders_and_modified_dates_only() {
        let query = search::parse(
            "tax tag:Work kind:folder kind:pdf modified:>=2026-11-30 created:2026-01-01",
            0,
        );
        assert_eq!(
            spotlight_predicate(&query, false),
            "(kMDItemFSName == \"*tax*\"cd || kMDItemTextContent == \"tax*\"cdw) && kMDItemUserTags == \"Work\"cd && \
             kMDItemContentTypeTree == \"public.folder\" && kMDItemFSContentChangeDate >= $time.iso(2026-11-30)"
        );
        let asked = names_query(&query, Path::new("/home/ana"));
        assert!(asked.predicate.is_some());
        assert_eq!(asked.scope.as_deref(), Some(Path::new("/home/ana")));
        let pdf = names_query(&search::parse("kind:pdf", 0), Path::new("/"));
        assert_eq!(pdf.predicate.is_some(), sys::SEARCH_SERVICE_READS_ALL);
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
    fn negations_and_any_groups_become_spotlight_operators() {
        let query = search::parse("kind:pdf OR kind:image -tag:Rojo", 0);
        assert_eq!(
            spotlight_predicate(&query, true),
            "(kMDItemContentTypeTree == \"com.adobe.pdf\" || kMDItemContentTypeTree == \"public.image\") && \
             !(kMDItemUserTags == \"Rojo\"cd)"
        );
    }

    #[test]
    fn a_saved_search_keeps_finders_keys_and_reads_back_as_typed() {
        let path = std::env::temp_dir().join(format!("fushi-{}.savedSearch", std::process::id()));
        save_search(&path, "a<b & c kind:pdf", Path::new("/tmp/Fotos & más")).unwrap();
        let plist = std::fs::read_to_string(&path).unwrap();
        assert!(plist.contains("<key>RawQuery</key>"));
        assert!(plist.contains("kMDItemContentTypeTree == \"com.adobe.pdf\""));
        assert_eq!(
            crate::platform::read_saved_search(&path),
            Some(("a<b & c kind:pdf".into(), PathBuf::from("/tmp/Fotos & más")))
        );
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_finder_raw_query_becomes_the_keywords_fushi_can_express() {
        let Criterion::Date(_, _, today) = search::parse("modified:2026-11-30", 0).criteria[0]
        else {
            unreachable!()
        };
        assert_eq!(
            predicate_keywords(
                r#"(kMDItemContentTypeTree = "public.image"cd) && (kMDItemFSContentChangeDate >= $time.today(-7)) && (kMDItemDisplayName = "*viaje*"cdw) && (kMDItemUserTags = "Rojo"cd)"#,
                today
            ),
            r#"kind:image modified:>=2026-11-23 name:"viaje" tag:"Rojo""#
        );
        assert_eq!(
            predicate_keywords(
                r#"(kMDItemLastUsedDate = "*") && ((kMDItemContentTypeTree = public.content) || (kMDItemContentTypeTree = public.archive))"#,
                today
            ),
            "kind:document OR kind:archive"
        );
        assert_eq!(
            predicate_keywords(
                r#"(kMDItemContentTypeTree = public.content) || (kMDItemContentTypeTree = "com.microsoft.*"cdw)"#,
                today
            ),
            ""
        );
        assert_eq!(
            predicate_keywords(
                "kMDItemFSCreationDate < $time.iso(2026-01-05T00:00:00Z)",
                today
            ),
            "created:<2026-01-05"
        );
        assert_eq!(
            predicate_keywords(
                r#"((kMDItemContentTypeTree = public.image) || (kMDItemContentTypeTree = "com.adobe.pdf"cd)) && (kMDItemUserTags != "Rojo"cd) && !(kMDItemDisplayName = "*borrador*"cd)"#,
                today
            ),
            r#"kind:image OR kind:pdf -tag:"Rojo" -name:"borrador""#
        );
        assert_eq!(
            saved_scope(Some("kMDQueryScopeComputer")),
            crate::platform::this_computer()
        );
    }

    #[test]
    fn a_query_with_criteria_becomes_a_spotlight_predicate() {
        let query = search::parse("a*b kind:pdf tag:Rojo modified:2026-11-30", 0);
        assert_eq!(
            spotlight_predicate(&query, true),
            "(kMDItemFSName == \"*a\\*b*\"cd || kMDItemTextContent == \"a\\*b*\"cdw) && \
             kMDItemContentTypeTree == \"com.adobe.pdf\" && kMDItemUserTags == \"Rojo\"cd && \
             (kMDItemFSContentChangeDate >= $time.iso(2026-11-30) && \
             kMDItemFSContentChangeDate < $time.iso(2026-12-01))"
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
