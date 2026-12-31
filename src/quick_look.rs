use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::SystemTime;

use bk::WindowGlass;
use bk::app::{COPY, OpenWindowAction, Publisher, use_dismiss_window, use_published, use_task};
use bk::buttons::MenuButton;
use bk::pasteboard::Pasteboard;
use bk::platform::{Timers, WindowControls};
use bk::prelude::*;
use bk::styles::Rgba;
use bk::traffic::WindowButton;
use bk::views::table::Visibility;
use torin::prelude::{Content, Gaps, Position};

use simple::text::Format;

use crate::folder::{self, Item};
use crate::localize::tr;
use crate::{format, icons, ops, platform, toolbar, window};

/// The window group of Finder's Quick Look panel.
pub const ID: &str = "quick-look";

// docs/finder-behavior/quick-look.md: the generic layout's 256 pt icon, the content inset, the text and
// generic panels' content, and how much of a text file the panel reads.
const ICON: f32 = 256.0;
const INSET: f32 = 5.0;
const TEXT: (f32, f32) = (806.0, 806.0);
const GENERIC: (f32, f32) = (584.0, 285.0);
// The generic layout's icon at (15, 10) in the content, its text 22 pt to the right and centered on it.
const GENERIC_PADDING: Gaps = Gaps::new(10.0, 0.0, 19.0, 15.0);
const GENERIC_GAP: f32 = 22.0;
// Finder's text sits 10 pt above the icon's middle.
const GENERIC_TEXT_RAISE: Gaps = Gaps::new(0.0, 0.0, 20.0, 0.0);
const TEXT_BYTES: u64 = 256 * 1024;
// Finder's Back/Forward capsule in a Quick Look bar (docs/finder-behavior/quick-look.md, "Title bar").
const ARROWS_WIDTH: f32 = 60.0;
// The close and full-screen buttons' gap, and the content's corner: the window's 20 pt less the inset (quick-look.md).
const BUTTON_GAP: f32 = 6.0;
const CONTENT_RADIUS: f32 = 15.0;
const PICTURE_MIN_WIDTH: f32 = 360.0;
// Finder's full-screen generic layout: a 512 pt icon an eighth of the screen from its left, the panel's lines 44 pt to its
// right in Dark's label inks over black (quick-look.md "Full screen").
const FULL_SCREEN_ICON: f32 = 512.0;
const FULL_SCREEN_INK: Rgba = Rgba::rgba8(255, 255, 255, 0.85);
const FULL_SCREEN_SECONDARY_INK: Rgba = Rgba::rgba8(255, 255, 255, 0.55);
// Finder draws a CSV file as an HTML table: a white sheet, 1 px #dddddd cell borders, 5 px padding (quick-look.md "Kinds").
const SHEET: Rgba = Rgba::rgb8(255, 255, 255);
const SHEET_INK: Rgba = Rgba::rgb8(0, 0, 0);
const CELL_BORDER: Rgba = Rgba::rgb8(0xdd, 0xdd, 0xdd);
const CELL_PADDING: f32 = 5.0;
// shortcut: the panel sizes a table from an average glyph width, not its laid-out width; measure it if wide tables misfit.
const CELL_GLYPH: f32 = 6.5;
const TABLE_MIN: (f32, f32) = (360.0, 180.0);
// shortcut: a table shows its first 10,000 cells, 100 columns at most, as each is an element built on every draw; draw
// only the rows in view once someone reads longer ones here.
const TABLE_CELLS: usize = 10_000;
const TABLE_COLUMNS: usize = 100;
// shortcut: a picture stops at 1024 pt and a thumbnail shows in an 800 pt square, where Finder fits the screen;
// upgrade once BK reports the screen's visible frame.
const PICTURE_MAX: f32 = 1024.0;
const THUMBNAIL: f32 = 800.0;
// The thumbnail spec's xx-large flavor.
const THUMBNAIL_PIXELS: u32 = 1024;
// shortcut: a movie without a thumbnail opens at 16:9; read its size from the first frame if one misfits.
const MOVIE: (u32, u32) = (800, 450);
// shortcut: the slideshow's pace was not measured in Finder (quick-look.md leaves full screen unentered).
const SLIDE_EVERY: std::time::Duration = std::time::Duration::from_secs(3);
// Finder's full-screen controls: 72 pt over the screen's foot, gone 1–2 s after the pointer stops (quick-look.md "Full screen").
const HUD_BOTTOM: f32 = 72.0;
const HUD_HIDES_AFTER: std::time::Duration = std::time::Duration::from_millis(1500);

/// The value Fushi's Quick Look window opens with: one panel serves every window, as Finder's.
#[derive(Clone, PartialEq)]
pub struct QuickLook;

// The panel shows the selection of the window that opened it, and sends that window its arrow keys.
thread_local! {
    static SHOWN: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    static PANEL: RefCell<Option<Publisher<Vec<PathBuf>>>> = const { RefCell::new(None) };
    static OWNER: Cell<Option<u64>> = const { Cell::new(None) };
    static WINDOWS: RefCell<HashMap<u64, Publisher<(u64, isize)>>> = RefCell::new(HashMap::new());
    static NEXT_WINDOW: Cell<u64> = const { Cell::new(0) };
    static FULL_SCREEN: Cell<bool> = const { Cell::new(false) };
    static SLIDESHOW: Cell<bool> = const { Cell::new(false) };
    static PLAY: RefCell<Option<Publisher<u64>>> = const { RefCell::new(None) };
}

/// A browser window's key for the panel, and the steps (serial, ±1) the panel's arrow keys ask for.
pub fn use_steps() -> (u64, State<(u64, isize)>) {
    let key = use_hook(|| {
        let key = NEXT_WINDOW.get();
        NEXT_WINDOW.set(key + 1);
        key
    });
    let steps = use_published((0, 0), move |publisher| {
        WINDOWS.with(|windows| windows.borrow_mut().insert(key, publisher));
    });
    use_drop(move || {
        WINDOWS.with(|windows| windows.borrow_mut().remove(&key));
    });
    (key, steps)
}

pub fn is_open() -> bool {
    PANEL.with(|panel| panel.borrow().is_some())
}

