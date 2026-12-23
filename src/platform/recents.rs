//! `$XDG_DATA_HOME/recently-used.xbel`, the Desktop Bookmark spec file GTK keeps, read and written as GLib's
//! GBookmarkFile does: the whole file is rewritten from the fields below.
//! https://wiki.freedesktop.org/Specifications/desktop-bookmark-spec/

use quick_xml::events::Event;

use crate::platform::xdg;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Application {
    pub name: String,
    /// As stored: GLib shell-quotes it (`'gedit %u'`).
    pub exec: String,
    pub modified: String,
    pub count: u32,
}

/// One bookmark. Times stay as read (ISO 8601, compared through `seconds`); an empty one is left out on write.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bookmark {
    pub href: String,
    pub added: String,
    pub modified: String,
    pub visited: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub mime: String,
    /// `bookmark:icon` as (href, type).
    pub icon: Option<(String, String)>,
    pub groups: Vec<String>,
    pub applications: Vec<Application>,
    pub private: bool,
}

/// GTK keeps 1000 items at most and drops the first ones in the file (`MAX_LIST_SIZE` in gtkrecentmanager.c).
pub const MAX_ITEMS: usize = 1000;
pub const FOLDER: &str = "inode/directory";
/// GTK drops an item once the whole days since its `modified` pass 30 (`gtk-recent-files-max-age`).
pub const MAX_AGE_DAYS: i64 = 30;

#[derive(Clone, Copy)]
enum Text {
    Title,
    Description,
    Group,
}

fn finish(bookmark: &mut Bookmark, kind: Text, text: String) {
    match kind {
        Text::Title => bookmark.title = Some(text),
        Text::Description => bookmark.description = Some(text),
        Text::Group => bookmark.groups.push(text),
    }
}

/// The bookmarks of a file; None when it is not well-formed, so a rewrite never drops what it could not read.
pub fn parse(xml: &str) -> Option<Vec<Bookmark>> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let mut bookmarks = Vec::new();
    let mut current: Option<Bookmark> = None;
    let mut text: Option<(Text, String)> = None;
    loop {
        let event = reader.read_event().ok()?;
        match &event {
            Event::Eof => break,
            Event::Start(element) | Event::Empty(element) => {
                let empty = matches!(event, Event::Empty(_));
                let value = |name: &[u8]| xdg::attribute(element, name).unwrap_or_default();
                // An application's old `timestamp` attribute holds Unix seconds; GLib still reads it.
                let modified = || {
                    xdg::attribute(element, b"modified")
                        .or_else(|| {
                            Some(iso8601(
                                xdg::attribute(element, b"timestamp")?.parse().ok()?,
                            ))
                        })
                        .unwrap_or_default()
                };
                let name = element.local_name();
                if name.as_ref() == b"bookmark" {
                    current = Some(Bookmark {
                        href: value(b"href"),
                        added: value(b"added"),
                        modified: value(b"modified"),
                        visited: value(b"visited"),
                        mime: "application/octet-stream".to_owned(),
                        ..Bookmark::default()
                    });
                    if empty {
                        bookmarks.extend(current.take());
                    }
                } else if let Some(bookmark) = current.as_mut() {
                    let kind = match name.as_ref() {
                        b"title" => Some(Text::Title),
                        b"desc" => Some(Text::Description),
                        b"group" => Some(Text::Group),
                        b"mime-type" => {
                            bookmark.mime = value(b"type");
                            None
                        }
                        b"icon" => {
                            bookmark.icon = Some((value(b"href"), value(b"type")));
                            None
                        }
                        b"application" => {
                            bookmark.applications.push(Application {
                                name: value(b"name"),
                                exec: value(b"exec"),
                                modified: modified(),
                                count: value(b"count").parse().unwrap_or(1),
                            });
                            None
                        }
                        b"private" => {
                            bookmark.private = true;
                            None
                        }
                        _ => None,
                    };
                    match kind {
                        Some(kind) if empty => finish(bookmark, kind, String::new()),
                        Some(kind) => text = Some((kind, String::new())),
                        None => {}
                    }
                }
            }
            Event::Text(content) => {
                if let Some((_, text)) = &mut text {
                    text.push_str(&content.decode().ok()?);
                }
            }
            Event::GeneralRef(reference) => {
                if let Some((_, text)) = &mut text {
                    text.push_str(&xdg::entity(reference)?);
                }
            }
            Event::End(element) => {
                if element.local_name().as_ref() == b"bookmark" {
                    bookmarks.extend(current.take());
                } else if let (Some((kind, value)), Some(bookmark)) =
                    (text.take(), current.as_mut())
                {
                    finish(bookmark, kind, value);
                }
            }
            _ => {}
        }
    }
    Some(bookmarks)
}

