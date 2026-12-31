use std::path::{Path, PathBuf};
use std::rc::Rc;

use bk::buttons::MenuButton;
use bk::choices::IconPicker;
use bk::menu::{CheckState, MenuItem};
use bk::popover::Popover;
use bk::prelude::*;
use bk::styles::{DividerStyle, IconPickerStyle};
use bk::views::feedback::Alert;
use torin::prelude::{Area, Gaps};

use crate::folder_style::{self, Adornment, Group};
use crate::localize::tr;
use crate::menus::EDIT_TAGS;
use crate::tags::{self, COLORS, TagColor};
use crate::{icons, platform};

// Finder's popover: 346 × 696 with its content 13 in; the rows' tops are measured (folder-customization.md §1).
const SIZE: (f32, f32) = (346.0, 696.0);
const INSET: f32 = 13.0;
const PREVIEW: f32 = 80.0;
const DOT: f32 = 26.0;
const DOT_PITCH: f32 = 34.0;
const GRID_HEIGHT: f32 = 426.0;
const BUTTON_WIDTH: f32 = 147.0;
const MORE: f32 = 28.0;
const MORE_PLUS: f32 = 17.0;
// The disc's ink: white at this alpha in Dark lifts Finder's popover from 50 to 85 (capture 02).
const MORE_DISC: f32 = 0.17;
// Finder's grid draws its symbols at a 17 pt font: `person.crop.circle` is 17 pt across (capture 02).
const SYMBOL: f32 = 17.0;
// The longest side a symbol reaches at that font, which its raster is drawn at.
const SYMBOL_ROOM: f32 = 2.0 * SYMBOL;
// Its ink: white at this alpha in Dark gives Finder's gray of 181 over the popover's 52.
const SYMBOL_INK: f32 = 0.64;
// Finder's hairline sits this far under the color row; the grid's first heading stays 33 under it.
const DIVIDER_GAP: f32 = 31.0;
// Its ink: white at this alpha in Dark lifts Finder's popover from 52 to 87 (capture 02).
const DIVIDER_INK: f32 = 0.17;
// Between a chosen emoji and «Emojis» on Finder's button (capture 03).
const EMOJI_GAP: f32 = 9.0;
// The «+» menu's ids: a tag's name after this prefix, else an action the window performs.
const TAG: &str = "tag:";
/// The «+» menu's «Editar todas las etiquetas…», which opens Settings ▸ Tags.
pub const EDIT_ALL_TAGS: &str = "edit-all-tags";

/// Customize Folder for `folder` at `anchor`; `color_tags` names the tag of each of `tags::COLORS`, `plain_tags` the
/// tags with no color, and `forward` takes the «+» menu's window actions (`EDIT_TAGS`, `EDIT_ALL_TAGS`).
#[derive(Clone, PartialEq)]
pub struct Request {
    pub folder: PathBuf,
    pub color_tags: Vec<String>,
    pub plain_tags: Vec<String>,
    pub forward: State<Option<String>>,
    pub anchor: Area,
}

/// A request the window opens from its own render: opened from a context menu's callback, the popover would
/// belong to the menu and close with it.
pub fn use_customize_folder() -> State<Option<Request>> {
    let mut request = use_state(|| None::<Request>);
    use_side_effect(move || {
        let Some(Request {
            folder,
            color_tags,
            plain_tags,
            forward,
            anchor,
        }) = request.read().clone()
        else {
            return;
        };
        request.set(None);
        Popover::new(SIZE, move || {
            CustomizeFolder {
                folder: folder.clone(),
                color_tags: color_tags.clone(),
                plain_tags: plain_tags.clone(),
                forward,
            }
            .into_element()
        })
        .show(anchor);
    });
    request
}

#[derive(PartialEq)]
struct CustomizeFolder {
    folder: PathBuf,
    color_tags: Vec<String>,
    plain_tags: Vec<String>,
    forward: State<Option<String>>,
}

