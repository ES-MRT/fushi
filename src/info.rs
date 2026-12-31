use std::cell::{Cell, RefCell};
use std::ffi::CStr;
use std::fs;
use std::mem::MaybeUninit;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bk::app::{
    COPY, CUT, PASTE, Publisher, use_app_storage, use_defaults, use_dismiss_window,
    use_menu_action, use_published,
};
use bk::drag::DragPayload;
use bk::main_menu::{use_menu_enabled, use_menu_label};
use bk::menu::MenuIcon;
use bk::pasteboard::Pasteboard;
use bk::platform::WindowControls;
use bk::prelude::*;
use bk::styles::{DisclosureGroupStyle, TextFieldStyle};
use bk::views::feedback::Alert;
use bk::views::group::DisclosureGroup;
use torin::prelude::Gaps;

use crate::localize::tr;
use crate::menus::SHOW_INSPECTOR;
use crate::ops::{Change, Step};
use crate::settings::Preferences;
use crate::window::{self, extension_question};
use crate::{ID, folder, format, icons, ops, panels, platform, quick_look, tags};

const LABEL_WIDTH: f32 = 77.0;
const VALUE_WIDTH: f32 = 160.0;
// docs/finder-behavior/get-info.md: the window's width, the Preview section's text view, picture and icon.
const WINDOW_WIDTH: f32 = 265.0;
const PREVIEW_WIDTH: f32 = 233.0;
const PREVIEW_TEXT_HEIGHT: f32 = 480.0;
const PREVIEW_ICON: f32 = 128.0;
// Finder lists Open With's apps with their 16 pt icons.
const APP_ICON: f32 = 16.0;
// More Info's labels are longer than General's; Finder widens their column.
const MORE_INFO_LABEL_WIDTH: f32 = 100.0;
// Measured on Finder's window (fushi-lab compare-2026-12-10, get-info.md "Header" and "Sections"): the icon's box
// 5 pt in and 4 pt under the title bar, the name right after it; the tag field 4 pt in, 2 pt under the header, a
// square 33 pt tall with a hairline and its text 1 pt under its top; sections 10 pt in, each a 19 pt row of 11 pt
// text, their content 5 pt under it and 6 pt over the next line; rows 14 pt apart with values 6 pt after labels,
// General's first text 2 pt lower than a bare Text would sit; its checkboxes 14 pt under the rows, 20 pt apart, at x 75.
// Every stack here sets `spacing(0.0)`: a VStack's adaptive SwiftUI gaps (8 pt) would sit between all of these.
const HEADER_PADDING: Gaps = Gaps::new(5.0, 9.0, 0.0, 5.0);
const TAG_FIELD: (f32, Gaps) = (33.0, Gaps::new(1.0, 4.0, 3.0, 4.0));
const TAG_TEXT_HEIGHT: f32 = 18.0;
const SECTION_INSET: Gaps = Gaps::new(0.0, 8.0, 0.0, 10.0);
const SECTION_ROW: f32 = 19.0;
const SECTION_CONTENT: Gaps = Gaps::new(5.0, 0.0, 6.0, 0.0);
const ROW_GAP: f32 = 6.0;
const CHECKBOXES_TOP: f32 = 14.0;
const CHECKBOX_GAP: f32 = 6.0;
const CHECKBOX_INSET: f32 = 59.0;
const GENERAL_PADDING: Gaps = Gaps::new(2.0, 0.0, 1.0, 0.0);
// Preview's text sits in a frame 5 pt in, of a 2 pt line, its text 7 pt inside it.
const PREVIEW_FRAME: f32 = 2.0;
const PREVIEW_TEXT_INSET: Gaps = Gaps::new(1.0, 7.0, 1.0, 7.0);
const PREVIEW_INDENT: f32 = 5.0;

/// Which sections Info windows open with: a toggle holds for the windows opened after it, across launches, as
/// Finder's `FXInfoPanesExpanded` (get-info.md, "Expanded state").
#[derive(Clone, Copy)]
struct Panes {
    general: State<bool>,
    more_info: State<bool>,
    name: State<bool>,
    comments: State<bool>,
    open_with: State<bool>,
    preview: State<bool>,
    sharing: State<bool>,
}

fn use_panes() -> Panes {
    Panes {
        general: use_app_storage("info_general", true),
        more_info: use_app_storage("info_more_info", false),
        name: use_app_storage("info_name", false),
        comments: use_app_storage("info_comments", false),
        open_with: use_app_storage("info_open_with", false),
        preview: use_app_storage("info_preview", true),
        sharing: use_app_storage("info_sharing", false),
    }
}

/// The value an Info window opens with: one window per item, as Finder's ⌘I (docs/finder-behavior/get-info.md).
#[derive(Clone, Debug, PartialEq)]
pub struct Info(pub PathBuf);

/// What one account may do with an item: one `rwx` triplet of its mode, in Finder's words.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Privilege {
    ReadWrite,
    ReadOnly,
    WriteOnly,
    NoAccess,
}

/// The privileges in the order of Get Info's pop-up menus.
const PRIVILEGES: [Privilege; 4] = [
    Privilege::ReadWrite,
    Privilege::ReadOnly,
    Privilege::WriteOnly,
    Privilege::NoAccess,
];

/// Finder's symbols for the owner, the group and everyone in Sharing & Permissions (icons-specs-for-sessions.md).
const ACCOUNT_SYMBOLS: [Symbol; 3] = [
    Symbol::PersonCropCircle,
    Symbol::Person2Fill,
    Symbol::Person2Fill,
];

