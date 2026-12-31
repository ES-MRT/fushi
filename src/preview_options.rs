// Finder's Show Preview Options (docs/finder-behavior/preview-pane.md "Show Preview Options"): per kind of item,
// the Information rows the preview pane shows before Show More, its tag field and its Quick Actions.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::path::Path;

use bk::app::{Publisher, use_defaults, use_dismiss_window, use_menu_action, use_published};
use bk::main_menu::use_menu_enabled;
use bk::platform::WindowControls;
use bk::prelude::*;
use serde::Deserialize;
use torin::prelude::Gaps;

use crate::ID as APP;
use crate::folder::Item;
use crate::localize::tr;
use crate::menus::SHOW_PREVIEW_OPTIONS;
use crate::views::PICTURES;
use crate::{panels, platform, quick_look};

pub const ID: &str = "preview-options";
pub const TAGS: &str = "tags";
pub const CREATED: &str = "created";
pub const MODIFIED: &str = "modified";
pub const LAST_OPENED: &str = "last-opened";
pub const CONTENT_CREATED: &str = "kMDItemContentCreationDate";
pub const DIMENSIONS: &str = "dimensions";
pub const QUICK_ACTIONS: &str = "quick-actions";
// shortcut: Finder's own Resolution and Location, and the Exif numbers, show nothing until their formats are measured.
const UNREAD: [&str; 12] = [
    "resolution",
    "location",
    "kMDItemAperture",
    "kMDItemMaxAperture",
    "kMDItemExposureTimeSeconds",
    "kMDItemFocalLength",
    "kMDItemISOSpeed",
    "kMDItemFlashOnOff",
    "kMDItemFNumber",
    "kMDItemExposureProgram",
    "kMDItemMeteringMode",
    "kMDItemWhiteBalance",
];

/// The value of the panel's scene.
#[derive(Clone, PartialEq)]
pub struct PreviewOptions;

/// A row of Information: a Spotlight key (`kMDItem…`), or one Finder works out itself (the dates, Dimensions,
/// Resolution, Location).
pub struct Field {
    pub key: &'static str,
    pub title: fn() -> &'static str,
    on: bool,
}

/// A box of the panel: a row of its own, or a group's box with its rows indented under it.
enum Entry {
    Row(Field),
    Group(fn() -> &'static str, &'static [Field]),
}

pub struct Kind {
    id: &'static str,
    title: fn() -> &'static str,
    entries: &'static [Entry],
}

const fn off(key: &'static str, title: fn() -> &'static str) -> Field {
    Field {
        key,
        title,
        on: false,
    }
}

const fn on(key: &'static str, title: fn() -> &'static str) -> Field {
    Field {
        key,
        title,
        on: true,
    }
}

const TAGS_ROW: Entry = Entry::Row(on(TAGS, || tr!("tags")));
const DATES: Entry = Entry::Group(
    || tr!("preview-dates"),
    &[
        on(CREATED, || tr!("preview-created")),
        on(MODIFIED, || tr!("preview-modified")),
        on(LAST_OPENED, || tr!("preview-last-opened")),
    ],
);
const KEYWORDS: Field = off("kMDItemKeywords", || tr!("preview-keywords"));
const WHERE_FROM: Field = off("kMDItemWhereFroms", || tr!("preview-where-from"));
const TITLE: Field = off("kMDItemTitle", || tr!("preview-title"));
const AUTHORS: Field = off("kMDItemAuthors", || tr!("preview-authors"));
const CONTENT_CREATOR: Field = off("kMDItemCreator", || tr!("preview-content-creator"));

const IMAGE: usize = 0;
const PDF: usize = 1;
const TEXT: usize = 2;
const FOLDER: usize = 3;
const DOCUMENT: usize = 4;