impl Component for CustomizeFolder {
    fn render(&self) -> impl IntoElement {
        icons::use_icon_updates();
        let folder = self.folder.clone();
        let mut folder_tags = use_state({
            let folder = folder.clone();
            move || tags::tags(&folder)
        });
        let recorded = use_state({
            let folder = folder.clone();
            move || platform::folder_adornment(&folder)
        });
        // The platform's symbols in Finder's groups; one it has no artwork for is left out, never drawn as a folder.
        let groups = use_hook(|| {
            let groups: Vec<(Group, Vec<(&'static str, Bytes)>)> =
                folder_style::symbols(platform::FOLDER_SYMBOLS)
                    .into_iter()
                    .map(|(group, names)| {
                        let cells = names
                            .into_iter()
                            .filter_map(|name| Some((name, icons::symbol(name)?)));
                        (group, cells.collect::<Vec<_>>())
                    })
                    .filter(|(_, cells)| !cells.is_empty())
                    .collect();
            Rc::new(groups)
        });
        let names: Vec<&'static str> = groups
            .iter()
            .flat_map(|(_, cells)| cells.iter().map(|(name, _)| *name))
            .collect();
        let chosen = use_state(|| symbol_index(recorded.peek().as_ref(), &names));
        // A choice that waits for AL15: the folder's own image goes first.
        let waiting = use_state(|| None::<Adornment>);
        let alert_shown = use_state(|| false);

        let apply = {
            let folder = folder.clone();
            move |adornment: Option<Adornment>| {
                let mut recorded = recorded;
                if platform::set_folder_adornment(&folder, adornment.as_ref()).is_ok() {
                    recorded.set(adornment);
                    icons::restyle(std::slice::from_ref(&folder));
                }
            }
        };
        let choose = {
            let apply = apply.clone();
            let folder = folder.clone();
            move |adornment: Option<Adornment>| match platform::has_custom_icon(&folder) {
                true => {
                    let (mut waiting, mut alert_shown) = (waiting, alert_shown);
                    waiting.set(adornment);
                    alert_shown.set(true);
                }
                false => apply(adornment),
            }
        };
        use_side_effect({
            let (choose, names) = (choose.clone(), names.clone());
            move || {
                let symbol = (*chosen.read())
                    .and_then(|index| names.get(index))
                    .map(|name| Adornment::Symbol(name.to_string()));
                if symbol.is_some() && symbol != *recorded.peek() {
                    choose(symbol);
                }
            }
        });
        // «Emojis» shows a focused field that the system's picker types into, else the user (folder-customization.md
        // §6); an emoji there replaces the figure.
        let mut typing_emoji = use_state(|| false);
        let typed = use_state(String::new);
        use_side_effect(move || {
            let Some(emoji @ Adornment::Emoji(_)) = Adornment::parse(typed.read().as_bytes())
            else {
                return;
            };
            let (mut typed, mut chosen) = (typed, chosen);
            typed.set(String::new());
            typing_emoji.set(false);
            chosen.set(None);
            choose(Some(emoji));
        });

        let applied: Vec<TagColor> = folder_tags
            .read()
            .iter()
            .filter_map(|tag| {
                COLORS
                    .into_iter()
                    .find(|&color| self.color_tags[color as usize] == *tag)
            })
            .collect();
        let toggle = {
            let folder = folder.clone();
            move |name: &str| {
                if tags::toggle(std::slice::from_ref(&folder), name).is_ok() {
                    let mut folder_tags = folder_tags;
                    folder_tags.set(tags::tags(&folder));
                    icons::restyle(std::slice::from_ref(&folder));
                }
            }
        };
        let dot = |color: TagColor| {
            let name = self.color_tags[color as usize].clone();
            let toggle = toggle.clone();
            tag_dot(color, applied.contains(&color)).on_press(move |_| toggle(&name))
        };
        let (forward, menu_toggle) = (self.forward, toggle.clone());
        let more = MenuButton::system_image(
            tr!("folder-more-tags"),
            Symbol::Plus,
            more_items(&self.plain_tags, &folder_tags.read()),
        )
        // Finder's: a gray disc as big as a dot, with a plus in the label color (folder-customization.md capture 02).
        // shortcut: Light mirrors Dark's measured disc in black; measure it once Finder can be captured in Light.
        .style(|style| MenuButtonStyle {
            height: MORE,
            icon_size: MORE_PLUS,
            shape: Shape::Capsule,
            icon_only_background: StateValue::new(ShapeStyle::Color(ink(MORE_DISC))),
            ..style
        })
        .on_activate(move |id: String| match id.strip_prefix(TAG) {
            Some(name) => menu_toggle(name),
            None => {
                let mut forward = forward;
                forward.set(Some(id));
            }
        });
        let rest: Vec<TagColor> = COLORS
            .into_iter()
            .filter(|color| !applied.contains(color))
            .collect();
        let remove_tags = {
            let folder = folder.clone();
            let colored: Vec<String> = self.color_tags.clone();
            move |_| {
                let kept: Vec<String> = tags::tags(&folder)
                    .into_iter()
                    .filter(|tag| !colored.contains(tag))
                    .collect();
                if tags::set_tags(&folder, &kept).is_ok() {
                    folder_tags.set(kept);
                    icons::restyle(std::slice::from_ref(&folder));
                }
            }
        };
        let dots = rect()
            .width(Size::fill())
            .height(Size::px(DOT))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::Center)
            .padding(Gaps::new(0.0, 0.0, 0.0, 12.0))
            .spacing(DOT_PITCH - DOT)
            .child(
                rect().margin(Gaps::new(0.0, 2.0, 0.0, 0.0)).child(
                    IconButton::new(Symbol::TagSlash, tr!("remove-all-tags"))
                        .disabled(applied.is_empty())
                        .on_press(remove_tags),
                ),
            )
            .children(applied.iter().map(|&color| dot(color).into_element()))
            .maybe_child((!applied.is_empty()).then(|| {
                rect()
                    .width(Size::px(1.0))
                    .height(Size::px(18.0))
                    .background_style(ShapeStyle::Role(Role::Separator))
            }))
            .children(rest.into_iter().map(|color| dot(color).into_element()))
            .child(more);

        let picker = groups.iter().fold(
            IconPicker::new(tr!("folder-symbols"), chosen).style(|style| IconPickerStyle {
                image_size: SYMBOL_ROOM,
                image: StateValue::new(ShapeStyle::Color(ink(SYMBOL_INK))),
                ..style
            }),
            |picker, (group, cells)| {
                picker.group(
                    group.title(),
                    cells.iter().map(|(name, image)| {
                        // shortcut: a screen reader says the symbol's name (`music.note`); translate the names.
                        let (width, height) = symbol_frame(image);
                        let image = Image::data(image.clone())
                            .rendering_mode(TemplateRenderingMode::Template)
                            .frame(width, height);
                        (name.to_string(), image)
                    }),
                )
            },
        );
        let clear = {
            let apply = apply.clone();
            move |_| {
                let mut chosen = chosen;
                chosen.set(None);
                apply(None);
            }
        };
        let pick_emoji = move |_| {
            typing_emoji.set(true);
            platform::show_character_picker();
        };
        let preview = match icons::icon(&folder, PREVIEW) {
            Some(bytes) => Image::data(bytes),
            None => Image::system(Symbol::Folder),
        }
        .size(PREVIEW);
        let name = folder
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());

        rect()
            .expanded()
            .padding(Gaps::new(INSET + 23.0, INSET, INSET + 8.0, INSET))
            .direction(Direction::Vertical)
            .cross_align(Alignment::Center)
            .child(preview)
            .child(
                rect()
                    .height(Size::px(41.0))
                    .center()
                    .child(Text::new(name)),
            )
            .child(dots)
            // Finder's hairline between the color row and the grid (folder-customization.md capture 02).
            .child(
                rect()
                    .width(Size::fill())
                    .margin(Gaps::new(DIVIDER_GAP, 0.0, 0.0, 0.0))
                    .child(Divider::new().style(|style| DividerStyle {
                        line: StateValue::new(ShapeStyle::Color(ink(DIVIDER_INK))),
                        ..style
                    })),
            )
            .child(
                rect()
                    .margin(Gaps::new(33.0 - DIVIDER_GAP - 1.0, 0.0, 0.0, 0.0))
                    .width(Size::fill())
                    .height(Size::px(GRID_HEIGHT))
                    .child(ScrollView::new().expanded().child(picker)),
            )
            .child(
                rect()
                    .margin(Gaps::new(9.0, 0.0, 0.0, 0.0))
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::SpaceBetween)
                    .child(
                        Button::new(tr!("clear-folder-symbol"))
                            .width(Size::px(BUTTON_WIDTH))
                            .disabled(recorded.read().is_none())
                            .on_press(clear),
                    )
                    .child(match (*typing_emoji.read(), recorded.read().clone()) {
                        (true, _) => TextField::new(typed, tr!("folder-emojis"))
                            .width(Size::px(BUTTON_WIDTH))
                            .auto_focus(true)
                            .into_element(),
                        (false, Some(Adornment::Emoji(emoji))) => Button::new(tr!("folder-emojis"))
                            .label(move || {
                                rect()
                                    .direction(Direction::Horizontal)
                                    .spacing(EMOJI_GAP)
                                    .child(Text::new(emoji.clone()))
                                    .child(Text::new(tr!("folder-emojis")))
                            })
                            .width(Size::px(BUTTON_WIDTH))
                            .on_press(pick_emoji)
                            .into_element(),
                        (false, _) => {
                            Button::system_image(tr!("folder-emojis"), Symbol::FaceSmiling)
                                .width(Size::px(BUTTON_WIDTH))
                                .on_press(pick_emoji)
                                .into_element()
                        }
                    }),
            )
            .alert(alert_shown, move || {
                let (apply, folder, names) = (apply.clone(), folder.clone(), names.clone());
                crate::window::wide(Alert::new(tr!("remove-icon-to-customize"), ""))
                    .critical()
                    .confirm(tr!("remove-and-customize"), move |_| {
                        if platform::set_custom_icon(&folder, None).is_ok() {
                            apply(waiting.peek().clone());
                        }
                    })
                    .destructive()
                    .cancel(tr!("keep-current-icon"), move |_| {
                        let mut chosen = chosen;
                        chosen.set(symbol_index(recorded.peek().as_ref(), &names));
                    })
            })
    }
}