/// Opens the panel on `items` for the window `owner`, or shows them if it is open.
pub fn show(open_window: &OpenWindowAction, owner: u64, items: Vec<PathBuf>) {
    OWNER.set(Some(owner));
    SHOWN.with(|shown| *shown.borrow_mut() = items.clone());
    let sent = PANEL.with(|panel| {
        panel
            .borrow()
            .as_ref()
            .map(|publisher| publisher.send(items))
            .is_some()
    });
    if !sent {
        open_window.open_value(QuickLook);
    }
}

/// Finder's slideshow (⌥⌘Y): the panel opens on `items` in full screen and plays them from the first.
pub fn slideshow(open_window: &OpenWindowAction, owner: u64, items: Vec<PathBuf>) {
    SLIDESHOW.set(true);
    full_screen(open_window, owner, items);
}

/// Finder's ⌥Space: the panel opens on `items` in full screen.
pub fn full_screen(open_window: &OpenWindowAction, owner: u64, items: Vec<PathBuf>) {
    FULL_SCREEN.set(true);
    PLAY.with(|play| {
        if let Some(publisher) = play.borrow().as_ref() {
            thread_local!(static SERIAL: Cell<u64> = const { Cell::new(0) });
            publisher.send(SERIAL.with(|serial| serial.replace(serial.get() + 1) + 1));
        }
    });
    show(open_window, owner, items);
}

/// Follows the selection of `owner` while the panel is open for it.
pub fn follow(owner: u64, items: Vec<PathBuf>) {
    if is_open() && OWNER.get() == Some(owner) && !items.is_empty() {
        SHOWN.with(|shown| *shown.borrow_mut() = items.clone());
        PANEL.with(|panel| {
            if let Some(publisher) = panel.borrow().as_ref() {
                publisher.send(items);
            }
        });
    }
}

fn step(by: isize) {
    let Some(owner) = OWNER.get() else {
        return;
    };
    WINDOWS.with(|windows| {
        if let Some(publisher) = windows.borrow().get(&owner) {
            thread_local!(static SERIAL: Cell<u64> = const { Cell::new(0) });
            let serial = SERIAL.with(|serial| {
                serial.set(serial.get() + 1);
                serial.get()
            });
            publisher.send((serial, by));
        }
    });
}

#[derive(PartialEq)]
pub struct QuickLookPanel;

