use std::path::PathBuf;

use bk::popover::Popover;
use bk::prelude::*;
use bk::token_field::TokenField;
use torin::prelude::{Area, Gaps};

use crate::localize::tr;
use crate::settings::tag_dot;
use crate::tags::{self, TagColor};
use crate::{icons, platform};

// Finder's card on macOS 27 (fushi-lab scratch/malaysia/pairs/NOTES.md, the popover pair): 226 × 225; the field 218 × 27,
// 4 in and 24 down; 19-point rows whose 10-point dot is 21 under the field and 19 in; 11 under the last row.
const SIZE: (f32, f32) = (226.0, 225.0);
const FIELD_WIDTH: f32 = 218.0;
const LIST_TOP: f32 = 16.0;
const ROW_HEIGHT: f32 = 19.0;
const ROW_INSET: f32 = 16.0;
const ICON_BOX: f32 = 18.0;
const DOT: f32 = 10.0;
const SHOW_ALL_ICON: f32 = 13.0;

/// Edit Tags for `paths` at `anchor`: the list starts with `favorites`, and Show All lists `all`.
#[derive(Clone, PartialEq)]
pub struct Request {
    pub paths: Vec<PathBuf>,
    pub favorites: Vec<(String, Option<TagColor>)>,
    pub all: Vec<(String, Option<TagColor>)>,
    pub anchor: Area,
}

/// A request the window opens from its own render, as `customize::use_customize_folder` does.
pub fn use_edit_tags() -> State<Option<Request>> {
    let mut request = use_state(|| None::<Request>);
    use_side_effect(move || {
        let Some(Request {
            paths,
            favorites,
            all,
            anchor,
        }) = request.read().clone()
        else {
            return;
        };
        request.set(None);
        Popover::new(SIZE, move || {
            EditTags {
                paths: paths.clone(),
                favorites: favorites.clone(),
                all: all.clone(),
            }
            .into_element()
        })
        .show(anchor);
    });
    request
}

#[derive(PartialEq)]
struct EditTags {
    paths: Vec<PathBuf>,
    favorites: Vec<(String, Option<TagColor>)>,
    all: Vec<(String, Option<TagColor>)>,
}

impl Component for EditTags {
    fn render(&self) -> impl IntoElement {
        let paths = self.paths.clone();
        let mut tokens = use_state({
            let paths = paths.clone();
            move || tags::common(&paths)
        });
        let mut written = use_state(|| tokens.peek().clone());
        let mut showing_all = use_state(|| false);
        use_side_effect({
            let paths = paths.clone();
            move || {
                let typed = tokens.read().clone();
                // A comma would split the name in two where tags are kept comma-separated (`user.xdg.tags`), so
                // the field refuses it, as Settings ▸ Tags does.
                let chosen: Vec<String> = typed
                    .iter()
                    .filter(|tag| !tag.contains(','))
                    .cloned()
                    .collect();
                if chosen != typed {
                    return tokens.set(chosen);
                }
                let before = written.peek().clone();
                if chosen == before {
                    return;
                }
                // One undo step per edit on the app's stack, «Deshacer edición de etiquetas» (N75).
                let mut changes = Vec::new();
                for path in &paths {
                    let own = tags::tags(path);
                    let after = tags::merged(&own, &before, &chosen);
                    // shortcut: an item that cannot hold tags keeps its own; the field then shows what stuck.
                    if tags::set_tags(path, &after).is_ok() && after != own {
                        changes.push(crate::ops::Change::Tagged {
                            path: path.clone(),
                            before: own,
                            after,
                        });
                    }
                }
                crate::window::record(crate::ops::Step {
                    action: "tags-edit",
                    name: paths
                        .first()
                        .map(|path| platform::display_name(path))
                        .unwrap_or_default(),
                    count: changes.len(),
                    changes,
                });
                icons::restyle(&paths);
                let stuck = tags::common(&paths);
                written.set(stuck.clone());
                tokens.set_if_modified(stuck);
            }
        });
        let title = match &paths[..] {
            [one] => tr!("assign-tags-to", name = platform::display_name(one)),
            several => tr!("assign-tags-to-items", count = several.len()),
        };
        let shown = match *showing_all.read() {
            true => &self.all,
            false => &self.favorites,
        };
        let row = |dot: Element, name: String| {
            rect()
                .width(Size::fill())
                .height(Size::px(ROW_HEIGHT))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::Center)
                .padding(Gaps::new(0.0, 0.0, 0.0, ROW_INSET))
                .child(rect().width(Size::px(ICON_BOX)).center().child(dot))
                .child(Text::new(name).line_limit(1))
        };
        let rows = shown.iter().map(|(name, color)| {
            let tag = name.clone();
            // The dot fills its 16-unit drawing, so the drawn size is the dot's.
            row(tag_dot(*color, 16.0).size(DOT).into_element(), name.clone())
                .on_press(move |_| {
                    if !tokens.peek().contains(&tag) {
                        tokens.write().push(tag.clone());
                    }
                })
                .into_element()
        });
        let show_all = (!*showing_all.read()).then(|| {
            row(
                Image::system(Symbol::CircleBadge2)
                    .size(SHOW_ALL_ICON)
                    .into_element(),
                tr!("show-all-tags").to_string(),
            )
            .on_press(move |_| showing_all.set(true))
        });

        rect()
            .expanded()
            .padding(Gaps::new(5.0, 0.0, 0.0, 0.0))
            .direction(Direction::Vertical)
            .cross_align(Alignment::Center)
            .child(Text::new(title).line_limit(1))
            .child(
                rect()
                    .margin(Gaps::new(4.0, 0.0, 0.0, 0.0))
                    .child(TokenField::new(tokens, "").width(Size::px(FIELD_WIDTH))),
            )
            .child(
                rect()
                    .margin(Gaps::new(LIST_TOP, 0.0, 0.0, 0.0))
                    .width(Size::fill())
                    .height(Size::fill())
                    .child(
                        ScrollView::new().expanded().child(
                            rect()
                                .width(Size::fill())
                                .children(rows)
                                .maybe_child(show_all),
                        ),
                    ),
            )
    }
}
