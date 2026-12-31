//! Search: names and contents from the desktop's search service (`bk::search`: Haibara on Malaysia, Spotlight on
//! macOS), contents from LocalSearch where it runs, and the walk of docs/linux-integration.md section 9 where the
//! service does not answer.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use bk::search::{MetadataItem, MetadataQuery, Operator, Predicate, Time, Update, Value};

use crate::folder::{self, Item};
use crate::platform::sys;
use crate::plist::{self, Value as Plist};

use crate::search::{self, Comparison, Criterion, DateField, Kind, Query, iso_date};

/// How long a caller waits for the search service's first answer before it walks instead.
const ANSWER: Duration = Duration::from_secs(5);
/// How long a search waits for the next letter before it asks anyone, as GTK's search entry does
/// (https://docs.gtk.org/gtk4/property.SearchEntry.search-delay.html).
const TYPING: Duration = Duration::from_millis(150);

/// A search under way; dropping it stops its query and its walk at the next folder.
pub struct Search(Arc<AtomicBool>, mpsc::Sender<Option<Update>>);

impl Drop for Search {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
        // Wakes the thread, which sleeps until the service's next update.
        let _ = self.1.send(None);
    }
}

/// Finds what under `scope` (home for This Mac) matches `query`, on its own thread: `found` gets each batch of new
/// items with the paths gone since the last one, then what changes later while the search lives: an item renamed,
/// moved, retagged or rewritten comes back gone and new. The search service answers names and contents; LocalSearch
/// adds the contents it alone indexes; the walk covers what the service does not, so a search never stays blank
/// without it, as Nautilus pairs its engines (docs/linux-integration.md, section 9). Every result meets the query's
/// criteria.
pub fn search(
    query: search::Query,
    scope: PathBuf,
    found: impl Fn(Vec<Item>, Vec<PathBuf>) + Send + 'static,
) -> Search {
    let cancelled = Arc::new(AtomicBool::new(false));
    let stop = cancelled.clone();
    let (sender, updates) = mpsc::channel();
    let wake = sender.clone();
    std::thread::spawn(move || {
        // Only the drop of this search sends anything before its query starts.
        if updates.recv_timeout(TYPING).is_ok() {
            return;
        }
        let meets = |path: &Path| meets(path, &query.criteria, sys::mime_type, sys::tags);
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut hand_over = |items: Vec<Item>, gone: Vec<PathBuf>| {
            let gone: Vec<PathBuf> = gone.into_iter().filter(|path| seen.remove(path)).collect();
            let fresh: Vec<Item> = items
                .into_iter()
                .filter(|item| meets(&item.path) && seen.insert(item.path.clone()))
                .collect();
            if !fresh.is_empty() || !gone.is_empty() {
                found(fresh, gone);
            }
        };
        let _names = MetadataQuery::start(&names_query(&query, &scope), move |update| {
            let _ = sender.send(Some(update));
        });
        let mut complete = false;
        let answered = Instant::now() + ANSWER;
        while let Ok(Some(update)) =
            updates.recv_timeout(answered.saturating_duration_since(Instant::now()))
        {
            match update {
                Update::Gathered { complete: covered } => {
                    complete = covered;
                    break;
                }
                Update::Failed(_) => break,
                update => apply(update, &mut hand_over),
            }
        }
        beyond_index(&query, &scope, &stop, !complete, |items| {
            hand_over(items, Vec::new())
        });
        if stop.load(Ordering::Relaxed) {
            return;
        }
        while let Ok(Some(update)) = updates.recv() {
            apply(update, &mut hand_over);
        }
    });
    Search(cancelled, wake)
}