impl Component for QuickLookPanel {
    fn render(&self) -> impl IntoElement {
        let shown = SHOWN.with(|shown| shown.borrow().clone());
        let items = use_published(shown, |publisher| {
            PANEL.with(|panel| *panel.borrow_mut() = Some(publisher));
        });
        let play = use_published(0u64, |publisher| {
            PLAY.with(|play| *play.borrow_mut() = Some(publisher));
        });
        use_drop(|| {
            PANEL.with(|panel| *panel.borrow_mut() = None);
            PLAY.with(|play| *play.borrow_mut() = None);
        });
        let dismiss = use_dismiss_window();
        // QuickLook's thumbnails arrive off the UI thread, and a rotated picture restyles its icon.
        let (arrived, restyled) = icons::use_icon_arrivals();
        let _ = (arrived.read(), restyled.read());
        // Holding Option turns Finder's Rotate Left into Rotate Right.
        let mut option_held = use_state(|| false);
        // Finder previews the item selected last first (Apple's Mac User Guide, Quick Look); with several, the
        // arrows and Back/Forward step through them, and the index sheet shows them all.
        let (at, sheet, zoom) = (
            use_state(|| usize::MAX),
            use_state(|| false),
            use_state(|| 1.0f32),
        );
        use_side_effect(move || {
            let _ = items.read();
            let (mut at, mut sheet) = (at, sheet);
            at.set(usize::MAX);
            sheet.set(false);
        });
        let count = items.read().len();
        let index = (*at.read()).min(count.saturating_sub(1));
        use_side_effect(move || {
            let _ = at.read();
            let mut zoom = zoom;
            zoom.set(1.0);
        });
        let playing = use_state(|| false);
        let fullscreen = WindowControls::get();
        use_side_effect(move || {
            let _ = play.read();
            if FULL_SCREEN.replace(false) {
                if SLIDESHOW.replace(false) {
                    let (mut at, mut playing) = (at, playing);
                    at.set(0);
                    playing.set(true);
                }
                if !fullscreen.status.peek().fullscreen {
                    fullscreen.toggle_fullscreen();
                }
            }
        });
        let hud_shown = use_state(|| true);
        let hud_serial = use_hook(|| Rc::new(Cell::new(0u64)));
        // A hide still pending when the panel closes would write `hud_shown` after it is dropped, which panics.
        use_drop({
            let serial = hud_serial.clone();
            move || serial.set(serial.get() + 1)
        });
        let reveal_hud = {
            let (timers, serial) = (Timers::get(), hud_serial.clone());
            move || {
                let mut hud = hud_shown;
                hud.set_if_modified(true);
                let shown = serial.get() + 1;
                serial.set(shown);
                let serial = serial.clone();
                timers.after(HUD_HIDES_AFTER, move || {
                    if serial.get() == shown {
                        let mut hud_shown = hud_shown;
                        hud_shown.set(false);
                    }
                });
            }
        };
        let ticker = use_hook(move || {
            Timers::get().every(SLIDE_EVERY, move || {
                if !*playing.peek() {
                    return;
                }
                let (mut at, mut playing) = (at, playing);
                let count = items.peek().len();
                let next = (*at.peek()).min(count.saturating_sub(1)) + 1;
                match next {
                    next if next < count => at.set(next),
                    _ => playing.set(false),
                }
            })
        });
        use_drop(move || ticker.invalidate());
        let shown = items.read().get(index).cloned();
        // A file on a share is read off the UI thread: a large picture is seconds away.
        let far = use_task(
            shown.clone().filter(|path| platform::on_share(path)),
            None,
            |path| {
                let item = folder::item(&path?)?;
                let head = head_of(&item);
                Some((item, head))
            },
        );
        let read = move |path: &Path| match platform::on_share(path) {
            true => far.read().clone().filter(|(item, _)| item.path == *path),
            false => folder::item(path).map(|item| (item, None)),
        };
        let item = shown.as_deref().and_then(read).map(|(item, _)| item);
        // Read once per item, not on every zoom step or slideshow tick.
        let shown = use_memo(move || {
            // A rotated picture is another file.
            restyled.read();
            let items = items.read();
            let index = (*at.read()).min(items.len().saturating_sub(1));
            items
                .get(index)
                .and_then(|path| read(path))
                .map(|(item, head)| {
                    let head = match platform::on_share(&item.path) {
                        true => head,
                        false => head_of(&item),
                    };
                    Rc::new(preview_of(&item, head))
                })
                .inspect(|shown| {
                    // A thumbnail asked for arrives later: the preview is worked out again then.
                    if let Preview::Generic | Preview::Movie(_, None) | Preview::Pdf(_, None, _) =
                        **shown
                    {
                        arrived.read();
                    }
                })
        });
        // A HEIF picture shows its thumbnail first, then itself at full size, decoded in the sandbox off the UI thread.
        let full_size = use_hook(|| Rc::new(RefCell::new(None::<mpsc::Sender<PathBuf>>)));
        let decoded = use_published(None::<(PathBuf, Bytes, (u32, u32))>, {
            let full_size = full_size.clone();
            move |publisher| {
                let (asked, paths) = mpsc::channel::<PathBuf>();
                *full_size.borrow_mut() = Some(asked);
                std::thread::spawn(move || {
                    while let Ok(path) = paths.recv() {
                        // Stepping through several leaves only the last to decode.
                        let path = paths.try_iter().last().unwrap_or(path);
                        if let Some(png) = platform::full_picture(&path) {
                            let pixels = bk::symbol::pixel_size(&png);
                            publisher.send(pixels.map(|pixels| (path, png.into(), pixels)));
                        }
                    }
                });
            }
        });
        use_side_effect({
            let full_size = full_size.clone();
            move || {
                let items = items.read();
                let path = items.get((*at.read()).min(items.len().saturating_sub(1)));
                if let (Some(path), Some(asked)) = (path, full_size.borrow().as_ref()) {
                    let _ = asked.send(path.clone());
                }
            }
        });
        let shown = match (shown.read().clone(), &*decoded.read(), &item) {
            (Some(thumbnail), Some((path, png, pixels)), Some(item))
                if item.path == *path
                    && matches!(*thumbnail, Preview::Picture(..) | Preview::Generic) =>
            {
                Some(Rc::new(Preview::Picture(png.clone(), *pixels)))
            }
            (shown, ..) => shown,
        };
        let open_label = use_memo(move || {
            let items = items.read();
            items
                .get((*at.read()).min(items.len().saturating_sub(1)))
                .and_then(|path| open_label(path))
        });
        let go = move |by: isize| {
            let mut at = at;
            let next = index as isize + by;
            if count > 1 && (0..count as isize).contains(&next) {
                at.set(next as usize);
            }
        };
        // The panel opens at the size its preview wants and refits when that changes; the user may resize it between.
        let (space, bar_height) = (use_state(|| (0.0f32, 0.0f32)), use_state(|| 0.0f32));
        let area = {
            let (width, height) = *space.read();
            (width - 2.0 * INSET, height - INSET)
        };
        let (wanted, preview, titled) = match *sheet.read() {
            true => index_sheet(&items.read(), index, at, sheet),
            false => item.as_ref().zip(shown.as_ref()).map_or(
                ((0.0, 0.0), None, false),
                |(item, shown)| {
                    let (wanted, preview, titled) = preview(item, shown, zoom, area);
                    (wanted, Some(preview), titled)
                },
            ),
        };
        // Finder's 38 pt bar; the generic icon layout shows no title (quick-look.md "Title bar").
        let bar = Titlebar::new()
            .toolbar_style(WindowToolbarStyle::UnifiedCompact)
            .toolbar_background_visibility(Visibility::Hidden)
            .title(
                item.as_ref()
                    .filter(|_| titled)
                    .map_or_else(String::new, |item| item.display.clone()),
            );
        // Finder's panel has no traffic lights: close and full screen are grey circles; the index sheet drops full screen
        // (quick-look.md "Title bar").
        let in_sheet = *sheet.read();
        let bar = bar.toolbar(bar_item(
            ToolbarItemPlacement::Navigation,
            HStack::new()
                .spacing(BUTTON_GAP)
                .child(WindowButton::close())
                .maybe_child((!in_sheet).then(WindowButton::full_screen)),
        ));
        let play = move || {
            match *playing.read() {
                true => IconButton::new(Symbol::Pause, tr!("quick-look-pause")),
                false => IconButton::new(Symbol::Play, tr!("quick-look-play")),
            }
            .on_press(move |_| {
                let (mut at, mut playing) = (at, playing);
                // Play on the last item starts over from the first.
                if !*playing.peek() && index + 1 >= count {
                    at.set(0);
                }
                playing.toggle();
            })
        };
        // Back/Forward and the index sheet join the bar for several items.
        let bar = match count > 1 {
            true => bar
                .toolbar(bar_item(
                    ToolbarItemPlacement::Navigation,
                    ToolGroup::new()
                        .navigation()
                        .style(|style: ToolGroupStyle| ToolGroupStyle {
                            item_size: (
                                crate::toolbar::slot_width(&style, ARROWS_WIDTH, 2),
                                style.item_size.1,
                            ),
                            ..style
                        })
                        .children(arrows(index, count, *sheet.read(), go)),
                ))
                .toolbar(bar_item(
                    ToolbarItemPlacement::Navigation,
                    play().disabled(*sheet.read()),
                ))
                .toolbar(bar_item(
                    ToolbarItemPlacement::PrimaryAction,
                    IconButton::new(Symbol::SquareGrid, tr!("quick-look-index-sheet")).on_press(
                        move |_| {
                            let mut sheet = sheet;
                            sheet.toggle();
                        },
                    ),
                )),
            false => bar,
        };
        // In the index sheet Finder's bar keeps only Back/Forward and the sheet's button (quick-look.md).
        let item = item.filter(|_| !in_sheet);
        // Finder's Rotate Left turns the file itself, between the index sheet and Share.
        let rotatable = item
            .as_ref()
            .filter(|item| !item.is_dir && crate::rotate::rotatable(&item.path));
        let bar = match rotatable {
            Some(item) => {
                let (path, clockwise) = (item.path.clone(), *option_held.read());
                let (symbol, label) = match clockwise {
                    true => (Symbol::RotateRight, tr!("rotate-right")),
                    false => (Symbol::RotateLeft, tr!("rotate-left")),
                };
                bar.toolbar(bar_item(
                    ToolbarItemPlacement::PrimaryAction,
                    IconButton::new(symbol, label).on_press(move |_| {
                        // A large PNG takes seconds to turn.
                        let path = path.clone();
                        std::thread::spawn(move || rotate(path, clockwise));
                    }),
                ))
            }
            None => bar,
        };
        // Mail starts from an effect: the menu's callback may run outside the window's tasks.
        let sharing = use_state(|| None::<Vec<PathBuf>>);
        use_side_effect(move || {
            if let Some(paths) = sharing.read().clone() {
                spawn(async move { bk::portal::compose_email(paths).await });
            }
        });
        // Finder's Share sits left of the open button, for every item (quick-look.md "Title bar").
        let bar = match &item {
            Some(item) => bar.toolbar(bar_item(
                ToolbarItemPlacement::PrimaryAction,
                share_button(item, sharing),
            )),
            None => bar,
        };
        let bar = match (open_label.read().clone(), &item) {
            (Some(label), Some(item)) => {
                let path = item.path.clone();
                bar.toolbar(bar_item(
                    ToolbarItemPlacement::PrimaryAction,
                    Button::new(label).on_press(move |_| platform::open(&path)),
                ))
            }
            _ => bar,
        };
        // Finder's full screen: black, the item as large as the screen fits it, and a capsule of controls that
        // shows while the pointer moves (quick-look.md "Full screen").
        let controls = WindowControls::get();
        let full_screen_shown = controls.status.read().fullscreen;
        let full = full_screen_shown && !in_sheet;
        let full_screen = item.as_ref().filter(|_| full).map(|item| {
            let screen = *Platform::get().current_window().root_size.read();
            let shown =
                full_screen_preview(item, shown.as_deref(), (screen.width, screen.height), zoom);
            let hud = rect()
                .position(Position::new_absolute().left(0.0).bottom(HUD_BOTTOM))
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .main_align(Alignment::Center)
                .child(
                    ToolGroup::new()
                        // The bar is gone, so the capsule steps through and plays several items.
                        .maybe(count > 1, |group| {
                            group
                                .children(arrows(index, count, false, go))
                                .child(play())
                        })
                        .child(share_button(item, sharing))
                        .child(
                            IconButton::new(Symbol::Contract, tr!("quick-look-exit-full-screen"))
                                .on_press(move |_| controls.toggle_fullscreen()),
                        )
                        .child(
                            IconButton::new(Symbol::XMarkCircle, tr!("quick-look-close")).on_press(
                                {
                                    let dismiss = dismiss.clone();
                                    move |_| dismiss.dismiss()
                                },
                            ),
                        ),
                );
            rect()
                .expanded()
                .center()
                .background(Color::BLACK)
                .on_global_pointer_move(move |_| reveal_hud())
                .child(shown)
                .maybe_child(hud_shown.read().then_some(hud))
        });
        let fitted = use_hook(|| Rc::new(Cell::new((0, 0))));
        let wanted = (
            wanted.0.ceil() as u32,
            (wanted.1 + *bar_height.read()).ceil() as u32,
        );
        if *bar_height.read() > 0.0
            && wanted.0 > 0
            && !full_screen_shown
            && fitted.replace(wanted) != wanted
        {
            WindowControls::get().set_content_size(wanted);
        }
        // Finder's panel is one material over what lies behind it, solid under Reduce Transparency.
        WindowGlass::new(
            VStack::new()
                .expanded()
                .a11y_focusable(true)
                .a11y_auto_focus(true)
                .on_global_key_down(move |event: Event<KeyboardEventData>| {
                    option_held.set_if_modified(
                        event.modifiers.contains(Modifiers::ALT)
                            || event.key == Key::Named(NamedKey::Alt),
                    )
                })
                .on_global_key_up(move |event: Event<KeyboardEventData>| {
                    option_held.set_if_modified(
                        event.modifiers.contains(Modifiers::ALT)
                            && event.key != Key::Named(NamedKey::Alt),
                    )
                })
                .on_key_down(move |event: Event<KeyboardEventData>| match &event.key {
                    Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowUp) if count > 1 => go(-1),
                    Key::Named(NamedKey::ArrowRight | NamedKey::ArrowDown) if count > 1 => go(1),
                    Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowUp) => step(-1),
                    Key::Named(NamedKey::ArrowRight | NamedKey::ArrowDown) => step(1),
                    // ⌘+ and ⌘− zoom a picture, as Finder's (the kit reads Command as Control).
                    Key::Character(typed)
                        if event.modifiers.contains(Modifiers::CONTROL)
                            && (typed == "+" || typed == "=") =>
                    {
                        let mut zoom = zoom;
                        let next = (*zoom.peek() * ZOOM_STEP).min(ZOOM_MAX);
                        zoom.set(next);
                    }
                    Key::Character(typed)
                        if event.modifiers.contains(Modifiers::CONTROL) && typed == "-" =>
                    {
                        let mut zoom = zoom;
                        let next = (*zoom.peek() / ZOOM_STEP).max(1.0);
                        zoom.set(next);
                    }
                    Key::Named(NamedKey::Escape) => dismiss.dismiss(),
                    Key::Character(typed) if typed == " " => dismiss.dismiss(),
                    _ => {}
                })
                .maybe(full_screen.is_none(), |stack| {
                    stack
                        .child(
                            rect()
                                .width(Size::fill())
                                .on_sized(move |event: Event<SizedEventData>| {
                                    let mut bar_height = bar_height;
                                    bar_height.set_if_modified(event.area.height());
                                })
                                .child(bar),
                        )
                        .maybe_child(preview.map(|preview| {
                            rect()
                                .expanded()
                                .on_sized(move |event: Event<SizedEventData>| {
                                    let mut space = space;
                                    space
                                        .set_if_modified((event.area.width(), event.area.height()));
                                })
                                .child(preview)
                        }))
                })
                .maybe_child(full_screen),
        )
    }
}