/// `mode` with the read and write bits of the triplet `shift` bits up set to `privilege`; execute bits stay.
fn with_privilege(mode: u32, shift: u32, privilege: Privilege) -> u32 {
    let bits = match privilege {
        Privilege::ReadWrite => 0o6,
        Privilege::ReadOnly => 0o4,
        Privilege::WriteOnly => 0o2,
        Privilege::NoAccess => 0,
    };
    mode & !(0o6 << shift) | bits << shift
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// The privilege of the triplet `shift` bits up in `mode` (6 owner, 3 group, 0 everyone).
pub fn privilege(mode: u32, shift: u32) -> Privilege {
    match (mode >> shift & 0o4 != 0, mode >> shift & 0o2 != 0) {
        (true, true) => Privilege::ReadWrite,
        (true, false) => Privilege::ReadOnly,
        (false, true) => Privilege::WriteOnly,
        (false, false) => Privilege::NoAccess,
    }
}

/// The triplet that applies to the user, in POSIX order: the owner's, else a group of theirs, else everyone's.
fn own_shift(owner: u32, group: u32, user: u32, groups: &[u32]) -> u32 {
    if user == owner {
        6
    } else if groups.contains(&group) {
        3
    } else {
        0
    }
}

/// `measure` of every one of `paths` from the search service's index, at once; none unless it covers them all.
fn quick_sizes(paths: &[PathBuf]) -> Option<Vec<(u64, u64, u64)>> {
    bk::search::folder_sizes(paths)
        .into_iter()
        .map(|size| size.map(|size| (size.size, size.disk_size, size.items)))
        .collect()
}

/// Bytes, bytes on disk and items of `path` and all it holds, the folder included; a symlink counts as itself, and a
/// disk mounted inside counts as its folder alone, as `du -x`: a network share or `/proc` would never end.
pub fn measure(path: &Path) -> (u64, u64, u64) {
    measure_until(path, &AtomicBool::new(false))
}

/// `measure` that stops descending once `stop` is set; what it returns then is partial.
pub fn measure_until(path: &Path, stop: &AtomicBool) -> (u64, u64, u64) {
    match fs::symlink_metadata(path) {
        Ok(metadata) => measure_on(path, metadata.dev(), stop),
        Err(_) => (0, 0, 0),
    }
}

fn measure_on(path: &Path, device: u64, stop: &AtomicBool) -> (u64, u64, u64) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return (0, 0, 0);
    };
    if !metadata.is_dir() || metadata.dev() != device {
        return (metadata.len(), metadata.blocks() * 512, 1);
    }
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .take_while(|_| !stop.load(Ordering::Relaxed))
        .map(|entry| measure_on(&entry.path(), device, stop))
        .fold((0, 0, 1), |total, item| {
            (total.0 + item.0, total.1 + item.1, total.2 + item.2)
        })
}

/// A flag set when the view goes, so its size count stops walking.
pub fn use_closed() -> Arc<AtomicBool> {
    let closed = use_hook(|| Arc::new(AtomicBool::new(false)));
    use_drop({
        let closed = closed.clone();
        move || closed.store(true, Ordering::Relaxed)
    });
    closed
}

/// A count with a comma between thousands, as Finder writes exact byte counts ("27,660").
pub fn grouped(count: u64) -> String {
    let digits = count.to_string();
    digits
        .chars()
        .enumerate()
        .flat_map(|(index, digit)| {
            let comma = index > 0 && (digits.len() - index).is_multiple_of(3);
            comma.then_some(',').into_iter().chain([digit])
        })
        .collect()
}

fn privilege_name(privilege: Privilege) -> &'static str {
    match privilege {
        Privilege::ReadWrite => tr!("privilege-read-write"),
        Privilege::ReadOnly => tr!("privilege-read-only"),
        Privilege::WriteOnly => tr!("privilege-write-only"),
        Privilege::NoAccess => tr!("privilege-none"),
    }
}

fn access_summary(privilege: Privilege) -> &'static str {
    match privilege {
        Privilege::ReadWrite => tr!("access-read-write"),
        Privilege::ReadOnly => tr!("access-read-only"),
        Privilege::WriteOnly => tr!("access-write-only"),
        Privilege::NoAccess => tr!("access-none"),
    }
}

pub fn user_name(uid: u32) -> Option<String> {
    let mut entry = MaybeUninit::<libc::passwd>::uninit();
    let mut buffer = vec![0 as libc::c_char; 4096];
    let mut found = std::ptr::null_mut();
    // SAFETY: the buffers outlive the call; `found` is null or points at `entry`, whose strings live in `buffer`.
    unsafe {
        let code = libc::getpwuid_r(
            uid,
            entry.as_mut_ptr(),
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        );
        (code == 0 && !found.is_null()).then(|| {
            CStr::from_ptr((*found).pw_name)
                .to_string_lossy()
                .into_owned()
        })
    }
}

pub fn group_name(gid: u32) -> Option<String> {
    let mut entry = MaybeUninit::<libc::group>::uninit();
    let mut buffer = vec![0 as libc::c_char; 4096];
    let mut found = std::ptr::null_mut();
    // SAFETY: the buffers outlive the call; `found` is null or points at `entry`, whose strings live in `buffer`.
    unsafe {
        let code = libc::getgrgid_r(
            gid,
            entry.as_mut_ptr(),
            buffer.as_mut_ptr(),
            buffer.len(),
            &mut found,
        );
        (code == 0 && !found.is_null()).then(|| {
            CStr::from_ptr((*found).gr_name)
                .to_string_lossy()
                .into_owned()
        })
    }
}

fn own_groups() -> Vec<u32> {
    // SAFETY: a zero count asks only for the number of groups and writes nothing.
    let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    let mut groups: Vec<u32> = vec![0; count.max(0) as usize];
    // SAFETY: `groups` holds `count` entries, which getgroups fills and reports.
    let filled = unsafe { libc::getgroups(count, groups.as_mut_ptr()) };
    groups.truncate(filled.max(0) as usize);
    // SAFETY: getegid has no preconditions and cannot fail.
    groups.push(unsafe { libc::getegid() });
    groups
}

/// Get Info's Where: the folders from `folder`'s disk down to it, joined by " ▸ ", as Finder's starts at the volume.
fn place(folder: &Path) -> String {
    let root = volume_root(folder);
    let mut names: Vec<String> = folder
        .ancestors()
        .take_while(|path| path.starts_with(root))
        .map(platform::display_name)
        .collect();
    names.reverse();
    names.join(tr!("path-separator"))
}

/// The folder `folder`'s disk is mounted at: the startup disk's `/` for a disk mounted right under it, as APFS's
/// firmlinked `/Users` or a `/home` partition, which Finder shows inside Macintosh HD.
fn volume_root(folder: &Path) -> &Path {
    let device = |path: &Path| fs::metadata(path).map(|metadata| metadata.dev()).ok();
    folder
        .ancestors()
        .find(|path| path.ancestors().count() > 2 && device(path) != path.parent().and_then(device))
        .unwrap_or(Path::new("/"))
}