// Finder's «+» menu: the tags with no color, a separator, «Editar etiquetas…» and «Editar todas las etiquetas…».
// shortcut: an applied tag shows a check, which Finder's menu was not measured for; check once it is.
fn more_items(plain: &[String], applied: &[String]) -> Vec<MenuItem> {
    plain
        .iter()
        .map(|name| {
            MenuItem::action(format!("{TAG}{name}"), name.clone())
                .with_check(CheckState::Checkbox(applied.contains(name)))
        })
        .chain((!plain.is_empty()).then_some(MenuItem::Separator))
        .chain([
            MenuItem::action(EDIT_TAGS.id, tr!("edit-folder-tags")),
            MenuItem::action(EDIT_ALL_TAGS, tr!("edit-all-tags")),
        ])
        .collect()
}

// White at `alpha` in Dark, as measured on Finder's popover; black in Light, mirrored.
fn ink(alpha: f32) -> Rgba {
    match bk::theme::resolved().scheme.is_dark() {
        true => Rgba::rgba8(255, 255, 255, alpha),
        false => Rgba::rgba8(0, 0, 0, alpha),
    }
}

// A symbol's own width and height at Finder's font, from the pixels the platform drew it at.
fn symbol_frame(image: &[u8]) -> (f32, f32) {
    let em = platform::SYMBOL_EM;
    let (width, height) = bk::symbol::pixel_size(image).unwrap_or((em, em));
    let points = |pixels: u32| pixels as f32 / em as f32 * SYMBOL;
    (points(width), points(height))
}