// Turns the picture shown, one undo step as the browser's Rotate.
fn rotate(path: PathBuf, clockwise: bool) {
    if let Err(error) = crate::rotate::rotate(&path, clockwise) {
        // shortcut: the panel has no alert to say it in; give it one as the browser's.
        return eprintln!("fushi: rotating a picture: {error}");
    }
    window::record_from_thread(ops::Step {
        action: match clockwise {
            true => "rotate-right",
            false => "rotate-left",
        },
        name: platform::display_name(&path),
        count: 1,
        changes: vec![ops::Change::Rotated {
            path: path.clone(),
            clockwise,
        }],
    });
    window::on_ui(move |_| icons::restyle(&[path]));
}

// Full screen: a picture fits the black screen, text and a table fill it as their panel views, the generic layout grows
// (quick-look.md "Full screen").
fn full_screen_preview(
    item: &Item,
    shown: Option<&Preview>,
    screen: (f32, f32),
    zoom: State<f32>,
) -> Element {
    match shown.unwrap_or(&Preview::Generic) {
        Preview::Picture(bytes, pixels) => {
            let (width, height) = fitted_size(*pixels, screen);
            Image::data(bytes.clone())
                .frame(width, height)
                .into_element()
        }
        Preview::Movie(path, poster) => movie(path, poster, screen),
        Preview::Pdf(path, poster, _) => pdf(path, poster, screen, zoom),
        Preview::Text(text) => text_view(text.clone()).into_element(),
        Preview::Table(rows) => table(rows).into_element(),
        Preview::Generic => HStack::new()
            .expanded()
            .main_align(Alignment::Start)
            .cross_align(Alignment::Center)
            .padding(Gaps::new(0.0, 0.0, 0.0, screen.0 / 8.0))
            .spacing(2.0 * GENERIC_GAP)
            .child(generic_icon(item, FULL_SCREEN_ICON))
            .child(generic_lines(
                item,
                ShapeStyle::Color(FULL_SCREEN_INK),
                ShapeStyle::Color(FULL_SCREEN_SECONDARY_INK),
            ))
            .into_element(),
    }
}