/// The first and last of `times`, as Get Summary Info shows a span of dates.
fn span(times: impl Iterator<Item = std::time::SystemTime>) -> String {
    let times: Vec<_> = times.collect();
    let shown =
        |time: Option<&std::time::SystemTime>| time.map(|time| format::date_absolute(*time));
    match (shown(times.iter().min()), shown(times.iter().max())) {
        (Some(first), Some(last)) if first == last => first,
        (Some(first), Some(last)) => format!("{first} – {last}"),
        _ => tr!("no-size").to_owned(),
    }
}

fn row(label: &'static str, value: String) -> impl IntoElement {
    row_in(LABEL_WIDTH, label, value)
}

// Finder's labels end 87 pt in, their values start 93 pt in, and a label stays on a wrapped value's first line.
fn row_in(label_width: f32, label: &'static str, value: String) -> impl IntoElement {
    HStack::new()
        .spacing(ROW_GAP)
        .cross_align(Alignment::Start)
        .child(
            rect()
                .width(Size::px(label_width))
                .cross_align(Alignment::End)
                .child(Text::new(label).font(SUBHEADLINE)),
        )
        .child(
            rect()
                .width(Size::px(VALUE_WIDTH + LABEL_WIDTH - label_width))
                .child(Text::new(value).font(SUBHEADLINE)),
        )
}

// Finder's sections open with AppKit's disclosure button, gray in Dark where the kit's SwiftUI triangle is white (docs/reference/finder-behavior/get-info-text-expanded.png; BK's macos-control-metrics.md, "Disclosure triangle").
fn triangle() -> Rgba {
    let look = bk::theme::resolved();
    match (look.contrast, look.scheme.is_dark()) {
        (false, false) => Rgba::rgb8(0xc0, 0xc0, 0xc0),
        (false, true) => Rgba::rgb8(0x80, 0x80, 0x80),
        (true, false) => Rgba::rgba8(0, 0, 0, 0.74),
        (true, true) => Rgba::rgba8(255, 255, 255, 0.68),
    }
}

/// One of Get Info's sections: its row, then `content`.
fn section(title: &'static str, expanded: State<bool>, content: impl IntoElement) -> Element {
    rect()
        .width(Size::fill())
        .padding(SECTION_INSET)
        .child(
            DisclosureGroup::new(title)
                .is_expanded(expanded)
                .style(|style| DisclosureGroupStyle {
                    row_height: SECTION_ROW,
                    chevron: StateValue::new(ShapeStyle::Color(triangle())),
                    font: SUBHEADLINE,
                    ..style
                })
                .child(
                    rect()
                        .width(Size::fill())
                        .padding(SECTION_CONTENT)
                        .child(content),
                ),
        )
        .into_element()
}

/// `content` inside a `width` frame in `ink`, drawn as a fill behind the content's own window background.
fn framed(ink: Role, width: f32, content: impl IntoElement) -> Rect {
    rect()
        .padding(width)
        .background_style(ShapeStyle::Role(ink))
        .child(
            rect()
                .expanded()
                .background_style(ShapeStyle::Role(Role::ContentBackground))
                .child(content),
        )
}

/// The header's tag field: Finder's square box, its text at the top left.
fn tags_field(tags: State<String>) -> Element {
    let (height, margin) = TAG_FIELD;
    rect()
        .width(Size::fill())
        .padding(margin)
        .child(
            framed(
                Role::ControlBorder,
                1.0,
                TextField::new(tags, tr!("info-add-tags"))
                    .width(Size::fill())
                    .style(|style| TextFieldStyle {
                        height: TAG_TEXT_HEIGHT,
                        padding_x: 0.0,
                        ..style.plain()
                    }),
            )
            .width(Size::fill())
            .height(Size::px(height)),
        )
        .into_element()
}

/// A General checkbox bound to one of the item's flags (`read`, `write`) and whether the system has the flag: a
/// change writes it, and a refused write puts the box back.
fn use_flag(
    current: State<PathBuf>,
    read: fn(&Path) -> Option<bool>,
    write: fn(&Path, bool) -> std::io::Result<()>,
) -> (State<bool>, bool) {
    let shown = read(&current.peek());
    let mut checked = use_state(move || shown.unwrap_or_default());
    use_side_effect(move || {
        let on = *checked.read();
        let path = current.peek().clone();
        if read(&path).is_some_and(|was| was != on) && write(&path, on).is_err() {
            checked.set(!on);
        }
    });
    (checked, shown.is_some())
}

/// What the Preview section draws of the file itself.
#[derive(Clone, PartialEq)]
enum Contents {
    Text(String),
    Picture(Bytes),
}

fn contents(path: &Path) -> Option<Contents> {
    // One on a share shows its thumbnail, made off the UI thread: the file itself is a download.
    if platform::on_share(path) || !path.is_file() {
        return None;
    }
    if let Some(text) = quick_look::text(path) {
        return Some(Contents::Text(text));
    }
    quick_look::pixel_size(path)
        .filter(quick_look::decodes)
        .and_then(|_| quick_look::picture_bytes(path))
        .map(|bytes| Contents::Picture(bytes.into()))
}

/// Get Info's Preview section: a text file's text, a picture, a thumbnail, else the 128 pt icon (get-info.md).
fn preview(path: &Path, contents: Option<Contents>) -> Element {
    if let Some(Contents::Text(text)) = contents {
        return rect()
            .padding(Gaps::new(0.0, 0.0, 0.0, PREVIEW_INDENT))
            .child(
                framed(
                    Role::Outline,
                    PREVIEW_FRAME,
                    ScrollView::new().expanded().child(
                        rect()
                            .width(Size::fill())
                            .padding(PREVIEW_TEXT_INSET)
                            .child(Text::new(text).font(Font { size: 11, ..MONO })),
                    ),
                )
                .width(Size::px(PREVIEW_WIDTH + PREVIEW_FRAME))
                .height(Size::px(PREVIEW_TEXT_HEIGHT + PREVIEW_FRAME)),
            )
            .into_element();
    }
    let picture = match contents {
        Some(Contents::Picture(bytes)) => Some(bytes),
        _ => icons::picture(path, PREVIEW_WIDTH, false),
    };
    match picture {
        Some(bytes) => Image::data(bytes).size(PREVIEW_WIDTH).into_element(),
        None => rect()
            .width(Size::px(PREVIEW_WIDTH))
            .center()
            .maybe_child(
                icons::icon(path, PREVIEW_ICON).map(|png| Image::data(png).size(PREVIEW_ICON)),
            )
            .into_element(),
    }
}