pub fn write(bookmarks: &[Bookmark]) -> String {
    let escape = |text: &str| quick_xml::escape::escape(text).into_owned();
    // GLib writes a date only when it has one; an empty date makes it reject the whole file.
    let date = |name: &str, value: &str| {
        if value.is_empty() {
            String::new()
        } else {
            format!(" {name}=\"{}\"", escape(value))
        }
    };
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xbel version=\"1.0\"\n      xmlns:bookmark=\"http://www.freedesktop.org/standards/desktop-bookmarks\"\n      xmlns:mime=\"http://www.freedesktop.org/standards/shared-mime-info\"\n>\n",
    );
    for bookmark in bookmarks {
        xml += &format!(
            "  <bookmark href=\"{}\"{}{}{}>\n",
            escape(&bookmark.href),
            date("added", &bookmark.added),
            date("modified", &bookmark.modified),
            date("visited", &bookmark.visited)
        );
        if let Some(title) = &bookmark.title {
            xml += &format!("    <title>{}</title>\n", escape(title));
        }
        if let Some(description) = &bookmark.description {
            xml += &format!("    <desc>{}</desc>\n", escape(description));
        }
        xml += &format!(
            "    <info>\n      <metadata owner=\"http://freedesktop.org\">\n        <mime:mime-type type=\"{}\"/>\n",
            escape(&bookmark.mime)
        );
        if let Some((href, kind)) = &bookmark.icon {
            xml += &format!(
                "        <bookmark:icon href=\"{}\" type=\"{}\"/>\n",
                escape(href),
                escape(kind)
            );
        }
        if !bookmark.groups.is_empty() {
            xml += "        <bookmark:groups>\n";
            for group in &bookmark.groups {
                xml += &format!(
                    "          <bookmark:group>{}</bookmark:group>\n",
                    escape(group)
                );
            }
            xml += "        </bookmark:groups>\n";
        }
        xml += "        <bookmark:applications>\n";
        for application in &bookmark.applications {
            xml += &format!(
                "          <bookmark:application name=\"{}\" exec=\"{}\"{} count=\"{}\"/>\n",
                escape(&application.name),
                escape(&application.exec),
                date("modified", &application.modified),
                application.count
            );
        }
        xml += "        </bookmark:applications>\n";
        if bookmark.private {
            xml += "        <bookmark:private/>\n";
        }
        xml += "      </metadata>\n    </info>\n  </bookmark>\n";
    }
    xml + "</xbel>\n"
}

/// Records that `application` (name, `exec` with `%u`) used `href` at `now`, as `gtk_recent_manager_add_full`
/// does: public, its exec shell-quoted, the newest `MAX_ITEMS` kept.
pub fn add(
    bookmarks: &mut Vec<Bookmark>,
    href: &str,
    mime: &str,
    application: (&str, &str),
    now: &str,
) {
    let index = match bookmarks.iter().position(|bookmark| bookmark.href == href) {
        Some(index) => index,
        None => {
            bookmarks.push(Bookmark {
                href: href.to_owned(),
                added: now.to_owned(),
                visited: now.to_owned(),
                ..Bookmark::default()
            });
            bookmarks.len() - 1
        }
    };
    let bookmark = &mut bookmarks[index];
    bookmark.modified = now.to_owned();
    bookmark.mime = mime.to_owned();
    bookmark.private = false;
    let (name, exec) = application;
    // g_shell_quote, as g_bookmark_file_set_application_info stores it.
    let exec = format!("'{}'", exec.replace('\'', "'\\''"));
    match bookmark
        .applications
        .iter_mut()
        .find(|known| known.name == name)
    {
        Some(known) => {
            known.count += 1;
            known.modified = now.to_owned();
            known.exec = exec;
        }
        None => bookmark.applications.push(Application {
            name: name.to_owned(),
            exec,
            modified: now.to_owned(),
            count: 1,
        }),
    }
    let extra = bookmarks.len().saturating_sub(MAX_ITEMS);
    bookmarks.drain(..extra);
}

/// Takes `application` out of the folders, and forgets those no other app recorded.
pub fn forget_folders(bookmarks: &mut Vec<Bookmark>, application: &str) {
    bookmarks.retain_mut(|bookmark| {
        if bookmark.mime != FOLDER {
            return true;
        }
        bookmark.applications.retain(|app| app.name != application);
        !bookmark.applications.is_empty()
    });
}