// Each movie mounts its own player, so a new item starts a new one.
fn movie(path: &Path, poster: &Option<Poster>, area: (f32, f32)) -> Element {
    rect()
        .expanded()
        .key(path.to_string_lossy().into_owned())
        .child(crate::movie::Movie {
            path: path.to_path_buf(),
            poster: poster.clone(),
            area,
        })
        .into_element()
}

// Each PDF mounts its own reader.
fn pdf(path: &Path, poster: &Option<Poster>, area: (f32, f32), zoom: State<f32>) -> Element {
    rect()
        .expanded()
        .key(path.to_string_lossy().into_owned())
        .child(crate::pdf_view::PdfView {
            path: path.to_path_buf(),
            poster: poster.clone(),
            area,
            zoom,
        })
        .into_element()
}

pub fn fitted_size(
    (pixels_wide, pixels_high): (u32, u32),
    (width, height): (f32, f32),
) -> (f32, f32) {
    let scale = (width / pixels_wide as f32)
        .min(height / pixels_high as f32)
        .max(0.0);
    (pixels_wide as f32 * scale, pixels_high as f32 * scale)
}

// Finder's Back and Forward through several items, in the bar and in full screen's capsule.
fn arrows(
    index: usize,
    count: usize,
    disabled: bool,
    go: impl Fn(isize) + Copy + 'static,
) -> [IconButton; 2] {
    [
        IconButton::new(Symbol::ChevronLeft, tr!("quick-look-back"))
            .disabled(disabled || index == 0)
            .on_press(move |_| go(-1)),
        IconButton::new(Symbol::ChevronRight, tr!("quick-look-forward"))
            .disabled(disabled || index + 1 >= count)
            .on_press(move |_| go(1)),
    ]
}

// Finder's Share: Mail through the Email portal and Copy, as the toolbar's (toolbar-buttons.md §4).
fn share_button(item: &Item, sharing: State<Option<Vec<PathBuf>>>) -> MenuButton {
    let paths = vec![item.path.clone()];
    MenuButton::system_image(
        tr!("share"),
        Symbol::SquareAndArrowUp,
        toolbar::share_items(std::slice::from_ref(item)),
    )
    .on_activate(Callback::new(move |id: String| {
        if id == toolbar::SHARE_MAIL {
            let mut sharing = sharing;
            sharing.set(Some(paths.clone()));
        } else if id == COPY.id {
            Pasteboard::general().copy(&paths);
        }
    }))
}

// Quick Look's bar draws its items without the toolbar's glass (quick-look.md "Title bar").
fn bar_item<V: IntoElement + 'static>(placement: ToolbarItemPlacement, view: V) -> ToolbarItem {
    ToolbarItem::new(placement, view).shared_background_visibility(Visibility::Hidden)
}

// Finder's open button: «Abrir con» the default app, «Abrir» an app itself, none for a folder.
fn open_label(path: &Path) -> Option<String> {
    if platform::is_package(path) {
        return Some(tr!(
            "quick-look-open-app",
            app = platform::display_name(path)
        ));
    }
    if folder::is_folder(path) {
        return None;
    }
    platform::open_with_apps(path)
        .into_iter()
        .find(|app| app.is_default)
        .map(|app| tr!("quick-look-open-with", app = app.name))
}

// What Quick Look draws of a file, by the kind its type picks (quick-look.md "Kinds").
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Picture,
    Movie,
    Pdf,
    Table,
    RichText,
    Text,
    Generic,
}

// Text types Finder shows with the generic layout: a launcher, as an app; YAML; HTML, which Fushi cannot render.
const GENERIC_TEXT: [&str; 4] = [
    "application/x-desktop",
    "application/yaml",
    "application/x-yaml",
    "text/html",
];

/// The kind of a file whose MIME type and ancestors, nearest first, are `types`: text is a `text/plain`, not valid UTF-8.
fn kind_of(types: &[String]) -> Kind {
    let is = |mime: &str| types.iter().any(|known| known == mime);
    if types.iter().any(|known| known.starts_with("image/")) {
        Kind::Picture
    } else if types.iter().any(|known| known.starts_with("video/")) {
        Kind::Movie
    } else if is("application/pdf") {
        Kind::Pdf
    } else if is("text/csv") {
        Kind::Table
    } else if GENERIC_TEXT.iter().any(|mime| is(mime)) {
        Kind::Generic
    } else if is("application/rtf") {
        Kind::RichText
    } else if is("text/plain") {
        Kind::Text
    } else {
        Kind::Generic
    }
}

/// A picture file's bytes and its pixel size, shown while the file's own view opens.
pub type Poster = (Bytes, (u32, u32));

#[derive(PartialEq)]
enum Preview {
    Picture(Bytes, (u32, u32)),
    Movie(PathBuf, Option<Poster>),
    // A PDF, with the page count its thumbnail found.
    Pdf(PathBuf, Option<Poster>, Option<u32>),
    Text(String),
    Table(Vec<Vec<String>>),
    Generic,
}