#[derive(PartialEq)]
pub struct InfoWindow(pub PathBuf);

impl Component for InfoWindow {
    // The inspector shows one item after another in the same window: a new item starts the view afresh.
    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.0)
    }

    fn render(&self) -> impl IntoElement {
        // The item can be renamed here, so the window follows its path.
        let current = use_state(|| self.0.clone());
        let path = current.read().clone();
        let name = platform::display_name(&path);
        let panes = use_panes();
        let controls = WindowControls::get();
        use_side_effect(move || {
            controls.set_title(tr!(
                "info-title",
                name = platform::display_name(&current.read())
            ))
        });
        // The item as the window's document gives the title bar its icon, as Finder's (get-info.md, "Window").
        let document = use_document(|_| Ok(()));
        use_side_effect(move || document.set_url(Some(current.read().clone())));
        let closed = use_closed();
        let measured = use_published(None, {
            let path = path.clone();
            move |publisher| {
                std::thread::spawn(move || {
                    // The search service answers at once; the walk then gives the exact count, hidden items included.
                    if let Some(quick) = quick_sizes(std::slice::from_ref(&path)) {
                        publisher.send(Some(quick[0]));
                    }
                    publisher.send(Some(measure_until(&path, &closed)));
                });
            }
        });
        let comment = use_state({
            let path = path.clone();
            move || tags::comment(&path)
        });
        // shortcut: a comment, tags or privileges the file system refuses are dropped without a word; upgrade with an alert.
        use_side_effect(move || {
            let typed = comment.read().clone();
            let path = current.peek().clone();
            if typed != tags::comment(&path) {
                let _ = tags::set_comment(&path, &typed);
            }
        });
        let tag_text = use_state(|| tags::tags(&self.0).join(", "));
        let (stationery, can_stationery) =
            use_flag(current, platform::stationery, platform::set_stationery);
        let (locked, can_lock) = use_flag(current, platform::locked, platform::set_locked);
        // One undo step for the whole typing, unless another edit came between.
        let typing = use_hook(|| Rc::new(Cell::new(false)));
        use_side_effect(move || {
            let typed = tags::parse(tag_text.read().as_bytes());
            let path = current.peek().clone();
            let before = tags::tags(&path);
            if typed != before && tags::set_tags(&path, &typed).is_ok() {
                icons::restyle(std::slice::from_ref(&path));
                let (mut undo, _) = window::undo_stacks();
                if typing.replace(true) && extended(&mut undo.write(), &path, &before, &typed) {
                    return;
                }
                window::record(Step {
                    action: "tags-edit",
                    name: platform::display_name(&path),
                    count: 1,
                    changes: vec![Change::Tagged {
                        path,
                        before,
                        after: typed,
                    }],
                });
            }
        });
        // The header icon takes the selection, and Edit then copies, pastes or cuts the item's own image
        // (folder-customization.md §3).
        let (arrived, restyled) = icons::use_icon_arrivals();
        let _ = (arrived.read(), restyled.read());
        let previewed = use_memo(move || {
            // A rotated picture is another file.
            restyled.read();
            (*panes.preview.read())
                .then(|| contents(&current.read()))
                .flatten()
        });
        let mut icon_selected = use_state(|| false);
        let icon_chosen = *icon_selected.read();
        use_menu_enabled(COPY.id, icon_chosen);
        use_menu_enabled(
            PASTE.id,
            icon_chosen && (path.is_dir() || platform::FILE_ICONS),
        );
        use_menu_enabled(CUT.id, icon_chosen && platform::has_custom_icon(&path));
        use_menu_action(move |id| {
            let path = current.peek().clone();
            match id {
                _ if !*icon_selected.peek() => {}
                _ if id == PASTE.id => {
                    if let Some(DragPayload::Image(png)) = Pasteboard::general().paste() {
                        set_image(&path, Some(&png));
                    }
                }
                _ if id == COPY.id || id == CUT.id => {
                    let copied = icons::icon(&path, 512.0)
                        .filter(|bytes| bytes.starts_with(PNG))
                        .is_some_and(|png| {
                            Pasteboard::general().copy(&DragPayload::Image(png.to_vec()))
                        });
                    // Cut drops the picture only once the board holds it: Linux's board takes no picture yet.
                    if id == CUT.id && copied {
                        set_image(&path, None);
                    }
                }
                _ => {}
            }
        });
        let name_text = use_state(|| file_name(&self.0));
        let pending = use_state(|| None::<(String, String)>);
        let alert_shown = use_state(|| false);
        let (refused, refused_shown) = (use_state(String::new), use_state(|| false));
        let preferences = use_defaults::<Preferences>(ID);
        let rename_to = move |typed: String| {
            let (mut current, mut name_text) = (current, name_text);
            let from = current.peek().clone();
            let to = from.with_file_name(&typed);
            let renamed = match to == from {
                true => Ok(()),
                false => ops::rename_item(&from, &to),
            };
            match renamed {
                Ok(()) => {
                    // Finder's Undo renames it back, from any window (RN2).
                    if to != from {
                        window::record(Step {
                            action: "rename",
                            name: platform::display_name(&to),
                            count: 1,
                            changes: vec![Change::Moved(from, to.clone())],
                        });
                    }
                    current.set(to)
                }
                Err(error) => {
                    name_text.set(file_name(&from));
                    let (mut refused, mut refused_shown) = (refused, refused_shown);
                    refused.set(error.to_string());
                    refused_shown.set(true);
                }
            }
        };
        // Return renames, with Finder's alert when the extension changes and the setting asks for it.
        let submit = move |typed: String| {
            let from = current.peek().clone();
            let (old, is_dir) = (file_name(&from), from.is_dir());
            let old_extension = ops::split_extension(&old, is_dir).1.to_owned();
            let new_extension = ops::split_extension(&typed, is_dir).1.to_owned();
            if typed == old {
                return;
            }
            if typed.is_empty() || ops::refusal(&typed).is_some() {
                let mut name_text = name_text;
                return name_text.set(old);
            }
            match !old_extension.eq_ignore_ascii_case(&new_extension)
                && preferences.peek().warn_before_changing_extension
            {
                true => {
                    let (mut pending, mut alert_shown) = (pending, alert_shown);
                    pending.set(Some((typed, old_extension)));
                    alert_shown.set(true);
                }
                false => rename_to(typed),
            }
        };
        // More Info: Spotlight and the date's words answer on the UI thread (a worker formatting the date never
        // reported back); only a picture's header is read off it.
        let last_opened = use_hook({
            let path = path.clone();
            move || platform::last_opened(&path).map(format::date_absolute)
        });
        let more = use_published(None, {
            let path = path.clone();
            move |publisher| {
                std::thread::spawn(move || publisher.send(Some(quick_look::pixel_size(&path))));
            }
        });
        // Open with: the default app, then the others by name, as Finder's pop-up (get-info.md).
        let apps_revision = use_state(|| 0u32);
        let apps = use_memo(move || {
            let _ = apps_revision.read();
            let path = current.read().clone();
            let mut apps = match path.is_dir() {
                true => Vec::new(),
                false => platform::open_with_apps(&path),
            };
            apps.sort_by(|a, b| {
                (b.is_default.cmp(&a.is_default))
                    .then_with(|| folder::natural_order(&a.name, &b.name))
            });
            apps
        });
        let chosen_app = use_state(|| 0usize);
        let change_all_shown = use_state(|| false);
        // «Otro…», after the apps, opens the app chooser; the pop-up goes back to the default.
        let chooser = WindowControls::get();
        use_side_effect(move || {
            let index = *chosen_app.read();
            if index > 0 && index == apps.peek().len() {
                let mut chosen_app = chosen_app;
                chosen_app.set(0);
                spawn(platform::open_with_other(
                    current.peek().clone(),
                    chooser.clone(),
                ));
            }
        });
        let metadata = fs::symlink_metadata(&path).ok();
        let is_dir = metadata.as_ref().is_some_and(|metadata| metadata.is_dir());
        // Open with is for documents: Finder leaves it out for a folder and an app.
        let document = !is_dir && !platform::is_package(&path);
        let date = |time: Option<std::time::SystemTime>| {
            time.map_or_else(|| tr!("no-size").to_owned(), format::date_absolute)
        };
        let created = date(
            metadata
                .as_ref()
                .and_then(|metadata| metadata.created().ok()),
        );
        let modified_at = metadata
            .as_ref()
            .and_then(|metadata| metadata.modified().ok());
        let (header_size, size) = match *measured.read() {
            Some((bytes, disk, count)) => {
                let exact = format!("{} bytes", grouped(bytes));
                let disk = format::byte_count(disk);
                (
                    format::byte_count(bytes),
                    match is_dir {
                        true => tr!(
                            "info-on-disk-items",
                            size = exact,
                            disk = disk,
                            count = count
                        ),
                        false => tr!("info-on-disk", size = exact, disk = disk),
                    },
                )
            }
            None => (String::new(), tr!("no-size").to_owned()),
        };
        let place = path.parent().map(place).unwrap_or_default();
        // chmod(2) follows a link, so Sharing shows and changes what the link points to, never the link's own 0777.
        let (mode, owner, group) = fs::metadata(&path).map_or((0, 0, 0), |metadata| {
            (metadata.mode(), metadata.uid(), metadata.gid())
        });
        // SAFETY: getuid has no preconditions and cannot fail.
        let user = unsafe { libc::getuid() };
        // The lock opens without asking on an item the user owns, as Finder's (docs/finder-behavior/get-info.md).
        // shortcut: another owner's item stays locked; upgrade with polkit (pkexec) for chmod and chown.
        let unlocked = use_state(|| false);
        let chosen = [6, 3, 0].map(|shift| {
            use_state(move || {
                PRIVILEGES
                    .iter()
                    .position(|listed| *listed == privilege(mode, shift))
                    .unwrap_or(0)
            })
        });
        use_side_effect(move || {
            let wanted = chosen.map(|state| *state.read());
            let path = current.peek().clone();
            let Ok(metadata) = fs::metadata(&path) else {
                return;
            };
            let old = metadata.mode() & 0o7777;
            let new = [6, 3, 0]
                .into_iter()
                .zip(wanted)
                .fold(old, |mode, (shift, index)| {
                    with_privilege(mode, shift, PRIVILEGES[index])
                });
            if new != old {
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(new));
            }
        });
        let owner_name = user_name(owner).unwrap_or_else(|| owner.to_string());
        let accounts = [
            match owner == user {
                true => tr!("account-me", name = owner_name),
                false => owner_name,
            },
            group_name(group).unwrap_or_else(|| group.to_string()),
            tr!("account-everyone").to_owned(),
        ];
        let summary = access_summary(privilege(
            mode,
            own_shift(owner, group, user, &own_groups()),
        ));
        let icon = match icons::icon(&path, 32.0) {
            Some(png) => Image::data(png).size(32.0).into_element(),
            None => Image::system(match is_dir {
                true => Symbol::Folder,
                false => Symbol::Document,
            })
            .size(32.0)
            .into_element(),
        };
        let header = HStack::new()
            .width(Size::fill())
            .padding(HEADER_PADDING)
            .spacing(0.0)
            .child(
                rect()
                    .width(Size::px(44.0))
                    .height(Size::px(44.0))
                    .center()
                    .corner_radius(6.0)
                    .maybe(icon_chosen, |icon| {
                        icon.background_style(ShapeStyle::Role(Role::SystemFill))
                    })
                    .on_press(move |_| icon_selected.set(true))
                    .child(icon),
            )
            .child(
                VStack::new()
                    .width(Size::flex(1.0))
                    .spacing(2.0)
                    .cross_align(Alignment::Start)
                    .child(
                        HStack::new()
                            .width(Size::fill())
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .child(Text::new(name.clone()).font(HEADLINE).line_limit(1)),
                            )
                            .child(Text::new(header_size).font(BODY)),
                    )
                    .child(
                        Text::new(format!(
                            "{} {}",
                            tr!("info-modified"),
                            modified_at.map(format::date_modified).unwrap_or_default()
                        ))
                        .font(SUBHEADLINE)
                        .foreground_style(ShapeStyle::Role(Role::SecondaryLabel)),
                    ),
            );
        // Finder's checkboxes sit under the rows, their names on the values' column (get-info.md "General").
        let general = VStack::new()
            .spacing(0.0)
            .padding(GENERAL_PADDING)
            .cross_align(Alignment::Start)
            .child(row(tr!("info-kind"), platform::kind(&path, is_dir)))
            .child(row(tr!("info-size"), size))
            .child(row(tr!("info-where"), place))
            .child(row(tr!("info-created"), created))
            .child(row(tr!("info-modified"), date(modified_at)))
            .child(
                VStack::new()
                    .spacing(CHECKBOX_GAP)
                    .padding(Gaps::new(CHECKBOXES_TOP, 0.0, 0.0, CHECKBOX_INSET))
                    .maybe_child(document.then(|| {
                        Checkbox::new(tr!("info-stationery"), stationery)
                            .size(ControlSize::Small)
                            .disabled(!can_stationery)
                    }))
                    .child(
                        Checkbox::new(tr!("info-locked"), locked)
                            .size(ControlSize::Small)
                            .disabled(!can_lock),
                    ),
            );
        // The window fits its open sections, as Finder's (get-info.md, "Window").
        // shortcut: a window taller than the screen runs past its bottom; upgrade once BK clamps a fitted window there.
        rect()
            .width(Size::px(WINDOW_WIDTH))
            .background_style(window::window_surface())
            .on_global_pointer_down(move |_| icon_selected.set_if_modified(false))
            .on_global_key_down(move |event: Event<KeyboardEventData>| {
                let deleting = matches!(
                    event.key,
                    Key::Named(NamedKey::Backspace | NamedKey::Delete)
                );
                // Tab moves on to a field, whose keys are its own.
                if event.key == Key::Named(NamedKey::Tab) {
                    icon_selected.set_if_modified(false);
                }
                let path = current.peek().clone();
                if deleting && *icon_selected.peek() && platform::has_custom_icon(&path) {
                    set_image(&path, None);
                }
            })
            .child(
                VStack::new()
                    .width(Size::fill())
                    .spacing(0.0)
                    .cross_align(Alignment::Start)
                    .child(header)
                    .child(tags_field(tag_text))
                    .child(Divider::new())
                    .child(section(tr!("info-general"), panes.general, general))
                    .child(Divider::new())
                    .child(section(
                        tr!("info-more-info"),
                        panes.more_info,
                        match *more.read() {
                            None => Text::new(tr!("info-fetching"))
                                .font(SUBHEADLINE)
                                .into_element(),
                            // Finder writes «--» (IN_B4) where it knows nothing.
                            Some(None) if last_opened.is_none() => {
                                Text::new("--").font(SUBHEADLINE).into_element()
                            }
                            Some(size) => VStack::new()
                                .spacing(0.0)
                                .cross_align(Alignment::Start)
                                .maybe_child(last_opened.clone().map(|date| {
                                    row_in(MORE_INFO_LABEL_WIDTH, tr!("info-last-opened"), date)
                                }))
                                .maybe_child(size.map(|(width, height)| {
                                    row_in(
                                        MORE_INFO_LABEL_WIDTH,
                                        tr!("info-dimensions"),
                                        format!("{width} × {height}"),
                                    )
                                }))
                                .into_element(),
                        },
                    ))
                    .child(Divider::new())
                    .child(section(
                        tr!("info-name-extension"),
                        panes.name,
                        TextField::new(name_text, "")
                            .width(Size::fill())
                            .on_submit(Callback::new(submit)),
                    ))
                    .child(Divider::new())
                    .child(section(
                        tr!("info-comments"),
                        panes.comments,
                        TextField::new(comment, "").width(Size::fill()),
                    ))
                    .child(Divider::new())
                    .maybe_child(document.then(|| {
                        let listed = apps.read().clone();
                        let changed = listed
                            .get(*chosen_app.read())
                            .is_some_and(|app| !app.is_default);
                        let popup = listed
                            .iter()
                            .fold(
                                PopUpButton::new(tr!("info-open-with"), chosen_app)
                                    .width(Size::fill()),
                                |popup, app| {
                                    let label = match app.is_default {
                                        true => tr!("default-app", name = app.name.clone()),
                                        false => app.name.clone(),
                                    };
                                    let popup = match icons::icon(&app.path, APP_ICON) {
                                        Some(png) => popup.icon_item(label, MenuIcon::Image(png)),
                                        None => popup.item(label),
                                    };
                                    match app.is_default {
                                        true => popup.separator(),
                                        false => popup,
                                    }
                                },
                            )
                            .separator()
                            .item(tr!("open-with-other"));
                        section(
                            tr!("info-open-with"),
                            panes.open_with,
                            VStack::new()
                                .width(Size::fill())
                                .spacing(6.0)
                                .child(popup)
                                .child(Text::new(tr!("info-open-with-hint")).font(SUBHEADLINE))
                                .child(
                                    Button::new(tr!("info-change-all"))
                                        .disabled(!changed)
                                        .on_press(move |_| {
                                            let mut change_all_shown = change_all_shown;
                                            change_all_shown.set(true);
                                        }),
                                ),
                        )
                        .into_element()
                    }))
                    .maybe_child(document.then(|| Divider::new().into_element()))
                    .child(section(
                        tr!("info-preview"),
                        panes.preview,
                        preview(&path, previewed.read().clone()),
                    ))
                    .child(Divider::new())
                    .child(section(
                        tr!("info-sharing"),
                        panes.sharing,
                        VStack::new()
                            .width(Size::fill())
                            .cross_align(Alignment::Start)
                            .child(Text::new(summary).font(SUBHEADLINE))
                            .child(VStack::new().width(Size::fill()).spacing(6.0).children(
                                accounts.into_iter().zip(chosen).zip(ACCOUNT_SYMBOLS).map(
                                    |((label, state), symbol)| {
                                        let popup = PRIVILEGES
                                            .iter()
                                            .fold(
                                                PopUpButton::new(label.clone(), state),
                                                |popup, listed| popup.item(privilege_name(*listed)),
                                            )
                                            .disabled(!*unlocked.read());
                                        HStack::new()
                                            .width(Size::fill())
                                            .spacing(8.0)
                                            .cross_align(Alignment::Center)
                                            .child(
                                                HStack::new()
                                                    .width(Size::px(110.0))
                                                    .spacing(4.0)
                                                    .cross_align(Alignment::Center)
                                                    .child(Image::system(symbol).size(14.0))
                                                    .child(
                                                        Text::new(label)
                                                            .font(SUBHEADLINE)
                                                            .line_limit(1),
                                                    ),
                                            )
                                            .child(popup)
                                            .into_element()
                                    },
                                ),
                            ))
                            .child(
                                IconButton::new(
                                    match *unlocked.read() {
                                        true => Symbol::LockOpen,
                                        false => Symbol::LockFill,
                                    },
                                    tr!("info-lock"),
                                )
                                .on_press(move |_| {
                                    if owner == user {
                                        let mut unlocked = unlocked;
                                        unlocked.toggle();
                                    }
                                }),
                            ),
                    )),
            )
            .alert(change_all_shown, move || {
                let app = apps.read().get(*chosen_app.read()).cloned();
                let name = app
                    .as_ref()
                    .map_or_else(String::new, |app| app.name.clone());
                let path = current.peek().clone();
                let kind = platform::kind(&path, false);
                Alert::new(
                    tr!("info-change-all-title", app = name),
                    tr!("info-change-all-hint", kind = kind),
                )
                .confirm(tr!("info-continue"), move |_| {
                    if let Some(app) = &app
                        && platform::set_default_app(&path, app).is_ok()
                    {
                        let (mut apps_revision, mut chosen_app) = (apps_revision, chosen_app);
                        *apps_revision.write() += 1;
                        chosen_app.set(0);
                    }
                })
                .cancel(tr!("cancel-button"), |_| {})
            })
            .alert(refused_shown, move || {
                window::warning(tr!("operation-failed"), refused.read().clone())
                    .confirm(tr!("ok"), |_| {})
                    .single_button()
            })
            .alert(alert_shown, move || {
                let (typed, old) = pending.read().clone().unwrap_or_default();
                let new = ops::split_extension(&typed, false).1.to_owned();
                let (title, apply, keep) = extension_question(&old, &new);
                let kept = format!("{typed}{old}");
                // Finder's default is Keep, on the right, and Use stands left of it (item-flows.md, "Invalid names").
                crate::window::warning(title, tr!("extension-change-hint"))
                    .confirm(keep, move |_| match old.is_empty() {
                        true => {
                            let mut name_text = name_text;
                            name_text.set(file_name(&current.peek()));
                        }
                        false => rename_to(kept.clone()),
                    })
                    .cancel(apply, move |_| rename_to(typed.clone()))
            })
    }
}

