use std::time::SystemTime;

use bk::date::{CivilDate, CivilDateTime};
use ctappearance::local_time;

use crate::localize::tr;

fn local(when: SystemTime) -> Option<CivilDateTime> {
    let fields = local_time(when)?;
    Some(CivilDateTime::new(
        CivilDate::new(
            fields.tm_year + 1900,
            (fields.tm_mon + 1) as u32,
            fields.tm_mday as u32,
        ),
        fields.tm_hour as u32,
        fields.tm_min as u32,
    ))
}

/// Finder's Date Modified at its default column width: "Today at 9:30 AM", "Yesterday at …",
/// else "Mar 1, 2025 at 12:00 PM" (NSDateFormatter, medium date, short time, relative).
pub fn date_modified(when: SystemTime) -> String {
    date_text(when, true, false, false)
}

/// The same formatter's short level, «27/11/26, 10:55 am», which Finder writes where the medium one
/// does not fit (docs/finder-behavior/preview-pane.md; list-view.md "Width-adaptive format").
pub fn date_short(when: SystemTime) -> String {
    date_text(when, true, true, false)
}

/// The same date always written out, as Get Info's General rows (docs/finder-behavior/get-info.md).
pub fn date_absolute(when: SystemTime) -> String {
    date_text(when, false, false, false)
}

/// The same with seconds, «11 dic 2026, 7:42:03 am», as Quick Look's generic layout (docs/finder-behavior/quick-look.md).
pub fn date_absolute_seconds(when: SystemTime) -> String {
    date_text(when, false, false, true)
}

fn date_text(when: SystemTime, relative: bool, short: bool, seconds: bool) -> String {
    let (Some(at), Some(now), Some(fields)) =
        (local(when), local(SystemTime::now()), local_time(when))
    else {
        return String::new();
    };
    let minute = match seconds {
        true => format!("{:02}:{:02}", at.minute, fields.tm_sec),
        false => format!("{:02}", at.minute),
    };
    let (hour, afternoon) = twelve_hour(at.hour);
    let time = if afternoon {
        tr!("time-pm", hour = hour.to_string(), minute = minute.clone())
    } else {
        tr!("time-am", hour = hour.to_string(), minute = minute.clone())
    };
    if relative && at.date == now.date {
        tr!("today-at", time = time)
    } else if relative && at.date == now.date.add_days(-1) {
        tr!("yesterday-at", time = time)
    } else {
        let absolute = match short {
            true => tr!(
                "date-short",
                month = at.date.month,
                day = at.date.day,
                padded_month = format!("{:02}", at.date.month),
                padded_day = format!("{:02}", at.date.day),
                year = format!("{:02}", at.date.year % 100),
                time = time.clone()
            ),
            false => tr!(
                "date-at",
                month = at.date.month,
                day = at.date.day.to_string(),
                year = at.date.year.to_string(),
                time = time.clone()
            ),
        };
        // es_MX's relative dates also name the day before yesterday ("antier"); en_US's do not.
        if relative && at.date == now.date.add_days(-2) {
            tr!("day-before-yesterday-at", time = time, date = absolute)
        } else {
            absolute
        }
    }
}

/// The span of several items' dates as Finder's preview writes it (preview-pane.md): «30 nov 2026» for
/// one day, «29 – 30 de nov de 2026», «28 de oct – 30 de nov 2026», «15 de ene de 2025 – 30 de nov de 2026».
pub fn date_range(first: SystemTime, last: SystemTime) -> String {
    let (Some(first), Some(last)) = (local(first), local(last)) else {
        return String::new();
    };
    let (a, b) = (first.date, last.date);
    let month = |month: u32| tr!("month-short", month = month).to_string();
    if a == b {
        tr!(
            "date-day",
            day = a.day,
            month = month(a.month),
            year = a.year.to_string()
        )
    } else if (a.year, a.month) == (b.year, b.month) {
        tr!(
            "date-range-days",
            first_day = a.day,
            last_day = b.day,
            month = month(a.month),
            year = a.year.to_string()
        )
    } else if a.year == b.year {
        tr!(
            "date-range-months",
            first_day = a.day,
            first_month = month(a.month),
            last_day = b.day,
            last_month = month(b.month),
            year = a.year.to_string()
        )
    } else {
        tr!(
            "date-range-years",
            first_day = a.day,
            first_month = month(a.month),
            first_year = a.year.to_string(),
            last_day = b.day,
            last_month = month(b.month),
            last_year = b.year.to_string()
        )
    }
}

/// The 12-hour clock: the hour from 1 to 12, and whether it is after noon.
fn twelve_hour(hour: u32) -> (u32, bool) {
    ((hour + 11) % 12 + 1, hour >= 12)
}

/// A byte count as Finder writes it: decimal units, KB whole, MB with one decimal, GB and up with two.
pub fn byte_count(bytes: u64) -> String {
    const UNITS: [(&str, u64, usize); 4] = [
        ("TB", 1_000_000_000_000, 2),
        ("GB", 1_000_000_000, 2),
        ("MB", 1_000_000, 1),
        ("KB", 1_000, 0),
    ];
    match UNITS.iter().find(|(_, size, _)| bytes >= *size) {
        Some((unit, size, decimals)) => {
            format!("{:.*} {unit}", *decimals, bytes as f64 / *size as f64)
        }
        None => format!("{bytes} bytes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    #[test]
    fn twelve_hour_turns_midnight_and_noon_into_twelve() {
        assert_eq!(twelve_hour(0), (12, false));
        assert_eq!(twelve_hour(9), (9, false));
        assert_eq!(twelve_hour(12), (12, true));
        assert_eq!(twelve_hour(23), (11, true));
    }

    #[test]
    fn local_reads_the_calendar_fields_of_a_time() {
        let at = local(UNIX_EPOCH + std::time::Duration::from_secs(86_400 * 400)).unwrap();
        assert_eq!((at.date.year, at.date.month), (1971, 2));
    }

    #[test]
    fn the_short_level_writes_an_old_date_in_figures() {
        let old = UNIX_EPOCH + std::time::Duration::from_secs(86_400 * 400);
        assert!(date_short(old).contains('/'));
        assert!(!date_modified(old).contains('/'));
    }

    #[test]
    fn a_span_of_dates_names_each_part_once() {
        let day = |days: u64| UNIX_EPOCH + std::time::Duration::from_secs(86_400 * days + 43_200);
        assert!(!date_range(day(400), day(400)).contains('\u{2013}'));
        assert!(date_range(day(400), day(401)).contains('\u{2013}'));
        assert!(date_range(day(400), day(800)).matches("197").count() == 2);
    }

    #[test]
    fn byte_count_uses_decimal_units_and_finder_precision() {
        assert_eq!(byte_count(512), "512 bytes");
        assert_eq!(byte_count(12_400), "12 KB");
        assert_eq!(byte_count(1_540_000), "1.5 MB");
        assert_eq!(byte_count(60_440_000_000), "60.44 GB");
    }
}