fn symbol_index(adornment: Option<&Adornment>, names: &[&str]) -> Option<usize> {
    match adornment {
        Some(Adornment::Symbol(name)) => names.iter().position(|symbol| symbol == name),
        _ => None,
    }
}

// Finder's 26-point tag dot, flat in the system color (capture 02); a check mark once the folder has the tag.
fn tag_dot(color: TagColor, applied: bool) -> Rect {
    let help = match applied {
        true => tr!("remove-tag-from-folder"),
        false => tr!("add-tag-to-folder"),
    };
    rect()
        .width(Size::px(DOT))
        .height(Size::px(DOT))
        .corner_radius(DOT / 2.0)
        .background(bk::prelude::color(color.rim()))
        .center()
        .a11y_role(AccessibilityRole::Button)
        .a11y_alt(format!("{} – {help}", color.name()))
        .maybe_child(applied.then(|| {
            // White in both schemes and semibold, as Finder's (capture 02).
            Image::system(Symbol::Checkmark)
                .font_weight(SymbolWeight::Semibold)
                .color(Rgba::rgb8(255, 255, 255))
                .size(14.0)
        }))
}

/// Whether Customize Folder is offered for `path`: one folder, not a package.
pub fn offered(path: &Path) -> bool {
    // A share keeps none of what Customize Folder writes.
    !platform::on_share(path) && path.is_dir() && !platform::is_package(path)
}