// Makes `after` the end of the last step when that step is this item's tags up to `before`.
fn extended(undo: &mut [Step], path: &Path, before: &[String], after: &[String]) -> bool {
    match undo.last_mut().map(|step| &mut step.changes[..]) {
        Some(
            [
                Change::Tagged {
                    path: kept,
                    after: end,
                    ..
                },
            ],
        ) if kept == path && end == before => {
            *end = after.to_vec();
            true
        }
        _ => false,
    }
}

const PNG: &[u8] = b"\x89PNG";

// A folder's image replaces its symbol or emoji, as Finder's Paste deletes `#S` without asking.
fn set_image(path: &Path, png: Option<&[u8]>) {
    if platform::set_custom_icon(path, png).is_ok() {
        if png.is_some() && path.is_dir() {
            let _ = platform::set_folder_adornment(path, None);
        }
        icons::restyle(&[path.to_path_buf()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_a_tag_letter_by_letter_is_one_undo_step() {
        let tags = |name: &str| vec![name.to_owned()];
        let tagged = |path: &str, after: &str| Change::Tagged {
            path: path.into(),
            before: Vec::new(),
            after: tags(after),
        };
        let mut undo = vec![Step {
            changes: vec![tagged("/f/a", "W")],
            ..Step::default()
        }];
        assert!(extended(
            &mut undo,
            Path::new("/f/a"),
            &tags("W"),
            &tags("Wo")
        ));
        assert_eq!(undo[0].changes, [tagged("/f/a", "Wo")]);
        assert!(!extended(
            &mut undo,
            Path::new("/f/a"),
            &tags("X"),
            &tags("Xo")
        ));
        assert!(!extended(
            &mut undo,
            Path::new("/f/b"),
            &tags("Wo"),
            &tags("Wor")
        ));
        assert!(!extended(&mut [], Path::new("/f/a"), &[], &tags("W")));
    }

    #[test]
    fn where_starts_at_the_startup_disk_for_a_folder_on_it() {
        assert_eq!(volume_root(Path::new("/")), Path::new("/"));
        assert_eq!(volume_root(Path::new("/no/such/folder")), Path::new("/"));
    }

    #[test]
    fn with_privilege_changes_read_and_write_and_keeps_execute() {
        assert_eq!(with_privilege(0o755, 6, Privilege::ReadOnly), 0o555);
        assert_eq!(with_privilege(0o644, 0, Privilege::NoAccess), 0o640);
        assert_eq!(with_privilege(0o600, 3, Privilege::ReadWrite), 0o660);
    }

    #[test]
    fn privilege_reads_the_read_and_write_bits_of_each_triplet() {
        assert_eq!(privilege(0o644, 6), Privilege::ReadWrite);
        assert_eq!(privilege(0o644, 3), Privilege::ReadOnly);
        assert_eq!(privilege(0o733, 0), Privilege::WriteOnly);
        assert_eq!(privilege(0o700, 0), Privilege::NoAccess);
    }

    #[test]
    fn own_shift_picks_owner_then_group_then_everyone() {
        assert_eq!(own_shift(501, 20, 501, &[20]), 6);
        assert_eq!(own_shift(0, 20, 501, &[20, 12]), 3);
        assert_eq!(own_shift(0, 0, 501, &[20]), 0);
    }

    #[test]
    fn grouped_puts_commas_between_thousands() {
        assert_eq!(grouped(5), "5");
        assert_eq!(grouped(27_660), "27,660");
        assert_eq!(grouped(1_536_000), "1,536,000");
    }

    #[test]
    fn measure_counts_the_folder_and_its_files_but_not_folder_bytes() {
        let dir = std::env::temp_dir().join(format!("fushi-info-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("inner")).unwrap();
        fs::write(dir.join("inner/a"), "ab").unwrap();
        let (bytes, _, count) = measure(&dir);
        assert_eq!((bytes, count), (2, 3));
        assert_eq!(measure(&dir.join("inner/a")).0, 2);
        fs::remove_dir_all(dir).unwrap();
    }
}

/// The value of a Get Summary Info window: one window for all the items, as Finder's ⌃⌘I.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary(pub Vec<PathBuf>);

#[derive(PartialEq)]
pub struct SummaryWindow(pub Vec<PathBuf>);

impl Component for SummaryWindow {
    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.0)
    }

    fn render(&self) -> impl IntoElement {
        let paths = self.0.clone();
        let panes = use_panes();
        let controls = WindowControls::get();
        use_hook(move || controls.set_title(tr!("info-title-several")));
        let closed = use_closed();
        let measured = use_published(None, {
            let paths = paths.clone();
            move |publisher| {
                std::thread::spawn(move || {
                    let sum = |measured: Vec<(u64, u64, u64)>| {
                        measured.into_iter().fold((0, 0, 0), |total, item| {
                            (total.0 + item.0, total.1 + item.1, total.2 + item.2)
                        })
                    };
                    // As for one item: the search service first when it covers every item, then the walk.
                    if let Some(quick) = quick_sizes(&paths) {
                        publisher.send(Some(sum(quick)));
                    }
                    let walked = paths.iter().map(|path| measure_until(path, &closed));
                    publisher.send(Some(sum(walked.collect())));
                });
            }
        });
        let metadata: Vec<fs::Metadata> = paths
            .iter()
            .filter_map(|path| fs::symlink_metadata(path).ok())
            .collect();
        let count = paths.len();
        let folders = metadata.iter().filter(|metadata| metadata.is_dir()).count();
        let kind = match folders {
            0 => tr!("documents-count", count = count),
            _ if folders == count => tr!("folders-count", count = count),
            _ => tr!("items-count", count = count),
        };
        let (header_size, size) = match *measured.read() {
            Some((bytes, disk, items)) => {
                let exact = format!("{} bytes", grouped(bytes));
                let disk = format::byte_count(disk);
                let size = match folders {
                    0 => tr!("info-on-disk", size = exact, disk = disk),
                    _ => tr!(
                        "info-on-disk-items",
                        size = exact,
                        disk = disk,
                        count = items
                    ),
                };
                (format::byte_count(bytes), size)
            }
            None => (String::new(), tr!("no-size").to_owned()),
        };
        let parents: Vec<&Path> = paths.iter().filter_map(|path| path.parent()).collect();
        let shared = parents
            .first()
            .filter(|first| parents.iter().all(|parent| parent == *first))
            .map(|parent| place(parent));
        let modified = span(
            metadata
                .iter()
                .filter_map(|metadata| metadata.modified().ok()),
        );
        let created = span(
            metadata
                .iter()
                .filter_map(|metadata| metadata.created().ok()),
        );
        let header =
            HStack::new()
                .width(Size::fill())
                .padding(HEADER_PADDING)
                .spacing(0.0)
                .child(
                    rect()
                        .width(Size::px(44.0))
                        .height(Size::px(44.0))
                        .center()
                        .child(Image::system(Symbol::Document).size(32.0)),
                )
                .child(
                    VStack::new()
                        .width(Size::flex(1.0))
                        .spacing(2.0)
                        .cross_align(Alignment::Start)
                        .child(
                            HStack::new()
                                .width(Size::fill())
                                .child(rect().width(Size::flex(1.0)).child(
                                    Text::new(tr!("items-count", count = count)).font(HEADLINE),
                                ))
                                .child(Text::new(header_size).font(BODY)),
                        )
                        .child(
                            Text::new(modified.clone())
                                .font(SUBHEADLINE)
                                .foreground_style(ShapeStyle::Role(Role::SecondaryLabel)),
                        ),
                );
        let general = VStack::new()
            .spacing(0.0)
            .padding(GENERAL_PADDING)
            .cross_align(Alignment::Start)
            .child(row(tr!("info-kind"), kind))
            .child(row(tr!("info-size"), size))
            .maybe_child(shared.map(|shared| row(tr!("info-where"), shared)))
            .child(row(tr!("info-created"), created))
            .child(row(tr!("info-modified"), modified));
        rect()
            .width(Size::px(WINDOW_WIDTH))
            .background_style(window::window_surface())
            .child(
                VStack::new()
                    .width(Size::fill())
                    .spacing(0.0)
                    .cross_align(Alignment::Start)
                    .child(header)
                    .child(Divider::new())
                    .child(section(tr!("info-general"), panes.general, general))
                    .child(Divider::new())
                    .child(section(
                        tr!("info-name-extension"),
                        panes.name,
                        Text::new(tr!("items-count", count = count)),
                    )),
            )
    }
}

pub const INSPECTOR_ID: &str = "inspector";

/// The value of the inspector: one Get Info window that follows the selection, as Finder's ⌥⌘I.
#[derive(Clone, PartialEq)]
pub struct Inspector;

// The inspector shows what the browser window whose selection changed last has selected.
thread_local! {
    static INSPECTED: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    static INSPECTOR: RefCell<Option<Publisher<Vec<PathBuf>>>> = const { RefCell::new(None) };
}

pub fn inspector_open() -> bool {
    INSPECTOR.with(|inspector| inspector.borrow().is_some())
}

/// Shows `items` in the inspector, or keeps them for when it opens; an empty list changes nothing.
pub fn inspect(items: Vec<PathBuf>) {
    if items.is_empty() {
        return;
    }
    INSPECTED.with(|inspected| *inspected.borrow_mut() = items.clone());
    INSPECTOR.with(|inspector| {
        if let Some(publisher) = inspector.borrow().as_ref() {
            publisher.send(items);
        }
    });
}

#[derive(PartialEq)]
pub struct InspectorWindow;

impl Component for InspectorWindow {
    fn render(&self) -> impl IntoElement {
        panels::use_panel(INSPECTOR_ID);
        let shown = INSPECTED.with(|inspected| inspected.borrow().clone());
        let items = use_published(shown, |publisher| {
            INSPECTOR.with(|inspector| *inspector.borrow_mut() = Some(publisher));
        });
        use_drop(|| INSPECTOR.with(|inspector| *inspector.borrow_mut() = None));
        let dismiss = use_dismiss_window();
        use_menu_enabled(SHOW_INSPECTOR.id, true);
        use_menu_label(SHOW_INSPECTOR.id, tr!("hide-inspector"));
        use_menu_action(move |id| {
            if id == SHOW_INSPECTOR.id {
                dismiss.dismiss();
            }
        });
        match items.read().as_slice() {
            [item] => InfoWindow(item.clone()).into_element(),
            several => SummaryWindow(several.to_vec()).into_element(),
        }
    }
}