// Finder's boxes for each kind, measured for an image, a PDF, a text file and a folder; its defaults: every
// Information row off but the dates and an image's Dimensions and Resolution.
// shortcut: other documents take the folder's boxes under the title «Documento»; measure them when one matters.
pub const KINDS: [Kind; 5] = [
    Kind {
        id: "image",
        title: || tr!("preview-kind-image"),
        entries: &[
            TAGS_ROW,
            DATES,
            Entry::Group(
                || tr!("preview-image-detail"),
                &[
                    off(CONTENT_CREATED, || tr!("preview-content-created")),
                    on(DIMENSIONS, || tr!("preview-dimensions")),
                    on("resolution", || tr!("preview-resolution")),
                    off("kMDItemColorSpace", || tr!("preview-color-space")),
                    off("kMDItemProfileName", || tr!("preview-color-profile")),
                ],
            ),
            Entry::Group(
                || tr!("preview-exif"),
                &[
                    off("kMDItemAcquisitionMake", || tr!("preview-device-make")),
                    off("kMDItemAcquisitionModel", || tr!("preview-device-model")),
                    off("kMDItemLensModel", || tr!("preview-lens-model")),
                    off("kMDItemAperture", || tr!("preview-aperture")),
                    off("kMDItemMaxAperture", || tr!("preview-max-aperture")),
                    off("kMDItemExposureTimeSeconds", || {
                        tr!("preview-exposure-time")
                    }),
                    off("kMDItemFocalLength", || tr!("preview-focal-length")),
                    off("kMDItemISOSpeed", || tr!("preview-iso-speed")),
                    off("kMDItemFlashOnOff", || tr!("preview-flash")),
                    off("kMDItemFNumber", || tr!("preview-f-number")),
                    off("kMDItemExposureProgram", || tr!("preview-exposure-program")),
                    off("kMDItemMeteringMode", || tr!("preview-metering-mode")),
                    off("kMDItemWhiteBalance", || tr!("preview-white-balance")),
                    CONTENT_CREATOR,
                    off("kMDItemXMPCredit", || tr!("preview-credit")),
                    off("kMDItemXMPDigitalSourceType", || {
                        tr!("preview-content-creator")
                    }),
                ],
            ),
            Entry::Row(off("location", || tr!("preview-location"))),
        ],
    },
    Kind {
        id: "pdf",
        title: || tr!("preview-kind-pdf"),
        entries: &[
            TAGS_ROW,
            DATES,
            Entry::Group(
                || tr!("preview-general"),
                &[
                    KEYWORDS,
                    WHERE_FROM,
                    TITLE,
                    AUTHORS,
                    off("kMDItemDescription", || tr!("preview-description")),
                    off("kMDItemVersion", || tr!("preview-version")),
                    off("kMDItemNumberOfPages", || tr!("preview-pages")),
                    off("resolution", || tr!("preview-resolution")),
                    off("kMDItemSecurityMethod", || tr!("preview-security")),
                    CONTENT_CREATOR,
                    off("kMDItemEncodingApplications", || {
                        tr!("preview-encoding-software")
                    }),
                ],
            ),
        ],
    },
    Kind {
        id: "text",
        title: || tr!("preview-kind-text"),
        entries: &[
            TAGS_ROW,
            DATES,
            Entry::Group(|| tr!("preview-general"), &[KEYWORDS, WHERE_FROM]),
            Entry::Group(
                || tr!("preview-more-fields"),
                &[
                    TITLE,
                    off("kMDItemSubject", || tr!("preview-subject")),
                    off("kMDItemOrganizations", || tr!("preview-organizations")),
                    AUTHORS,
                    off("kMDItemComment", || tr!("preview-comment")),
                    off("kMDItemEditors", || tr!("preview-editors")),
                ],
            ),
        ],
    },
    Kind {
        id: "folder",
        title: || tr!("preview-kind-folder"),
        entries: &[
            TAGS_ROW,
            DATES,
            Entry::Group(|| tr!("preview-general"), &[KEYWORDS, WHERE_FROM]),
        ],
    },
    Kind {
        id: "document",
        title: || tr!("preview-kind-document"),
        entries: &[
            TAGS_ROW,
            DATES,
            Entry::Group(|| tr!("preview-general"), &[KEYWORDS, WHERE_FROM]),
        ],
    },
];