// A picture decodes at full size: past these a file of gigabytes, or a header of 40000×40000, would need gigabytes.
const PICTURE_BYTES: u64 = 64 << 20;
const PICTURE_PIXELS: u64 = 64 << 20;
// Skia reads the size from the header; a JPEG's EXIF and colour profile can push it past the first few KB.
const HEADER_BYTES: u64 = 256 << 10;

/// A picture file's bytes, when it is a regular file of at most `PICTURE_BYTES`.
pub fn picture_bytes(path: &Path) -> Option<Vec<u8>> {
    folder::head(path, PICTURE_BYTES + 1).filter(|bytes| bytes.len() as u64 <= PICTURE_BYTES)
}

/// Whether a picture of this pixel size decodes whole, within `PICTURE_PIXELS`.
pub fn decodes(&(wide, high): &(u32, u32)) -> bool {
    u64::from(wide) * u64::from(high) <= PICTURE_PIXELS
}

/// A picture's pixel size from its header.
pub fn pixel_size(path: &Path) -> Option<(u32, u32)> {
    bk::symbol::pixel_size(&folder::head(path, HEADER_BYTES)?)
}

// What `preview_of` draws from the file itself: a whole picture, or the start of a text.
fn head_of(item: &Item) -> Option<Vec<u8>> {
    if item.is_dir {
        return None;
    }
    match kind_of(&platform::content_types(&item.path)) {
        Kind::Picture => picture_bytes(&item.path),
        Kind::Table | Kind::RichText | Kind::Text => folder::head(&item.path, TEXT_BYTES),
        Kind::Movie | Kind::Pdf | Kind::Generic => None,
    }
}

// A picture Skia cannot decode, a larger one, or a kind Fushi cannot draw, falls back to the platform's thumbnail (a PDF's page), then to
// the generic layout.
fn preview_of(item: &Item, head: Option<Vec<u8>>) -> Preview {
    if item.is_dir {
        return Preview::Generic;
    }
    let picture = |bytes: Vec<u8>| {
        bk::symbol::pixel_size(&bytes)
            .filter(decodes)
            .map(|pixels| Preview::Picture(bytes.into(), pixels))
    };
    let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
    let shown = match kind_of(&platform::content_types(&item.path)) {
        Kind::Picture => head.and_then(picture),
        Kind::Movie if platform::SANDBOXED_PREVIEWS => {
            Some(Preview::Movie(item.path.clone(), poster(&item.path)))
        }
        Kind::Pdf if platform::SANDBOXED_PREVIEWS => Some(Preview::Pdf(
            item.path.clone(),
            poster(&item.path),
            platform::page_count(&item.path),
        )),
        Kind::Movie | Kind::Pdf => None,
        Kind::Table => head.map(|bytes| Preview::Table(table_rows(csv_rows(&text(bytes))))),
        Kind::RichText => head.map(|rtf| Preview::Text(simple::text::extract(Format::Rtf, &rtf))),
        Kind::Text => head.map(|bytes| Preview::Text(text(bytes))),
        Kind::Generic => None,
    };
    shown
        .or_else(|| platform::thumbnail(&item.path, THUMBNAIL_PIXELS).and_then(picture))
        .unwrap_or(Preview::Generic)
}

fn poster(path: &Path) -> Option<Poster> {
    let png = platform::thumbnail(path, THUMBNAIL_PIXELS)?;
    let pixels = bk::symbol::pixel_size(&png)?;
    Some((png.into(), pixels))
}

// The size the preview wants under the bar, the preview filling `area`, and whether the bar titles it: Finder's generic
// icon layout has no title.
fn preview(
    item: &Item,
    shown: &Preview,
    zoom_state: State<f32>,
    area: (f32, f32),
) -> ((f32, f32), Element, bool) {
    let zoom = *zoom_state.read();
    match shown {
        Preview::Picture(bytes, pixels) => {
            // The panel opens at one pixel a point, as Finder shows a picture, scaled down to fit; the picture fits the panel.
            let scale = (PICTURE_MAX / pixels.0.max(pixels.1) as f32).min(1.0);
            let (width, height) = (pixels.0 as f32 * scale, pixels.1 as f32 * scale);
            let (shown_width, shown_height) = fitted_size(*pixels, area);
            // Zoom grows the picture inside the panel, which keeps its size, and scrolls it.
            let (zoomed_width, zoomed_height) = (shown_width * zoom, shown_height * zoom);
            let zoomed = ScrollView::new().expanded().child(
                rect()
                    .width(Size::px(zoomed_width.max(area.0)))
                    .height(Size::px(zoomed_height.max(area.1)))
                    .center()
                    .child(Image::data(bytes.clone()).frame(zoomed_width, zoomed_height)),
            );
            titled(framed(zoomed, width.max(PICTURE_MIN_WIDTH), height))
        }
        Preview::Movie(path, poster) => {
            // A movie opens as a picture does, at one pixel a point, scaled down to fit.
            let pixels = poster.as_ref().map_or(MOVIE, |(_, pixels)| *pixels);
            let scale = (PICTURE_MAX / pixels.0.max(pixels.1) as f32).min(1.0);
            let wanted = (pixels.0 as f32 * scale, pixels.1 as f32 * scale);
            titled(framed(movie(path, poster, area), wanted.0, wanted.1))
        }
        Preview::Pdf(path, poster, pages) => {
            // Quick Look's pages are 1000 pt wide, with the thumbnails' column for several; without a thumbnail yet,
            // a Letter page's.
            // shortcut: a locked file, which has no thumbnail, opens at a page's size, not the lock's 510 × 505.
            let wanted = match poster {
                Some((_, (wide, high))) => {
                    let column = match pages.is_some_and(|pages| pages > 1) {
                        true => crate::pdf_view::COLUMN,
                        false => 0.0,
                    };
                    let height = crate::pdf_view::PAGE_WIDTH * *high as f32 / (*wide).max(1) as f32;
                    (
                        crate::pdf_view::PAGE_WIDTH + column,
                        height.min(PICTURE_MAX),
                    )
                }
                None => (crate::pdf_view::PAGE_WIDTH, PICTURE_MAX),
            };
            titled(framed(
                pdf(path, poster, area, zoom_state),
                wanted.0,
                wanted.1,
            ))
        }
        Preview::Text(text) => titled(framed(text_view(text.clone()), TEXT.0, TEXT.1)),
        Preview::Table(rows) => {
            let (width, height) = table_size(rows);
            titled(framed(table(rows), width, height))
        }
        Preview::Generic => {
            let (wanted, element) = framed(generic(item), GENERIC.0, GENERIC.1);
            (wanted, element, false)
        }
    }
}