/// What GTK lists for `application` at `now` (Unix seconds), last used first: items some app used, not older than
/// `MAX_AGE_DAYS` whole days, and private ones only when `application` registered them.
pub fn listed<'a>(bookmarks: &'a [Bookmark], now: i64, application: &str) -> Vec<&'a Bookmark> {
    let last_use = |bookmark: &Bookmark| {
        [&bookmark.modified, &bookmark.visited]
            .into_iter()
            .filter_map(|time| seconds(time))
            .max()
    };
    let mut listed: Vec<&Bookmark> = bookmarks
        .iter()
        .filter(|bookmark| bookmark.applications.iter().any(|known| known.count > 0))
        .filter(|bookmark| {
            !bookmark.private
                || bookmark
                    .applications
                    .iter()
                    .any(|known| known.name == application)
        })
        // GLib reads a missing date as the time it loads the file.
        .filter(|bookmark| {
            (now - seconds(&bookmark.modified).unwrap_or(now)).div_euclid(86_400) <= MAX_AGE_DAYS
        })
        .collect();
    listed.sort_by_key(|bookmark| std::cmp::Reverse(last_use(bookmark)));
    listed
}

/// Unix seconds as GLib's UTC ISO 8601 without fraction: `2026-11-27T10:00:00Z`.
pub fn iso8601(seconds: i64) -> String {
    let date = bk::date::CivilDate::new(1970, 1, 1).add_days(seconds.div_euclid(86_400));
    let time = seconds.rem_euclid(86_400);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        date.year,
        date.month,
        date.day,
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

/// The Unix seconds of an ISO 8601 time GLib writes or reads: a fraction is dropped, `Z` or `±HH:MM` honored.
pub fn seconds(time: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| time.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let clock = number(11..13)? * 3600 + number(14..16)? * 60 + number(17..19)?;
    let zone = time
        .get(19..)?
        .trim_start_matches(|char: char| char == '.' || char.is_ascii_digit());
    let offset = match zone.chars().next() {
        None | Some('Z') => 0,
        Some(sign @ ('+' | '-')) => {
            let minutes =
                zone.get(1..3)?.parse::<i64>().ok()? * 60 + zone.get(4..6)?.parse::<i64>().ok()?;
            if sign == '+' {
                minutes * 60
            } else {
                -minutes * 60
            }
        }
        Some(_) => return None,
    };
    // Howard Hinnant's days_from_civil: https://howardhinnant.github.io/date_algorithms.html
    let year = year - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    Some((era * 146_097 + day_of_era - 719_468) * 86_400 + clock - offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forgetting_folders_keeps_files_and_the_folders_other_apps_used() {
        let mut bookmarks = Vec::new();
        let fushi = ("Fushi", "fushi %u");
        for (href, mime, app) in [
            ("file:///a", FOLDER, fushi),
            ("file:///b", FOLDER, ("Code", "code %u")),
            ("file:///b", FOLDER, fushi),
            ("file:///c.txt", "text/plain", fushi),
        ] {
            add(&mut bookmarks, href, mime, app, "2026-12-23T00:00:00Z");
        }
        forget_folders(&mut bookmarks, "Fushi");
        let left: Vec<&str> = bookmarks.iter().map(|b| b.href.as_str()).collect();
        assert_eq!(left, ["file:///b", "file:///c.txt"]);
        let users: Vec<&str> = bookmarks[0].applications.iter().map(|a| &*a.name).collect();
        assert_eq!(users, ["Code"]);
    }

    const GTK_FILE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<xbel version="1.0" xmlns:bookmark="http://www.freedesktop.org/standards/desktop-bookmarks" xmlns:mime="http://www.freedesktop.org/standards/shared-mime-info">
  <bookmark href="file:///home/ana/a%20b.txt" added="2026-11-01T09:00:00.123456Z" modified="2026-11-20T09:00:00Z" visited="2026-11-01T09:00:00Z">
    <title>Notes &#233;t&#xE9;</title>
    <desc/>
    <info><metadata owner="http://freedesktop.org">
      <mime:mime-type type="text/plain"/>
      <bookmark:icon href="file:///i.png" type="image/png"/>
      <bookmark:groups><bookmark:group>Tom &amp; Jerry</bookmark:group></bookmark:groups>
      <bookmark:applications><bookmark:application name="Text Editor" exec="&apos;gnome-text-editor %u&apos;" modified="2026-11-20T09:00:00Z" count="2"/></bookmark:applications>
      <bookmark:private/>
    </metadata></info>
  </bookmark>
  <bookmark href="file:///old.png" timestamp="0" modified="1970-01-01T00:00:00Z">
    <info><metadata owner="http://freedesktop.org"><mime:mime-type type="image/png"/>
      <bookmark:applications><bookmark:application name="Viewer" exec="viewer %u" timestamp="0" count="1"/></bookmark:applications>
    </metadata></info>
  </bookmark>
  <bookmark href="file:///no-app" added="2026-11-25T00:00:00Z" modified="2026-11-25T00:00:00Z" visited="2026-11-25T00:00:00Z"/>
</xbel>"#;

    #[test]
    fn parse_reads_gtk_files_including_legacy_timestamps() {
        let bookmarks = parse(GTK_FILE).unwrap();
        assert_eq!(bookmarks.len(), 3);
        let first = &bookmarks[0];
        assert_eq!(first.href, "file:///home/ana/a%20b.txt");
        assert_eq!(
            (first.title.as_deref(), first.description.as_deref()),
            (Some("Notes été"), Some(""))
        );
        assert_eq!(first.mime, "text/plain");
        assert_eq!(
            first.icon,
            Some(("file:///i.png".to_owned(), "image/png".to_owned()))
        );
        assert_eq!(first.groups, ["Tom & Jerry"]);
        assert!(first.private);
        assert_eq!(
            (
                first.applications[0].exec.as_str(),
                first.applications[0].count
            ),
            ("'gnome-text-editor %u'", 2)
        );
        assert_eq!(
            (bookmarks[1].added.as_str(), bookmarks[1].visited.as_str()),
            ("", "")
        );
        assert_eq!(
            bookmarks[1].applications[0].modified,
            "1970-01-01T00:00:00Z"
        );
        assert_eq!(bookmarks[2].mime, "application/octet-stream");
        assert_eq!(parse("<xbel><bookmark href='a'></xbel>"), None);
    }

    #[test]
    fn write_then_parse_round_trips_skips_empty_dates_and_add_quotes_and_counts() {
        let mut bookmarks = parse(GTK_FILE).unwrap();
        assert!(!write(&bookmarks).contains("=\"\""));
        add(
            &mut bookmarks,
            "file:///home/ana/a%20b.txt",
            "text/plain",
            ("Fushi", "fushi %u"),
            "2026-11-27T10:00:00Z",
        );
        add(
            &mut bookmarks,
            "file:///new%20%26.md",
            "text/markdown",
            ("Fushi", "it's %u"),
            "2026-11-27T11:00:00Z",
        );
        add(
            &mut bookmarks,
            "file:///new%20%26.md",
            "text/markdown",
            ("Fushi", "it's %u"),
            "2026-11-27T12:00:00Z",
        );
        let again = parse(&write(&bookmarks)).unwrap();
        assert_eq!(again, bookmarks);
        assert!(!again[0].private);
        assert_eq!(again[0].applications[1].exec, "'fushi %u'");
        let new = &again[3];
        assert_eq!(
            (new.added.as_str(), new.applications[0].count),
            ("2026-11-27T11:00:00Z", 2)
        );
        assert_eq!(new.applications[0].exec, r"'it'\''s %u'");
    }

    #[test]
    fn listed_keeps_used_items_of_the_last_whole_30_days_newest_first_and_add_caps_the_list() {
        let mut bookmarks = parse(GTK_FILE).unwrap();
        let now = 1_795_780_800;
        assert_eq!(iso8601(now), "2026-11-27T12:00:00Z");
        assert_eq!(seconds("2026-11-27T14:00:00.5+02:00"), Some(now));
        assert_eq!(seconds("1969-12-31T23:59:59Z"), Some(-1));
        add(
            &mut bookmarks,
            "file:///b",
            "text/plain",
            ("Fushi", "fushi %u"),
            "2026-11-26T00:00:00.9Z",
        );
        add(
            &mut bookmarks,
            "file:///c",
            "text/plain",
            ("Fushi", "fushi %u"),
            "2026-10-28T00:00:00Z",
        );
        add(
            &mut bookmarks,
            "file:///d",
            "text/plain",
            ("Fushi", "fushi %u"),
            "2026-10-27T00:00:00Z",
        );
        let hrefs = |listed: Vec<&Bookmark>| {
            listed
                .iter()
                .map(|bookmark| bookmark.href.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            hrefs(listed(&bookmarks, now, "Fushi")),
            ["file:///b", "file:///c"]
        );
        assert_eq!(
            hrefs(listed(&bookmarks, now, "Text Editor")),
            ["file:///b", "file:///home/ana/a%20b.txt", "file:///c"]
        );
        for index in 0..MAX_ITEMS {
            add(
                &mut bookmarks,
                &format!("file:///{index}"),
                "text/plain",
                ("Fushi", "fushi %u"),
                "2026-11-27T00:00:00Z",
            );
        }
        assert_eq!(bookmarks.len(), MAX_ITEMS);
        assert_eq!(bookmarks[0].href, "file:///0");
    }
}