/// The index in `KINDS` of the panel Finder shows for `items`, by the first.
pub fn kind_of(items: &[Item]) -> usize {
    let Some(item) = items.first() else {
        return DOCUMENT;
    };
    let extension = (item.path.extension())
        .map(|extension| extension.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match () {
        _ if item.is_dir => FOLDER,
        _ if PICTURES.contains(&extension.as_str()) => IMAGE,
        _ if extension == "pdf" => PDF,
        _ if quick_look::is_text(&item.path) => TEXT,
        _ => DOCUMENT,
    }
}

/// The rows of `kind` in the panel's order, the tag field's first.
pub fn fields(kind: usize) -> impl Iterator<Item = &'static Field> {
    KINDS[kind].entries.iter().flat_map(|entry| match entry {
        Entry::Row(field) => std::slice::from_ref(field),
        Entry::Group(_, fields) => fields,
    })
}

/// The Spotlight text of each of `kind`'s rows that `path` has a value for.
pub fn texts(path: &Path, kind: usize) -> BTreeMap<&'static str, String> {
    fields(kind)
        .map(|field| field.key)
        .filter(|key| {
            key.starts_with("kMDItem") && *key != CONTENT_CREATED && !UNREAD.contains(key)
        })
        .filter_map(|key| platform::metadata_text(path, key).map(|text| (key, text)))
        .collect()
}

/// The choices the panel saved, read again whenever they change.
#[derive(Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Choices {
    preview_fields: BTreeMap<String, bool>,
}

impl Choices {
    pub fn shows(&self, kind: usize, key: &str) -> bool {
        chosen(&self.preview_fields, &name(kind, key))
    }
}

pub fn use_choices() -> Memo<Choices> {
    use_defaults::<Choices>(APP)
}

fn name(kind: usize, key: &str) -> String {
    format!("{}.{key}", KINDS[kind].id)
}

fn chosen(choices: &BTreeMap<String, bool>, name: &str) -> bool {
    choices.get(name).copied().unwrap_or_else(|| {
        let (kind, key) = name.split_once('.').unwrap_or_default();
        let kind = KINDS
            .iter()
            .position(|each| each.id == kind)
            .unwrap_or(DOCUMENT);
        key == QUICK_ACTIONS || fields(kind).any(|field| field.key == key && field.on)
    })
}

// The kind the last preview showed; an open panel follows it.
thread_local! {
    static SHOWN: Cell<usize> = const { Cell::new(DOCUMENT) };
    static PANEL: RefCell<Option<Publisher<usize>>> = const { RefCell::new(None) };
}

pub fn show(kind: usize) {
    SHOWN.set(kind);
    PANEL.with(|panel| {
        if let Some(publisher) = &*panel.borrow() {
            publisher.send(kind);
        }
    });
}

// Finder's panel: 19 pt in, «Mostrar datos:» 33 pt under the window's top (BK's title bar is 4 pt shorter), a
// box every 24 pt (BK's are 16 pt tall), a group's rows 20 pt in, and Show Quick Actions 49 pt under the last
// row with a separator halfway.
const PANEL_WIDTH: f32 = 240.0;
const MARGIN: f32 = 19.0;
const TOP: f32 = 9.0;
const BOX_SPACING: f32 = 8.0;
const INDENT: f32 = 20.0;
const QUICK_ACTIONS_GAP: f32 = 16.0;

#[derive(PartialEq)]
pub struct PreviewOptionsPanel;