// Finder's text view: Menlo 11 on 13 pt lines from the top left on the window's background, in the panel as in full
// screen.
fn text_view(text: String) -> impl IntoElement {
    rect()
        .expanded()
        .background_style(ShapeStyle::Role(Role::ContentBackground))
        .child(
            ScrollView::new().expanded().child(
                Text::new(text)
                    .font(Font {
                        size: 11,
                        line_height: 13,
                        line_pitch: 13,
                        ..MONO
                    })
                    .padding(SPACE_1),
            ),
        )
}

// shortcut: a table scrolls only down; a wider one is clipped at the right until BK's ScrollView scrolls both ways.
fn table(rows: &[Vec<String>]) -> impl IntoElement {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let column = |index: usize| {
        rect()
            .content(Content::fit())
            .children(rows.iter().map(|row| {
                rect()
                    .width(Size::fill_minimum())
                    .padding(CELL_PADDING)
                    .border(
                        Border::new()
                            .width(1.0)
                            .fill(color(CELL_BORDER))
                            .alignment(BorderAlignment::Center),
                    )
                    .child(
                        Text::new(row.get(index).cloned().unwrap_or_default())
                            .font(CAPTION_2)
                            .foreground_style(ShapeStyle::Color(SHEET_INK))
                            .line_limit(1),
                    )
                    .into_element()
            }))
            .into_element()
    };
    rect().expanded().background(color(SHEET)).child(
        ScrollView::new().expanded().child(
            rect()
                .padding(SPACE_2)
                .direction(Direction::Horizontal)
                .children((0..columns).map(column)),
        ),
    )
}

// The panel fits the table, never smaller than Finder's 360 × 180 pt for three rows.
fn table_size(rows: &[Vec<String>]) -> (f32, f32) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let cell = 2.0 * CELL_PADDING + 1.0;
    let width: f32 = (0..columns)
        .map(|index| {
            let glyphs = rows
                .iter()
                .filter_map(|row| row.get(index))
                .map(|value| value.chars().count())
                .max()
                .unwrap_or(0);
            glyphs as f32 * CELL_GLYPH + cell
        })
        .sum();
    let height = rows.len() as f32 * (CAPTION_2.line_height as f32 + cell);
    (
        (width + 2.0 * SPACE_2).clamp(TABLE_MIN.0, PICTURE_MAX),
        (height + 2.0 * SPACE_2).clamp(TABLE_MIN.1, PICTURE_MAX),
    )
}

