use std::collections::HashSet;
use std::path::PathBuf;
use std::time::SystemTime;

use bk::app::Shortcut;
use bk::prelude::*;
use torin::prelude::Gaps;

use crate::localize::tr;
use crate::ops::split_extension;

const LABEL_WIDTH: f32 = 170.0;
const FIELD_WIDTH: f32 = 330.0;

/// One of the three ways Finder's Rename window names several items (BulkRenameWindow.nib).
#[derive(Clone, Debug, PartialEq)]
pub enum Rule {
    /// Every occurrence of `find` in the whole name, extension included, becomes `with`.
    Replace { find: String, with: String },
    /// `text` goes before the name or after it, ahead of the extension.
    Add { text: String, before: bool },
    /// The name becomes `custom` with a number or a date before or after it, keeping the extension.
    Format {
        numbering: Numbering,
        custom: String,
        before: bool,
        start: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Numbering {
    Index,
    Counter,
    Date,
}

/// The new name of the item at `position` (from 0) named `name`; `date` is its date for Name and Date.
pub fn renamed(rule: &Rule, name: &str, is_dir: bool, position: u64, date: &str) -> String {
    match rule {
        Rule::Replace { find, with } if !find.is_empty() => name.replace(find.as_str(), with),
        Rule::Replace { .. } => name.to_owned(),
        Rule::Add { text, before } => {
            let (stem, extension) = split_extension(name, is_dir);
            match before {
                true => format!("{text}{stem}{extension}"),
                false => format!("{stem}{text}{extension}"),
            }
        }
        Rule::Format {
            numbering,
            custom,
            before,
            start,
        } => {
            let (_, extension) = split_extension(name, is_dir);
            let number = start.saturating_add(position);
            let mark = match numbering {
                Numbering::Index => number.to_string(),
                Numbering::Counter => format!("{number:05}"),
                Numbering::Date => date.to_owned(),
            };
            match before {
                true => format!("{mark}{custom}{extension}"),
                false => format!("{custom}{mark}{extension}"),
            }
        }
    }
}

/// The item's date as Name and Date writes it.
// shortcut: Finder's Name and Date format and which date it takes are not measured; this uses the modification date
// as "2026-11-27 at 17.10.13". Measure it on Finder and match.
pub fn date_mark(modified: Option<SystemTime>) -> String {
    modified
        .and_then(ctappearance::local_time)
        .map(|tm| {
            tr!(
                "batch-date",
                date = format!(
                    "{}-{:02}-{:02}",
                    tm.tm_year + 1900,
                    tm.tm_mon + 1,
                    tm.tm_mday
                ),
                time = format!("{:02}.{:02}.{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
            )
        })
        .unwrap_or_default()
}

/// The items and the names `rule` gives them, in the order the window shows them.
pub fn plan(rule: &Rule, items: &[PathBuf]) -> Vec<(PathBuf, String)> {
    items
        .iter()
        .zip(0..)
        .filter_map(|(path, position)| {
            let name = path.file_name()?.to_string_lossy().into_owned();
            let metadata = path.symlink_metadata().ok();
            let is_dir = metadata.as_ref().is_some_and(|metadata| metadata.is_dir());
            let date = date_mark(metadata.and_then(|metadata| metadata.modified().ok()));
            Some((path.clone(), renamed(rule, &name, is_dir, position, &date)))
        })
        .collect()
}

/// Whether `planned` gives two items the same path: the second rename would fail after the first had run.
pub fn clashes(planned: &[(PathBuf, String)]) -> bool {
    let mut seen = HashSet::new();
    !planned
        .iter()
        .all(|(from, name)| seen.insert(from.with_file_name(name)))
}

/// The renames `planned` asks for, ordered so that none meets a name another planned item still holds: that item goes
/// first; items that trade names in a ring start with one parked under a hidden temporary name.
pub fn steps(planned: &[(PathBuf, String)]) -> Vec<(PathBuf, PathBuf)> {
    let mut left: Vec<(PathBuf, PathBuf)> = planned
        .iter()
        .map(|(from, name)| (from.clone(), from.with_file_name(name)))
        .filter(|(from, to)| from != to)
        .collect();
    let mut steps = Vec::new();
    while let Some((first, _)) = left.first() {
        let held: HashSet<&PathBuf> = left.iter().map(|(from, _)| from).collect();
        match left.iter().position(|(_, to)| !held.contains(to)) {
            Some(free) => steps.push(left.remove(free)),
            None => {
                let name = first.file_name().unwrap_or_default().to_string_lossy();
                let parked = first.with_file_name(format!(".{name}.renaming"));
                steps.push((first.clone(), parked.clone()));
                left[0].0 = parked;
            }
        }
    }
    steps
}

/// Finder's Rename window for several items: Replace Text, Add Text or Format, a live example, Cancel and Rename.
#[derive(PartialEq)]
pub struct RenamePanel {
    pub items: Vec<PathBuf>,
    pub rename: Callback<Vec<(PathBuf, String)>, ()>,
    pub close: Callback<(), ()>,
}

impl Component for RenamePanel {
    fn render(&self) -> impl IntoElement {
        let mode = use_state(|| 0usize);
        let find = use_state(String::new);
        let with = use_state(String::new);
        let text = use_state(String::new);
        let text_place = use_state(|| 0usize);
        let numbering = use_state(|| 0usize);
        let number_place = use_state(|| 0usize);
        let custom = use_state(|| tr!("batch-custom-default").to_owned());
        let start = use_state(|| "1".to_owned());
        let rule = match *mode.read() {
            0 => Rule::Replace {
                find: find.read().clone(),
                with: with.read().clone(),
            },
            1 => Rule::Add {
                text: text.read().clone(),
                before: *text_place.read() == 1,
            },
            _ => Rule::Format {
                numbering: match *numbering.read() {
                    0 => Numbering::Index,
                    1 => Numbering::Counter,
                    _ => Numbering::Date,
                },
                custom: custom.read().clone(),
                before: *number_place.read() == 1,
                start: start.read().trim().parse().unwrap_or(1),
            },
        };
        let planned = plan(&rule, &self.items);
        let example = planned
            .first()
            .map(|(_, name)| name.clone())
            .unwrap_or_default();
        let place_popup = |state| {
            PopUpButton::new(tr!("batch-where"), state)
                .item(tr!("batch-after-name"))
                .item(tr!("batch-before-name"))
        };
        let labeled = |label: String, field: TextField| {
            HStack::new()
                .spacing(8.0)
                .cross_align(Alignment::Center)
                .child(
                    rect()
                        .width(Size::px(LABEL_WIDTH))
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::End)
                        .child(Text::new(label)),
                )
                .child(field.width(Size::px(FIELD_WIDTH)))
        };
        let fields = match *mode.read() {
            0 => VStack::new()
                .width(Size::fill())
                .spacing(8.0)
                .child(labeled(
                    tr!("batch-find").to_owned(),
                    TextField::new(find, ""),
                ))
                .child(labeled(
                    tr!("batch-replace-with").to_owned(),
                    TextField::new(with, ""),
                )),
            1 => VStack::new().width(Size::fill()).child(
                HStack::new()
                    .width(Size::fill())
                    .spacing(8.0)
                    .cross_align(Alignment::Center)
                    .child(TextField::new(text, "").width(Size::px(FIELD_WIDTH)))
                    .child(place_popup(text_place)),
            ),
            _ => VStack::new()
                .width(Size::fill())
                .spacing(8.0)
                .child(
                    HStack::new()
                        .spacing(8.0)
                        .cross_align(Alignment::Center)
                        .child(Text::new(tr!("batch-name-format")))
                        .child(
                            PopUpButton::new(tr!("batch-name-format"), numbering)
                                .item(tr!("batch-name-and-index"))
                                .item(tr!("batch-name-and-counter"))
                                .item(tr!("batch-name-and-date")),
                        )
                        .child(Text::new(tr!("batch-where")))
                        .child(place_popup(number_place)),
                )
                .child(
                    HStack::new()
                        .width(Size::fill())
                        .spacing(8.0)
                        .cross_align(Alignment::Center)
                        .child(Text::new(tr!("batch-custom-format")))
                        .child(TextField::new(custom, "").width(Size::px(LABEL_WIDTH)))
                        .child(Text::new(tr!("batch-start-at")))
                        .child(TextField::new(start, "1").width(Size::px(56.0))),
                ),
        };
        let (rename, close) = (self.rename.clone(), self.close.clone());
        VStack::new()
            .width(Size::px(560.0))
            .spacing(12.0)
            .padding(Gaps::new_all(4.0))
            .child(
                HStack::new()
                    .spacing(8.0)
                    .cross_align(Alignment::Center)
                    .child(Text::new(tr!("batch-title")))
                    .child(
                        PopUpButton::new(tr!("batch-title"), mode)
                            .item(tr!("batch-replace-text"))
                            .item(tr!("batch-add-text"))
                            .item(tr!("batch-format")),
                    ),
            )
            .child(fields)
            .child(
                HStack::new()
                    .width(Size::fill())
                    .spacing(8.0)
                    .cross_align(Alignment::Center)
                    .child(
                        rect().width(Size::flex(1.0)).child(
                            Text::new(tr!("batch-example", name = example))
                                .font(SUBHEADLINE)
                                .line_limit(1),
                        ),
                    )
                    .child(
                        Button::new(tr!("cancel-button"))
                            .keyboard_shortcut(Shortcut::CANCEL_ACTION)
                            .on_press(move |_| close.call(())),
                    )
                    .child(
                        Button::new(tr!("batch-rename"))
                            .style(|button| button.bordered_prominent())
                            .keyboard_shortcut(Shortcut::DEFAULT_ACTION)
                            .on_press(move |_| rename.call(planned.clone())),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_items_given_one_name_clash() {
        let plan = |names: [&str; 2]| {
            [
                (PathBuf::from("/f/IMG_1.JPG"), names[0].to_owned()),
                (PathBuf::from("/f/IMG_2.JPG"), names[1].to_owned()),
            ]
        };
        assert!(clashes(&plan(["2026-12-15.JPG", "2026-12-15.JPG"])));
        assert!(!clashes(&plan(["IMG_2.JPG", "IMG_1.JPG"])));
    }

    #[test]
    fn steps_free_each_name_before_it_is_taken_and_park_one_item_of_a_ring() {
        let planned = |pairs: &[(&str, &str)]| -> Vec<(PathBuf, String)> {
            pairs
                .iter()
                .map(|(from, to)| (PathBuf::from(format!("/d/{from}")), (*to).to_owned()))
                .collect()
        };
        let step = |from: &str, to: &str| {
            (
                PathBuf::from(format!("/d/{from}")),
                PathBuf::from(format!("/d/{to}")),
            )
        };
        assert_eq!(
            steps(&planned(&[
                ("x 1", "x 2"),
                ("x 2", "x 3"),
                ("x 3", "x 4"),
                ("same", "same")
            ])),
            [step("x 3", "x 4"), step("x 2", "x 3"), step("x 1", "x 2")]
        );
        assert_eq!(
            steps(&planned(&[("a", "b"), ("b", "a")])),
            [
                step("a", ".a.renaming"),
                step("b", "a"),
                step(".a.renaming", "b")
            ]
        );
    }

    #[test]
    fn each_rule_names_items_as_finder() {
        let replace = Rule::Replace {
            find: "jpeg".into(),
            with: "jpg".into(),
        };
        assert_eq!(renamed(&replace, "foto.jpeg", false, 0, ""), "foto.jpg");
        let add = |before| Rule::Add {
            text: "-v2".into(),
            before,
        };
        assert_eq!(
            renamed(&add(false), "nota.txt", false, 0, ""),
            "nota-v2.txt"
        );
        assert_eq!(renamed(&add(true), "nota.txt", false, 0, ""), "-v2nota.txt");
        assert_eq!(
            renamed(&add(false), "carpeta.d", true, 0, ""),
            "carpeta.d-v2"
        );
        let format = |numbering, before| Rule::Format {
            numbering,
            custom: "Archivo ".into(),
            before,
            start: 1,
        };
        assert_eq!(
            renamed(&format(Numbering::Index, false), "a.png", false, 2, ""),
            "Archivo 3.png"
        );
        assert_eq!(
            renamed(&format(Numbering::Counter, false), "a.png", false, 0, ""),
            "Archivo 00001.png"
        );
        assert_eq!(
            renamed(&format(Numbering::Index, true), "a.png", false, 0, ""),
            "1Archivo .png"
        );
        assert_eq!(
            renamed(&format(Numbering::Date, false), "a.png", false, 0, "hoy"),
            "Archivo hoy.png"
        );
    }
}