impl Component for PreviewOptionsPanel {
    fn render(&self) -> impl IntoElement {
        panels::use_panel(ID);
        let kind = use_published(SHOWN.get(), |publisher| {
            PANEL.with(|panel| *panel.borrow_mut() = Some(publisher));
        });
        use_drop(|| PANEL.with(|panel| *panel.borrow_mut() = None));
        let dismiss = use_dismiss_window();
        use_menu_enabled(SHOW_PREVIEW_OPTIONS.id, true);
        use_menu_action(move |id| {
            if id == SHOW_PREVIEW_OPTIONS.id {
                dismiss.dismiss();
            }
        });
        let controls = WindowControls::get();
        use_side_effect(move || {
            let title = (KINDS[*kind.read()].title)();
            controls.set_title(tr!("preview-options-title", kind = title).to_string());
        });
        let choices = use_app_storage("preview_fields", BTreeMap::<String, bool>::new());
        let kind = *kind.read();
        let choice = |names: Vec<String>, title: &'static str, indented: bool| {
            choice_box(choices, names, title, indented)
        };
        let boxes = KINDS[kind].entries.iter().flat_map(|entry| match entry {
            Entry::Row(field) => vec![choice(vec![name(kind, field.key)], (field.title)(), false)],
            Entry::Group(title, fields) => {
                let names = fields.iter().map(|field| name(kind, field.key)).collect();
                std::iter::once(choice(names, title(), false))
                    .chain(
                        fields.iter().map(|field| {
                            choice(vec![name(kind, field.key)], (field.title)(), true)
                        }),
                    )
                    .collect()
            }
        });
        VStack::new()
            .width(Size::px(PANEL_WIDTH))
            .padding(Gaps::new(TOP, MARGIN, MARGIN, MARGIN))
            .spacing(BOX_SPACING)
            .cross_align(Alignment::Start)
            .child(Text::new(tr!("preview-show-info")))
            .children(boxes)
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(
                        QUICK_ACTIONS_GAP - BOX_SPACING,
                        0.0,
                        QUICK_ACTIONS_GAP - BOX_SPACING,
                        0.0,
                    ))
                    .child(Divider::new()),
            )
            .child(choice(
                vec![name(kind, QUICK_ACTIONS)],
                tr!("preview-show-quick-actions"),
                false,
            ))
    }
}

/// A checkbox over the stored choices `names`: one row's, or a group's, mixed while only some of them are on.
fn choice_box(
    choices: State<BTreeMap<String, bool>>,
    names: Vec<String>,
    title: &'static str,
    indented: bool,
) -> Element {
    rect()
        .key(names.join(","))
        .padding(Gaps::new(
            0.0,
            0.0,
            0.0,
            if indented { INDENT } else { 0.0 },
        ))
        .child(ChoiceBox {
            choices,
            names,
            title,
        })
        .into_element()
}

#[derive(PartialEq)]
struct ChoiceBox {
    choices: State<BTreeMap<String, bool>>,
    names: Vec<String>,
    title: &'static str,
}

impl Component for ChoiceBox {
    fn render(&self) -> impl IntoElement {
        let (choices, names) = (self.choices, self.names.clone());
        let all = names.len();
        let checked = use_state({
            let names = names.clone();
            move || on_count(&names, &choices.peek()) == all
        });
        use_side_effect({
            let names = names.clone();
            move || {
                let mut checked = checked;
                checked.set_if_modified(on_count(&names, &choices.read()) == all);
            }
        });
        use_side_effect(move || {
            let wanted = *checked.read();
            if (on_count(&names, &choices.peek()) == all) != wanted {
                let mut choices = choices;
                choices
                    .write()
                    .extend(names.iter().map(|name| (name.clone(), wanted)));
            }
        });
        let some = (1..all).contains(&on_count(&self.names, &choices.read()));
        Checkbox::new(self.title, checked).mixed(some)
    }
}

fn on_count(names: &[String], stored: &BTreeMap<String, bool>) -> usize {
    names.iter().filter(|name| chosen(stored, name)).count()
}