/// RFC 4180 records: commas split fields; double quotes wrap commas, line breaks and doubled quotes.
fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field, mut quoted) = (Vec::new(), Vec::new(), String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(char) = chars.next() {
        match (char, quoted) {
            ('"', true) if chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            ('"', _) => quoted = !quoted,
            (',', false) => row.push(std::mem::take(&mut field)),
            ('\r', false) => {}
            ('\n', false) => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            (other, _) => field.push(other),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn table_rows(mut rows: Vec<Vec<String>>) -> Vec<Vec<String>> {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let columns = columns.clamp(1, TABLE_COLUMNS);
    rows.truncate(TABLE_CELLS / columns);
    rows.iter_mut().for_each(|row| row.truncate(columns));
    rows
}

fn titled((wanted, element): ((f32, f32), Element)) -> ((f32, f32), Element, bool) {
    (wanted, element, true)
}

// The content under the bar, filling it inside Finder's inset and rounded as the window, and the size it wants there:
// `width` × `height` points of content.
fn framed(content: impl IntoElement, width: f32, height: f32) -> ((f32, f32), Element) {
    let element = rect()
        .expanded()
        .padding(Gaps::new(0.0, INSET, INSET, INSET))
        .child(
            rect()
                .expanded()
                .corner_radius(CONTENT_RADIUS)
                .overflow(Overflow::Clip)
                .center()
                .child(content),
        )
        .into_element();
    ((width + 2.0 * INSET, height + INSET), element)
}

const ZOOM_STEP: f32 = 1.25;
pub const ZOOM_MAX: f32 = 8.0;
// docs/finder-behavior/quick-look.md "Several items": the index sheet's two columns of square previews.
const SHEET_COLUMNS: usize = 2;
const SHEET_CELL: f32 = 390.0;
const SHEET_RING: f32 = 3.0;

/// The index sheet: every item in two columns of square previews; a press shows that item.
fn index_sheet(
    items: &[PathBuf],
    current: usize,
    at: State<usize>,
    sheet: State<bool>,
) -> ((f32, f32), Option<Element>, bool) {
    let rows = items.chunks(SHEET_COLUMNS).enumerate().map(|(row, chunk)| {
        HStack::new()
            .spacing(SPACE_2)
            .children(chunk.iter().enumerate().map(|(column, path)| {
                let index = row * SHEET_COLUMNS + column;
                let picture = icons::icon(path, SHEET_CELL - 2.0 * SPACE_3)
                    .map_or_else(|| Image::system(Symbol::Document), Image::data)
                    .size(SHEET_CELL - 2.0 * SPACE_3);
                VStack::new()
                    .width(Size::px(SHEET_CELL))
                    .cross_align(Alignment::Center)
                    .spacing(SPACE_1)
                    .padding(SPACE_1)
                    .corner_radius(SPACE_2)
                    // Finder rings the item it showed last in the focus ring color.
                    .maybe(index == current, |cell| {
                        cell.border(
                            Border::new()
                                .width(SHEET_RING)
                                .fill(bk::prelude::color(bk::theme::resolved().focus_ring)),
                        )
                    })
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(platform::display_name(path))
                    .on_press(move |_| {
                        let (mut at, mut sheet) = (at, sheet);
                        at.set(index);
                        sheet.set(false);
                    })
                    .child(picture)
                    .child(Text::new(platform::display_name(path)).line_limit(1))
                    .into_element()
            }))
            .into_element()
    });
    let width = SHEET_COLUMNS as f32 * SHEET_CELL + SPACE_2;
    let (wanted, grid) = framed(
        ScrollView::new()
            .expanded()
            .child(VStack::new().spacing(SPACE_2).children(rows)),
        width,
        THUMBNAIL,
    );
    (wanted, Some(grid), true)
}

/// A file read as UTF-8 text, as far as `TEXT_BYTES`; `None` for anything else, and for a file on a share, which the UI
/// thread does not wait for.
pub fn text(path: &Path) -> Option<String> {
    text_head(path, TEXT_BYTES)
}

/// Whether `path` starts as text: its first page, for callers that ask on each render.
pub fn is_text(path: &Path) -> bool {
    text_head(path, 4096).is_some()
}

fn text_head(path: &Path, bytes: u64) -> Option<String> {
    if platform::on_share(path) {
        return None;
    }
    utf8_head(folder::head(path, bytes)?).filter(|text| !text.contains('\0'))
}

// The cut at `TEXT_BYTES` may fall inside a character: what comes before it is still the text.
fn utf8_head(bytes: Vec<u8>) -> Option<String> {
    match String::from_utf8(bytes) {
        Ok(text) => Some(text),
        Err(error) if error.utf8_error().error_len().is_none() => {
            let end = error.utf8_error().valid_up_to();
            let mut bytes = error.into_bytes();
            bytes.truncate(end);
            String::from_utf8(bytes).ok()
        }
        Err(_) => None,
    }
}

// docs/finder-behavior/quick-look.md, "Generic icon layout": the icon, then the name and gray lines.
fn generic(item: &Item) -> impl IntoElement {
    HStack::new()
        .expanded()
        .padding(GENERIC_PADDING)
        .spacing(GENERIC_GAP)
        .main_align(Alignment::Start)
        .child(generic_icon(item, ICON))
        .child(
            generic_lines(
                item,
                ShapeStyle::Role(Role::Label),
                ShapeStyle::Role(Role::SecondaryLabel),
            )
            .padding(GENERIC_TEXT_RAISE),
        )
}

fn generic_icon(item: &Item, size: f32) -> Image {
    match icons::icon(&item.path, size) {
        Some(png) => Image::data(png),
        None => Image::system(if item.is_dir {
            Symbol::Folder
        } else {
            Symbol::Document
        }),
    }
    .size(size)
}

// A folder's date changes with its entries, so the count is read once per change, not per render, and by name alone.
fn folder_count(item: &Item) -> usize {
    thread_local! {
        static COUNTED: RefCell<Option<(PathBuf, Option<SystemTime>, usize)>> = const { RefCell::new(None) };
    }
    COUNTED.with_borrow_mut(|counted| match counted {
        Some((path, modified, count)) if *path == item.path && *modified == item.modified => *count,
        _ => {
            let count = folder::names(&item.path, false).map_or(0, |names| names.len());
            *counted = Some((item.path.clone(), item.modified, count));
            count
        }
    })
}

// The name, the size (a folder's with its count) and the date: Finder 27.2 shows no kind line.
fn generic_lines(item: &Item, ink: ShapeStyle, secondary: ShapeStyle) -> VStack {
    let details = if item.is_dir {
        let count = folder_count(item);
        tr!(
            "quick-look-folder",
            size = format::byte_count(item.size),
            count = count
        )
    } else {
        format::byte_count(item.size)
    };
    VStack::new()
        .cross_align(Alignment::Start)
        .spacing(SPACE_1)
        .child(
            Text::new(item.display.clone())
                .font(Font {
                    weight: HEADLINE.weight,
                    ..TITLE
                })
                .foreground_style(ink),
        )
        .child(Text::new(details).foreground_style(secondary.clone()))
        .maybe_child(item.modified.map(|modified| {
            Text::new(tr!(
                "quick-look-modified",
                date = format::date_absolute_seconds(modified)
            ))
            .foreground_style(secondary)
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_past_the_pixel_cap_is_not_decoded() {
        assert!(decodes(&(8192, 8192)));
        assert!(!decodes(&(30_000, 30_000)));
    }

    #[test]
    fn text_cut_inside_a_character_keeps_what_comes_before() {
        let cut = "año".as_bytes()[..2].to_vec();
        assert_eq!(utf8_head(cut).as_deref(), Some("a"));
        assert_eq!(utf8_head(vec![b'a', 0xff, b'b']), None);
    }

    fn types(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn kind_follows_the_mime_type_as_finder_shows_it() {
        let text = ["text/plain", "application/octet-stream"];
        assert_eq!(
            kind_of(&types(&["text/markdown", text[0], text[1]])),
            Kind::Text
        );
        assert_eq!(
            kind_of(&types(&[
                "application/json",
                "application/javascript",
                text[0]
            ])),
            Kind::Text
        );
        assert_eq!(
            kind_of(&types(&["application/rtf", text[0]])),
            Kind::RichText
        );
        assert_eq!(kind_of(&types(&["text/csv", text[0]])), Kind::Table);
        assert_eq!(
            kind_of(&types(&["image/svg+xml", "application/xml", text[0]])),
            Kind::Picture
        );
        assert_eq!(
            kind_of(&types(&["application/x-desktop", text[0]])),
            Kind::Generic
        );
        assert_eq!(
            kind_of(&types(&["application/yaml", text[0]])),
            Kind::Generic
        );
        assert_eq!(kind_of(&types(&["text/html", text[0]])), Kind::Generic);
        assert_eq!(kind_of(&types(&["video/quicktime"])), Kind::Movie);
        assert_eq!(kind_of(&types(&["application/pdf"])), Kind::Pdf);
        assert_eq!(
            kind_of(&types(&["application/octet-stream"])),
            Kind::Generic
        );
        assert_eq!(kind_of(&[]), Kind::Generic);
    }

    #[test]
    fn csv_rows_follow_rfc_4180() {
        assert_eq!(
            csv_rows("a,b\r\n\"c,d\",\"say \"\"hi\"\"\"\n\"two\nlines\",\n"),
            vec![
                types(&["a", "b"]),
                types(&["c,d", "say \"hi\""]),
                types(&["two\nlines", ""]),
            ]
        );
        assert_eq!(csv_rows("last,row"), vec![types(&["last", "row"])]);
        let long = table_rows(csv_rows(&"a,b\n".repeat(60_000)));
        assert_eq!((long.len(), long[0].len()), (5_000, 2));
        let wide = table_rows(csv_rows(&",".repeat(250_000)));
        assert_eq!((wide.len(), wide[0].len()), (1, 100));
    }
}