/// What `search` finds under `scope` before it starts to follow changes, at most `limit` items: the service's
/// answer where its index covers `scope`, else the walk, with LocalSearch's contents either way. The bool tells
/// whether the limit cut it short.
pub fn find(query: &search::Query, scope: &Path, limit: usize) -> (Vec<Item>, bool) {
    let meets = |path: &Path| meets(path, &query.criteria, sys::mime_type, sys::tags);
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut found = Vec::new();
    // One hit past the limit ends the search.
    let cut = AtomicBool::new(false);
    let mut take = |item: Item| {
        if !cut.load(Ordering::Relaxed) && !seen.contains(&item.path) && meets(&item.path) {
            match found.len() < limit {
                true => {
                    seen.insert(item.path.clone());
                    found.push(item);
                }
                false => cut.store(true, Ordering::Relaxed),
            }
        }
    };
    let indexed = gather(&names_query(query, scope));
    let walks = indexed.is_none();
    (indexed.into_iter().flatten())
        .take_while(|_| !cut.load(Ordering::Relaxed))
        .filter_map(found_item)
        .for_each(&mut take);
    beyond_index(query, scope, &cut, walks, |items| {
        items.into_iter().for_each(&mut take)
    });
    (found, cut.into_inner())
}

/// What the service's index does not answer: LocalSearch's content matches, then, when `walks`, the walk's names
/// under `scope`, a batch at a time, until `stop`.
// shortcut: LocalSearch gets the words only and its rows are checked against the criteria by the caller; push the
// criteria into the SPARQL when a criteria-only search over a big index shows the cost.
fn beyond_index(
    query: &search::Query,
    scope: &Path,
    stop: &AtomicBool,
    walks: bool,
    mut take: impl FnMut(Vec<Item>),
) {
    let found = |paths: &[PathBuf]| {
        paths
            .iter()
            .take_while(|_| !stop.load(Ordering::Relaxed))
            .filter_map(|path| folder::found_at(path))
            .collect()
    };
    if !query.words.is_empty() && !stop.load(Ordering::Relaxed) {
        take(found(&sys::content_matches(&query.words.join(" "), scope)));
    }
    if walks {
        let named = |path: &Path| name_has_words(path, &query.words);
        search::walk(scope, stop, named, |batch| take(found(&batch)));
    }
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

// A file from its size and mtime with no stat; a folder or a link is stat'ed, as the service keeps no folder date
// and a link's own type.
fn found_item(item: MetadataItem) -> Option<Item> {
    match item.kind {
        bk::search::Kind::File => folder::found(&item.path, false, item.size, item.modified, None),
        _ => folder::found_at(&item.path),
    }
}

/// The search service's query for a search under `scope`: the predicate this platform's service reads whole, or the
/// part Malaysia's holds. The criteria are still checked on each hit.
fn names_query(query: &search::Query, scope: &Path) -> bk::search::Query {
    let predicate = spotlight_predicate(query, sys::SEARCH_SERVICE_READS_ALL, false);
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
        // A folder's type is `inode/directory`, which no other kind takes: no second stat to tell it apart.
        Criterion::Kind(kind) => is_kind(&mime(path), *kind),
        Criterion::Tag(tag) => tags(path).iter().any(|name| name.eq_ignore_ascii_case(tag)),
        Criterion::Name(text) => name_has_words(path, std::slice::from_ref(text)),
        Criterion::Date(field, comparison, day, _) => std::fs::metadata(path)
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
/// `meets` checks the rest. With `relative`, a day counted from today stays a `$time` value, as a saved search needs;
/// a running query takes the date, the same day `meets` compares.
fn spotlight_predicate(query: &Query, everything: bool, relative: bool) -> String {
    let words = query.words.iter().map(|word| {
        let text = spotlight_text(word);
        format!("(kMDItemFSName == \"*{text}*\"cd || kMDItemTextContent == \"{text}*\"cdw)")
    });
    let criteria = query
        .criteria
        .iter()
        .filter(|criterion| everything || service_holds(criterion))
        .map(|criterion| criterion_predicate(criterion, relative));
    words.chain(criteria).collect::<Vec<_>>().join(" && ")
}

// Kinds other than folders come from the extension in the service and from the MIME type in `meets`, so they stay out.
fn service_holds(criterion: &Criterion) -> bool {
    match criterion {
        Criterion::Kind(kind) => *kind == Kind::Folder,
        Criterion::Tag(_) | Criterion::Name(_) => true,
        Criterion::Date(field, _, _, _) => *field == DateField::Modified,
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

fn criterion_predicate(criterion: &Criterion, relative: bool) -> String {
    match criterion {
        Criterion::Kind(Kind::Document) => {
            "(kMDItemContentTypeTree == \"public.composite-content\" || kMDItemContentTypeTree == \"public.text\")"
                .to_owned()
        }
        Criterion::Kind(kind) => format!("kMDItemContentTypeTree == \"{}\"", content_type(*kind)),
        Criterion::Tag(tag) => format!("kMDItemUserTags == \"{}\"cd", spotlight_text(tag)),
        Criterion::Name(name) => format!("kMDItemFSName == \"*{}*\"cd", spotlight_text(name)),
        Criterion::Date(field, comparison, day, time) => {
            let attribute = match field {
                DateField::Modified => "kMDItemFSContentChangeDate",
                DateField::Created => "kMDItemFSCreationDate",
            };
            // The day `days` after the criterion's: a week, month or year has no `$time` value a day later, so
            // that one is written as its date.
            let at = |sign: &str, days: i64| {
                let time = match time.as_ref().filter(|_| relative) {
                    Some(Time::Today(offset)) => Time::Today(offset + days),
                    Some(time) if days == 0 => time.clone(),
                    _ => Time::Iso(iso_date(day + days)),
                };
                format!("{attribute} {sign} {}", Value::Time(time))
            };
            match comparison {
                Comparison::Before => at("<", 0),
                Comparison::OnOrBefore => at("<", 1),
                Comparison::On => format!("({} && {})", at(">=", 0), at("<", 1)),
                Comparison::OnOrAfter => at(">=", 0),
                Comparison::After => at(">=", 1),
            }
        }
        Criterion::Not(inner) => format!("!({})", criterion_predicate(inner, relative)),
        Criterion::Any(any) => format!(
            "({})",
            any.iter()
                .map(|one| criterion_predicate(one, relative))
                .collect::<Vec<_>>()
                .join(" || ")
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
    let predicate = spotlight_predicate(&search::parse(text, today), true, true);
    ctappearance::replace_file(
        path,
        &saved_search_plist(text, &scope.to_string_lossy(), &predicate),
        0o644,
    )
}

const SAVED_SEARCH_BYTES: u64 = 1 << 20;

/// A `.savedSearch`'s text and scope (`saved_search`), from the XML or binary property list Finder or Fushi wrote.
pub fn read_saved_search(path: &Path) -> Option<(String, PathBuf)> {
    let plist = plist::parse(&crate::folder::head(path, SAVED_SEARCH_BYTES)?)?;
    let string = |key: &str| {
        let value = key
            .split('/')
            .try_fold(&plist, |at, part| match at.get(part)? {
                Plist::Array(items) => items.first(),
                value => Some(value),
            });
        match value? {
            Plist::String(text) => Some(text.clone()),
            _ => None,
        }
    };
    saved_search(string, search::day_of(std::time::SystemTime::now()))
}

/// A `.savedSearch`'s text and scope from its `string` values by key path (`RawQueryDict/SearchScopes` gives an
/// array's first): Fushi's own keys as typed, else Finder's `RawQuery` turned into the keywords Fushi's search reads
/// (`predicate_keywords`) and its first search scope. A scope that is no absolute path opens as the whole computer.
pub fn saved_search(
    string: impl Fn(&str) -> Option<String>,
    today: i64,
) -> Option<(String, PathBuf)> {
    if let (Some(text), Some(scope)) = (string("FushiQuery"), string("FushiScope")) {
        return Some((text, saved_scope(Some(&scope))));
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
/// Finder's would, never less; a query `bk::search` cannot read gives no keyword.
fn predicate_keywords(raw: &str, today: i64) -> String {
    let mut clauses = Vec::new();
    if let Some(predicate) = bk::search::Query::parse(&finder_forms(raw))
        .ok()
        .and_then(|query| query.predicate)
    {
        all_clauses(predicate, &mut clauses);
    }
    clauses
        .iter()
        .filter_map(|clause| clause_keyword(clause, today))
        .collect::<Vec<_>>()
        .join(" ")
}

// shortcut: Finder writes `**` for any attribute and a day offset as `-7d`, which `bk::search` at the pinned rev
// refuses; they become `*` and `-7` here, outside quoted text. Drop this once bk's parser reads both.
fn finder_forms(raw: &str) -> String {
    let (mut plain, mut quoted, mut escaped) = (String::new(), false, false);
    for char in raw.chars() {
        let skip = !quoted
            && match char {
                '*' => plain.ends_with('*'),
                ')' => {
                    let day_offset = plain.rsplit_once("$time.").is_some_and(|(_, time)| {
                        time.strip_suffix('d')
                            .and_then(|time| time.rsplit_once('('))
                            .is_some_and(|(_, days)| days.ends_with(|c: char| c.is_ascii_digit()))
                    });
                    if day_offset {
                        plain.pop();
                    }
                    false
                }
                _ => false,
            };
        quoted ^= char == '"' && !escaped;
        escaped = char == '\\' && !escaped;
        if !skip {
            plain.push(char);
        }
    }
    plain
}

// The clauses every result meets: `&&` groups opened up, at any depth.
fn all_clauses(predicate: Predicate, clauses: &mut Vec<Predicate>) {
    match predicate {
        Predicate::All(parts) => parts
            .into_iter()
            .for_each(|part| all_clauses(part, clauses)),
        one => clauses.push(one),
    }
}

// Keywords have no parentheses: a group inside `||` or `!` cannot be said, and neither can a negated word.
fn clause_keyword(clause: &Predicate, today: i64) -> Option<String> {
    let negated = |keyword: String| (!keyword.starts_with('"')).then(|| format!("-{keyword}"));
    match clause {
        Predicate::All(_) => None,
        Predicate::Any(parts) => {
            let any: Vec<String> = parts
                .iter()
                .map(|part| match part {
                    Predicate::Any(_) => None,
                    part => clause_keyword(part, today),
                })
                .collect::<Option<_>>()?;
            // `OR` joins criteria only. A word already looks in names and contents, so Finder's pair of them is it.
            match any.iter().find(|keyword| keyword.starts_with('"')) {
                Some(word) => any
                    .iter()
                    .all(|keyword| keyword == word || *keyword == format!("name:{word}"))
                    .then(|| word.clone()),
                None => Some(any.join(" OR ")),
            }
        }
        Predicate::Not(inner) => match &**inner {
            Predicate::Compare(_) => clause_keyword(inner, today).and_then(negated),
            _ => None,
        },
        Predicate::Compare(comparison) => {
            let equals = matches!(comparison.operator, Operator::Equal | Operator::NotEqual);
            let keyword = match (&comparison.value, comparison.attribute.as_str()) {
                (
                    Value::Time(time),
                    "kMDItemFSContentChangeDate" | "kMDItemContentModificationDate",
                ) => date_keyword("modified", comparison.operator, time, today),
                (Value::Time(time), "kMDItemFSCreationDate" | "kMDItemContentCreationDate") => {
                    date_keyword("created", comparison.operator, time, today)
                }
                (Value::Text { pattern, .. }, "kMDItemContentTypeTree") if equals => {
                    kind_of(pattern).map(|kind| format!("kind:{kind}"))
                }
                (Value::Text { pattern, .. }, attribute) if equals => {
                    let text = contained_text(pattern)?;
                    match attribute {
                        "kMDItemDisplayName" | "kMDItemFSName" => Some(format!("name:\"{text}\"")),
                        "kMDItemTextContent" | "*" => Some(format!("\"{text}\"")),
                        "kMDItemUserTags" => Some(format!("tag:\"{text}\"")),
                        _ => None,
                    }
                }
                _ => None,
            }?;
            match comparison.operator {
                Operator::NotEqual => negated(keyword),
                _ => Some(keyword),
            }
        }
    }
}

// The text a pattern looks for anywhere (`*x*`, `x*`); none for an empty one, or one with a wildcard inside, which
// no keyword says.
fn contained_text(pattern: &str) -> Option<String> {
    let (mut text, mut escaped) = (String::new(), false);
    for char in pattern.trim_matches('*').chars() {
        match char {
            '\\' if !escaped => escaped = true,
            '*' | '?' if !escaped => return None,
            '"' => escaped = false,
            char => {
                text.push(char);
                escaped = false;
            }
        }
    }
    (!text.is_empty()).then_some(text)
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

// A date clause's keyword: the day of `$time.iso(YYYY-MM-DD…)`, or one counted from today, which stays counted.
fn date_keyword(key: &str, operator: Operator, time: &Time, today: i64) -> Option<String> {
    let day = match time {
        Time::Iso(iso) => iso.get(..10)?.to_owned(),
        Time::Today(0) => "today".to_owned(),
        Time::Today(offset) => format!("today{offset:+}"),
        Time::ThisWeek(0) => "thisweek".to_owned(),
        Time::ThisMonth(0) => "thismonth".to_owned(),
        Time::ThisYear(0) => "thisyear".to_owned(),
        _ => return None,
    };
    let sign = match operator {
        Operator::Equal => "",
        Operator::NotEqual => return None,
        Operator::Less => "<",
        Operator::LessOrEqual => "<=",
        Operator::Greater => ">",
        Operator::GreaterOrEqual => ">=",
    };
    let keyword = format!("{key}:{sign}{day}");
    // A date Fushi's search cannot read would stay a word and find nothing.
    (!search::parse(&keyword, today).criteria.is_empty()).then_some(keyword)
}

fn saved_search_plist(text: &str, scope: &str, predicate: &str) -> Vec<u8> {
    let pair = |key: &str, value: Plist| (key.to_owned(), value);
    let scopes = || Plist::Array(vec![Plist::from(scope)]);
    plist::to_xml(&Plist::Dict(vec![
        pair("CompatibleVersion", Plist::Int(1)),
        pair("FushiQuery", Plist::from(text)),
        pair("FushiScope", Plist::from(scope)),
        pair("RawQuery", Plist::from(predicate)),
        pair(
            "RawQueryDict",
            Plist::Dict(vec![
                pair("RawQuery", Plist::from(predicate)),
                pair("SearchScopes", scopes()),
            ]),
        ),
        pair(
            "SearchCriteria",
            Plist::Dict(vec![pair("FXScopeArrayOfPaths", scopes())]),
        ),
    ]))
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
    fn the_service_query_holds_words_in_names_or_contents_tags_folders_and_modified_dates_only() {
        let query = search::parse(
            "tax tag:Work kind:folder kind:pdf modified:>=2026-11-30 created:2026-01-01",
            0,
        );
        assert_eq!(
            spotlight_predicate(&query, false, false),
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
                Criterion::Date(DateField::Modified, Comparison::OnOrAfter, today - 1, None),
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
                today - 1,
                None
            )]
        ));
        fs::remove_dir_all(root).unwrap();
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
        let today = 0;
        assert_eq!(
            predicate_keywords(
                r#"(kMDItemContentTypeTree = "public.image"cd) && (kMDItemFSContentChangeDate >= $time.today(-7)) && (kMDItemDisplayName = "*viaje*"cdw) && (kMDItemUserTags = "Rojo"cd)"#,
                today
            ),
            r#"kind:image modified:>=today-7 name:"viaje" tag:"Rojo""#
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
    fn a_raw_query_is_read_by_its_groups_and_quotes_not_by_its_text() {
        let keywords = |raw: &str| predicate_keywords(raw, 0);
        // The nested group cannot be said, so the whole `||` is left out: more than Finder finds, never less.
        assert_eq!(
            keywords(
                r#"(kMDItemUserTags = "Rojo"cd || (kMDItemContentTypeTree = "public.image" && kMDItemDisplayName = "*x*"cd))"#
            ),
            ""
        );
        assert_eq!(
            keywords(r#"kMDItemDisplayName = "*a&&b||c*"cd"#),
            r#"name:"a&&b||c""#
        );
        assert_eq!(
            keywords(
                r#"(kMDItemContentTypeTree = "public.image") || (kMDItemContentTypeTree = "com.adobe.pdf")"#
            ),
            "kind:image OR kind:pdf"
        );
        assert_eq!(
            keywords(
                r#"(kMDItemUserTags = "Rojo"cd && (kMDItemContentTypeTree = public.folder && !(kMDItemFSName = "*(old)*"c)))"#
            ),
            r#"tag:"Rojo" kind:folder -name:"(old)""#
        );
        // Finder's own forms: `**`, a day offset with `d`, `InRange`, and a word as a name-or-contents pair.
        assert_eq!(
            keywords(
                r#"(** = "tax*"cdw) && InRange(kMDItemFSContentChangeDate,$time.today(-7d),$time.today(+1d)) && (kMDItemFSCreationDate >= $time.this_week)"#
            ),
            r#""tax" modified:>=today-7 modified:<=today+1 created:>=thisweek"#
        );
        assert_eq!(
            keywords(r#"(kMDItemFSName == "*tax*"cd || kMDItemTextContent == "tax*"cdw)"#),
            r#""tax""#
        );
        assert_eq!(
            keywords(r#"kMDItemFSName == "*a*b*"cd && kMDItemUserTags == "7d)**""#),
            r#"tag:"7d)""#
        );
        assert_eq!(keywords(r#"kMDItemFSName == "*x"#), "");
    }

    #[test]
    fn a_saved_search_keeps_its_days_counted_from_today_and_no_relative_scope() {
        let query = search::parse(
            "modified:>=today-7 created:today modified:>=thismonth",
            20_000,
        );
        assert_eq!(
            spotlight_predicate(&query, true, true),
            "kMDItemFSContentChangeDate >= $time.today(-7) && \
             (kMDItemFSCreationDate >= $time.today(0) && kMDItemFSCreationDate < $time.today(1)) && \
             kMDItemFSContentChangeDate >= $time.this_month(0)"
        );
        assert_eq!(
            predicate_keywords(&spotlight_predicate(&query, true, true), 0),
            "modified:>=today-7 created:>=today created:<today+1 modified:>=thismonth"
        );
        assert_eq!(
            spotlight_predicate(&query, true, false),
            "kMDItemFSContentChangeDate >= $time.iso(2024-09-27) && \
             (kMDItemFSCreationDate >= $time.iso(2024-10-04) && kMDItemFSCreationDate < $time.iso(2024-10-05)) && \
             kMDItemFSContentChangeDate >= $time.iso(2024-10-01)"
        );
        let saved = |scope: &str| {
            let string = |key: &str| match key {
                "FushiQuery" => Some("kind:pdf".to_owned()),
                "FushiScope" => Some(scope.to_owned()),
                _ => None,
            };
            saved_search(string, 0).unwrap().1
        };
        assert_eq!(saved("/home/ana"), PathBuf::from("/home/ana"));
        assert_eq!(saved("../.."), crate::platform::this_computer());
    }

    #[test]
    fn a_query_with_criteria_becomes_a_spotlight_predicate() {
        let query = search::parse("a*b kind:pdf tag:Rojo modified:2026-11-30", 0);
        assert_eq!(
            spotlight_predicate(&query, true, false),
            "(kMDItemFSName == \"*a\\*b*\"cd || kMDItemTextContent == \"a\\*b*\"cdw) && \
             kMDItemContentTypeTree == \"com.adobe.pdf\" && kMDItemUserTags == \"Rojo\"cd && \
             (kMDItemFSContentChangeDate >= $time.iso(2026-11-30) && \
             kMDItemFSContentChangeDate < $time.iso(2026-12-01))"
        );
        let query = search::parse("kind:pdf OR kind:image -tag:Rojo", 0);
        assert_eq!(
            spotlight_predicate(&query, true, false),
            "(kMDItemContentTypeTree == \"com.adobe.pdf\" || kMDItemContentTypeTree == \"public.image\") && \
             !(kMDItemUserTags == \"Rojo\"cd)"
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
