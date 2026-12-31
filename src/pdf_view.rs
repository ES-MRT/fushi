//! Quick Look's PDF reader (quick-look.md "PDF"): the pages scroll in a column with their thumbnails at the right, drawn
//! as 256-pixel tiles by BK's sandboxed reader (`simple::thumbnailing::reader`) at the zoom level the panel's zoom and
//! the screen's scale need, a lower level's tile scaled in while the sharp one renders. Dragging selects text, ⌘C
//! copies it, ⌘F finds; a locked file asks for its password first, as Quick Look does.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use bk::app::{Publisher, use_published};
use bk::gesture::{DragGesture, DragValue, MagnifyGesture, MagnifyValue};
use bk::password::PasswordField;
use bk::pasteboard::Pasteboard;
use bk::prelude::*;
use simple::pdf::{
    Rect, TILE_SIDE, TextLayout, TileCache, TileKey, level_scale, tile_count, zoom_level,
};
use simple::thumbnailing::reader::{Locked, Opened, Reader, Response};
use torin::prelude::{Gaps, Position};

use crate::localize::tr;
use crate::platform::lock;
use crate::quick_look::{Poster, ZOOM_MAX, fitted_size};

// docs/finder-behavior/quick-look.md "Size per item type": pages 1000 pt wide with a 120 pt column of thumbnails.
pub const PAGE_WIDTH: f32 = 1000.0;
pub const COLUMN: f32 = 132.0;
const THUMBNAIL: f32 = 100.0;
const PAGE_GAP: f32 = 12.0;
// The lowest level draws a whole Letter page in one tile: the thumbnails'.
const THUMBNAIL_LEVEL: i32 = simple::pdf::MIN_ZOOM_LEVEL;
// shortcut: 96 MB of tiles, about 380 of them; measure on long documents at full zoom before raising it.
const TILE_BUDGET: usize = 96 << 20;
// Pages above and below the window that render ahead of a scroll.
const AHEAD: f32 = 600.0;
// Quick Look's lock: its document icon and the password field (quick-look.md "PDF").
const LOCK_ICON: f32 = 96.0;
const PASSWORD_WIDTH: f32 = 240.0;
// Search hits in Preview's yellow, the current one stronger; the selection in the accent.
const HIT: Rgba = Rgba::rgba8(255, 230, 0, 0.45);
const CURRENT_HIT: Rgba = Rgba::rgba8(255, 200, 0, 0.8);
const SELECTION: Rgba = Rgba::rgba8(0, 122, 255, 0.3);

/// The PDF at `path`, in `area`, zoomed by the panel's `zoom`; `poster`, its first page, shows while it opens and
/// when the sandbox cannot serve it.
#[derive(PartialEq)]
pub struct PdfView {
    pub path: PathBuf,
    pub poster: Option<Poster>,
    pub area: (f32, f32),
    pub zoom: State<f32>,
}

#[derive(Clone, Default, PartialEq)]
enum Status {
    #[default]
    Opening,
    Ready(Vec<(f32, f32)>),
    // Asking for the password; true once one was wrong.
    Locked(bool),
    Failed,
}

// The reader, or the lock that waits for its password, shared with the threads that open and unlock it.
#[derive(Default)]
struct Slot {
    reader: Option<Reader>,
    locked: Option<Locked>,
}

// What the UI keeps of the served document.
struct Served {
    tiles: TileCache,
    asked: HashSet<TileKey>,
    texts: HashMap<usize, TextLayout>,
    asked_text: HashSet<usize>,
    shown: HashSet<usize>,
    // What Find last found, with its query and how many pages had their text.
    hits: (String, usize, Hits),
}

// Each a page and its characters.
type Hits = Rc<Vec<(usize, Range<usize>)>>;

impl Component for PdfView {
    fn render(&self) -> impl IntoElement {
        let slot = use_hook(|| Arc::new(Mutex::new(Slot::default())));
        // Each response bumps `arrived`, so the view redraws with it.
        let arrived = use_hook(|| Arc::new(AtomicU64::new(0)));
        // The publishers pass from their hooks to the threads that send on them.
        let wake = use_hook(|| Rc::new(RefCell::new(None::<Wake>)));
        let unlocker = use_hook(|| Rc::new(RefCell::new(None::<Arc<Publisher<Status>>>)));
        let revision = use_published(0u64, {
            let (wake, arrived) = (wake.clone(), arrived.clone());
            move |publisher| *wake.borrow_mut() = Some((Arc::new(publisher), arrived))
        });
        // bwrap dies with the thread that started it: the opening thread waits until the view drops its end.
        let (_alive, closed) = use_hook(|| {
            let (alive, closed) = std::sync::mpsc::channel::<()>();
            (Rc::new(alive), Rc::new(RefCell::new(Some(closed))))
        });
        let status = use_published(Status::Opening, {
            let (path, slot, closed) =
                (self.path.clone(), slot.clone(), closed.borrow_mut().take());
            let (wake, unlocker) = (wake.borrow().clone(), unlocker.clone());
            move |publisher| {
                let publisher = Arc::new(publisher);
                *unlocker.borrow_mut() = Some(publisher.clone());
                std::thread::spawn(move || {
                    let Ok(program) = std::env::current_exe() else {
                        return publisher.send(Status::Failed);
                    };
                    let opened = Reader::open(&program, &path, waker(wake));
                    publisher.send(settle(&slot, opened, false));
                    if let Some(closed) = closed {
                        let _ = closed.recv();
                    }
                    // The sandbox stops with this thread; the reader and the lock stop with it.
                    *lock(&slot) = Slot::default();
                });
            }
        });
        let unlocker = unlocker.borrow().clone();
        let _ = revision.read();
        let served = use_hook(|| {
            Rc::new(RefCell::new(Served {
                tiles: TileCache::new(TILE_BUDGET),
                asked: HashSet::new(),
                texts: HashMap::new(),
                asked_text: HashSet::new(),
                shown: HashSet::new(),
                hits: Default::default(),
            }))
        });
        let password = use_state(PasswordField::default);
        let selection = use_state(|| None::<(usize, usize, usize)>);
        let finding = use_state(|| false);
        let query = use_state(String::new);
        let current = use_state(|| 0usize);
        let scroll = use_state(|| (0.0f32, 0.0f32, 0.0f32));
        let sideways = use_state(|| 0.0f32);
        let column_scroll = use_state(|| (0.0f32, 0.0f32));
        let scroller = use_scroll_controller();
        let pinch = use_hook(|| Rc::new(Cell::new(None::<f32>)));
        // Where the pages lie in the scrolled column, for the drag that selects text.
        let geometry = use_hook(|| Rc::new(RefCell::new(None::<Geometry>)));
        // Gestures are hooks: both attach to the view in every state, so their order never changes.
        let zoom_state = self.zoom;
        let magnify = MagnifyGesture::new()
            .on_changed({
                let pinch = pinch.clone();
                move |value: MagnifyValue| {
                    let base = pinch.get().unwrap_or(*zoom_state.peek());
                    pinch.set(Some(base));
                    let mut zoom = zoom_state;
                    zoom.set((base * value.magnification).clamp(1.0, ZOOM_MAX));
                }
            })
            .on_ended({
                let pinch = pinch.clone();
                move |_: MagnifyValue| pinch.set(None)
            });
        let drag = DragGesture::new().on_changed({
            let (geometry, served) = (geometry.clone(), served.clone());
            move |value: DragValue| {
                let geometry = geometry.borrow();
                let Some(geometry) = geometry.as_ref() else {
                    return;
                };
                let offset = (*sideways.peek(), scroll.peek().0);
                let served = served.borrow();
                let start = geometry.character(value.start_location, offset, &served);
                let end = geometry.character(value.location, offset, &served);
                let mut selection = selection;
                selection.set(match (start, end) {
                    (Some((page, start)), Some((end_page, end))) if page == end_page => {
                        Some((page, start, end))
                    }
                    _ => None,
                });
            }
        });
        let status_now = status.read().clone();
        let body: Element = 'body: {
            let sizes = match status_now {
                Status::Ready(sizes) => sizes,
                Status::Locked(wrong) => {
                    break 'body locked_view(password, wrong, {
                        let slot = slot.clone();
                        move |typed: String| {
                            let (slot, unlocker) = (slot.clone(), unlocker.clone());
                            std::thread::spawn(move || {
                                let Some(locked) = lock(&slot).locked.take() else {
                                    return;
                                };
                                let opened = locked.unlock(&typed);
                                if let Some(unlocker) = unlocker {
                                    unlocker.send(settle(&slot, opened, true));
                                }
                            });
                        }
                    });
                }
                Status::Opening | Status::Failed => {
                    break 'body match &self.poster {
                        Some((png, pixels)) => {
                            let (width, height) = fitted_size(*pixels, self.area);
                            rect()
                                .expanded()
                                .center()
                                .child(Image::data(png.clone()).frame(width, height))
                                .into_element()
                        }
                        None => rect().expanded().into_element(),
                    };
                }
            };

            // Drain what the sandbox sent since the last draw.
            {
                let slot = lock(&slot);
                let mut served = served.borrow_mut();
                while let Some(response) = slot.reader.as_ref().and_then(Reader::try_recv) {
                    match response {
                        Response::Tile(key, tile) => {
                            served.asked.remove(&key);
                            served.tiles.insert(key, tile);
                        }
                        Response::Text(page, layout) => {
                            served.texts.insert(page, layout);
                        }
                        Response::Failed(_) | Response::Closed => {}
                    }
                }
            }

            let scale_factor = *Platform::get().current_window().scale_factor.read() as f32;
            let pages_wide = sizes.iter().map(|(width, _)| *width).fold(1.0f32, f32::max);
            let multipage = sizes.len() > 1;
            let view_width = (self.area.0 - if multipage { COLUMN } else { 0.0 }).max(1.0);
            // Points on screen per point of the page: the widest page fits the view, times the panel's zoom.
            let zoom = *self.zoom.read();
            let fit = (view_width - 2.0 * PAGE_GAP).max(1.0) / pages_wide;
            let scale = fit * zoom;
            let level = zoom_level(scale * scale_factor);
            let column_width = (pages_wide * scale + 2.0 * PAGE_GAP).max(view_width);
            let mut tops = Vec::with_capacity(sizes.len());
            let mut bottom = PAGE_GAP;
            for (_, height) in &sizes {
                tops.push(bottom);
                bottom += height * scale + PAGE_GAP;
            }
            let (scrolled, viewport, _) = *scroll.read();
            // Before the first scroll the view is the panel's height.
            let viewport = if viewport > 0.0 {
                viewport
            } else {
                self.area.1
            };
            let left = *sideways.read();
            let shown: Vec<usize> = (0..sizes.len())
                .filter(|&page| {
                    let (top, height) = (tops[page], sizes[page].1 * scale);
                    top + height >= scrolled - AHEAD && top <= scrolled + viewport + AHEAD
                })
                .collect();

            let (column_scrolled, column_height) = *column_scroll.read();
            let column_height = match column_height > 0.0 {
                true => column_height,
                false => self.area.1,
            };
            let thumbnail_height = THUMBNAIL * thumbnail_ratio(&sizes);
            let thumbnail_shown = |page: usize| {
                let top = page as f32 * (thumbnail_height + PAGE_GAP);
                top + thumbnail_height + THUMBNAIL >= column_scrolled
                    && top <= column_scrolled + column_height
            };

            // Ask for the tiles in view, and stop the pages that scrolled away.
            {
                let mut slot = lock(&slot);
                let mut served = served.borrow_mut();
                if let Some(reader) = slot.reader.as_mut() {
                    let gone: Vec<usize> = served
                        .shown
                        .iter()
                        .copied()
                        .filter(|page| !shown.contains(page))
                        .collect();
                    for page in gone {
                        reader.cancel(page);
                        served
                            .asked
                            .retain(|key| key.page != page || key.level == THUMBNAIL_LEVEL);
                        served.shown.remove(&page);
                    }
                    for &page in &shown {
                        served.shown.insert(page);
                        let points = TILE_SIDE as f32 / level_scale(level);
                        let (columns, rows) = tile_count(sizes[page], level);
                        let page_left = (column_width - sizes[page].0 * scale) / 2.0;
                        let side = points * scale;
                        for row in in_view(tops[page], side, rows, (scrolled, viewport)) {
                            for column in in_view(page_left, side, columns, (left, view_width)) {
                                let key = TileKey {
                                    page,
                                    level,
                                    column,
                                    row,
                                };
                                if served.tiles.get(&key).is_none() && served.asked.insert(key) {
                                    reader.request_tile(key);
                                }
                            }
                        }
                        if served.asked_text.insert(page) {
                            reader.request_text(page);
                        }
                    }
                    // Find reads every page's text.
                    if *finding.read() {
                        for page in 0..sizes.len() {
                            if served.asked_text.insert(page) {
                                reader.request_text(page);
                            }
                        }
                    }
                    // The thumbnails in view, after the pages.
                    for page in 0..sizes.len() {
                        if multipage && thumbnail_shown(page) {
                            let key = TileKey {
                                page,
                                level: THUMBNAIL_LEVEL,
                                column: 0,
                                row: 0,
                            };
                            if served.tiles.get(&key).is_none() && served.asked.insert(key) {
                                reader.request_tile(key);
                            }
                        }
                    }
                }
            }

            let hits: Hits = match *finding.read() {
                true => {
                    let mut served = served.borrow_mut();
                    let (query, read) = (query.read(), served.texts.len());
                    if (served.hits.0.as_str(), served.hits.1) != (query.as_str(), read) {
                        let found = (0..sizes.len())
                            .filter_map(|page| Some((page, served.texts.get(&page)?)))
                            .flat_map(|(page, layout)| {
                                layout
                                    .find(&query)
                                    .into_iter()
                                    .map(move |range| (page, range))
                            })
                            .collect();
                        served.hits = (query.clone(), read, Rc::new(found));
                    }
                    served.hits.2.clone()
                }
                false => Hits::default(),
            };
            let at = (*current.read()).min(hits.len().saturating_sub(1));

            let mut served_now = served.borrow_mut();
            let pages = shown.iter().map(|&page| {
                let (width, height) = (sizes[page].0 * scale, sizes[page].1 * scale);
                let page_left = (column_width - width) / 2.0;
                let mut drawn_keys = HashSet::new();
                let (columns, rows) = tile_count(sizes[page], level);
                let mut tiles = Vec::new();
                // One tile more on each side, as the view scrolls before it draws again.
                let side = TILE_SIDE as f32 / level_scale(level) * scale;
                let around = |(start, length): (f32, f32)| (start - side, length + 2.0 * side);
                let across = in_view(page_left, side, columns, around((left, view_width)));
                for row in in_view(tops[page], side, rows, around((scrolled, viewport))) {
                    for column in across.clone() {
                        let key = TileKey {
                            page,
                            level,
                            column,
                            row,
                        };
                        let (drawn, from) = match served_now.tiles.get(&key) {
                            Some(tile) => (tile, key),
                            None => match served_now.tiles.nearest_below(&key) {
                                Some((below, tile)) => (tile, below),
                                None => continue,
                            },
                        };
                        let side = TILE_SIDE as f32 / level_scale(from.level) * scale;
                        // A lower level's tile covers several sharp ones: it is drawn once.
                        if !drawn_keys.insert(from) {
                            continue;
                        }
                        tiles.push(
                            rect()
                                .position(
                                    Position::new_absolute()
                                        .left(from.column as f32 * side)
                                        .top(from.row as f32 * side),
                                )
                                .child(
                                    Image::rgba(drawn.width, drawn.height, drawn.rgba.clone())
                                        .frame(
                                            drawn.width as f32 / TILE_SIDE as f32 * side,
                                            drawn.height as f32 / TILE_SIDE as f32 * side,
                                        ),
                                )
                                .into_element(),
                        );
                    }
                }
                let layout = served_now.texts.get(&page);
                // Highlights paint in an overlay, which no scroll view clips: each is cut to the part in view.
                let (top_shown, left_shown) = (scrolled - tops[page], left - page_left);
                let marks = |rects: Vec<Rect>, color: Rgba| {
                    rects.into_iter().filter_map(move |mark| {
                        let x0 = (mark.min_x * scale).max(left_shown);
                        let x1 = (mark.max_x * scale).min(left_shown + view_width);
                        let y0 = (mark.min_y * scale).max(top_shown);
                        let y1 = (mark.max_y * scale).min(top_shown + viewport);
                        (x1 > x0 && y1 > y0).then(|| {
                            rect()
                                .position(Position::new_absolute().left(x0).top(y0))
                                .width(Size::px(x1 - x0))
                                .height(Size::px(y1 - y0))
                                .background(bk::theme::color(color))
                                .into_element()
                        })
                    })
                };
                let mut highlights: Vec<Element> = Vec::new();
                if let Some(layout) = layout {
                    for (index, (hit_page, range)) in hits.iter().enumerate() {
                        if *hit_page == page {
                            let color = if index == at { CURRENT_HIT } else { HIT };
                            highlights.extend(marks(layout.selection_bounds(range.clone()), color));
                        }
                    }
                    if let Some((selected, anchor, focus)) = *selection.read()
                        && selected == page
                    {
                        let range = anchor.min(focus)..anchor.max(focus) + 1;
                        highlights.extend(marks(layout.selection_bounds(range), SELECTION));
                    }
                }
                rect()
                    .position(Position::new_absolute().left(page_left).top(tops[page]))
                    .width(Size::px(width))
                    .height(Size::px(height))
                    .background(Color::WHITE)
                    .overflow(Overflow::Clip)
                    .child(
                        rect()
                            .position(Position::new_absolute())
                            .width(Size::px(width))
                            .height(Size::px(height))
                            .children(tiles),
                    )
                    // Over the tiles, which land in any order: in a relative layer a highlight shows only where a
                    // tile repaints after it.
                    .child(
                        rect()
                            .position(Position::new_absolute())
                            .width(Size::px(width))
                            .height(Size::px(height))
                            .layer(Layer::Overlay)
                            .children(highlights),
                    )
                    .into_element()
            });
            let pages: Vec<Element> = pages.collect();
            let column = rect()
                .width(Size::px(column_width))
                .height(Size::px(bottom))
                .children(pages);
            let content = ScrollView::new()
                .expanded()
                .controller(scroller)
                .on_scroll_geometry_change(move |geometry: ScrollGeometry| {
                    let mut scroll = scroll;
                    scroll.set_if_modified((
                        geometry.content_offset.1.abs(),
                        geometry.container_size.1,
                        geometry.content_size.1,
                    ));
                })
                .child(match zoom > 1.0 {
                    true => ScrollView::new()
                        .direction(Direction::Horizontal)
                        .width(Size::px(view_width))
                        .height(Size::px(bottom))
                        .on_scroll_geometry_change(move |geometry: ScrollGeometry| {
                            let mut sideways = sideways;
                            sideways.set_if_modified(geometry.content_offset.0.abs());
                        })
                        .child(column)
                        .into_element(),
                    false => column.into_element(),
                });
            // Quick Look's column: each page's thumbnail; a click shows the page.
            let thumbnails = multipage.then(|| {
                ScrollView::new()
                    .width(Size::px(COLUMN))
                    .height(Size::fill())
                    .on_scroll_geometry_change(move |geometry: ScrollGeometry| {
                        let mut column_scroll = column_scroll;
                        column_scroll.set_if_modified((
                            geometry.content_offset.1.abs(),
                            geometry.container_size.1,
                        ));
                    })
                    .child(
                        VStack::new()
                            .spacing(PAGE_GAP)
                            .padding(Gaps::new(PAGE_GAP, 0.0, PAGE_GAP, 0.0))
                            .cross_align(Alignment::Center)
                            .width(Size::px(COLUMN))
                            .children((0..sizes.len()).map(|page| {
                                let key = TileKey {
                                    page,
                                    level: THUMBNAIL_LEVEL,
                                    column: 0,
                                    row: 0,
                                };
                                let tile = thumbnail_shown(page)
                                    .then(|| served_now.tiles.get(&key))
                                    .flatten();
                                let picture = tile.map(|tile| {
                                    Image::rgba(tile.width, tile.height, tile.rgba.clone())
                                        .frame(THUMBNAIL, thumbnail_height)
                                });
                                let top = tops[page];
                                rect()
                                    .width(Size::px(THUMBNAIL))
                                    .height(Size::px(thumbnail_height))
                                    .background(Color::WHITE)
                                    .a11y_alt(tr!(
                                        "quick-look-pdf-page",
                                        page = ((page + 1) as u64)
                                    ))
                                    .maybe_child(picture)
                                    .on_press(move |_| {
                                        scroller
                                            .reveal_y(top - PAGE_GAP, top - PAGE_GAP + viewport);
                                    })
                                    .into_element()
                            })),
                    )
            });
            drop(served_now);
            // ⌘F opens find; Return and ⌘G go to the next hit, Shift the previous; ⌘C copies the selection.
            let reveal = {
                let tops = tops.clone();
                move |page: usize, range: &Range<usize>, served: &Served| {
                    let Some(line) = served.texts.get(&page).and_then(|layout| {
                        layout.selection_bounds(range.clone()).into_iter().next()
                    }) else {
                        return;
                    };
                    let (top, bottom) = (
                        tops[page] + line.min_y * scale,
                        tops[page] + line.max_y * scale,
                    );
                    scroller.reveal_y(top - viewport / 3.0, bottom + viewport / 3.0);
                }
            };
            let step = {
                let (hits, served, reveal) = (hits.clone(), served.clone(), reveal.clone());
                move |by: isize| {
                    if hits.is_empty() {
                        return;
                    }
                    let next = (at as isize + by).rem_euclid(hits.len() as isize) as usize;
                    let mut current = current;
                    current.set(next);
                    let (page, range) = &hits[next];
                    reveal(*page, range, &served.borrow());
                }
            };
            let copy = {
                let served = served.clone();
                move || {
                    let Some((page, anchor, focus)) = *selection.peek() else {
                        return;
                    };
                    let served = served.borrow();
                    let Some(layout) = served.texts.get(&page) else {
                        return;
                    };
                    let (from, to) = (anchor.min(focus), anchor.max(focus) + 1);
                    let text: String = layout.string().chars().skip(from).take(to - from).collect();
                    Pasteboard::general().copy(&text);
                }
            };
            let find_bar = finding.read().then(|| {
                let step_back = step.clone();
                let step_on = step.clone();
                rect()
                    .position(
                        Position::new_absolute()
                            .right(PAGE_GAP + if multipage { COLUMN } else { 0.0 })
                            .top(PAGE_GAP),
                    )
                    // Esc puts Find away, not the panel.
                    .on_key_down(move |event: Event<KeyboardEventData>| {
                        if event.key == Key::Named(NamedKey::Escape) {
                            event.stop_propagation();
                            let mut finding = finding;
                            finding.set(false);
                        }
                    })
                    .child(
                        HStack::new()
                            .spacing(6.0)
                            .padding(6.0)
                            .cross_align(Alignment::Center)
                            .child(
                                SearchField::new(query, tr!("quick-look-pdf-find"))
                                    .width(Size::px(200.0))
                                    .auto_focus(true)
                                    .on_navigate(move |key: NamedKey| {
                                        if key == NamedKey::Enter {
                                            step_on(1);
                                        }
                                    }),
                            )
                            .child(Text::new(match hits.len() {
                                0 => String::new(),
                                count => tr!(
                                    "quick-look-pdf-matches",
                                    at = ((at + 1) as u64),
                                    count = (count as u64)
                                ),
                            }))
                            .child(
                                IconButton::new(Symbol::ChevronUp, tr!("quick-look-pdf-previous"))
                                    .on_press(move |_| step_back(-1)),
                            )
                            .child(
                                IconButton::new(Symbol::ChevronDown, tr!("quick-look-pdf-next"))
                                    .on_press({
                                        let step = step.clone();
                                        move |_| step(1)
                                    }),
                            )
                            .glass_effect(Glass::REGULAR, Shape::Capsule),
                    )
            });
            *geometry.borrow_mut() = Some(Geometry {
                tops: tops.clone(),
                sizes: sizes.clone(),
                scale,
                column_width,
            });
            HStack::new()
                .expanded()
                .background(Color::from_rgb(0x2b, 0x2b, 0x2b))
                .on_global_key_down(move |event: Event<KeyboardEventData>| {
                    if !event.modifiers.contains(Modifiers::CONTROL) {
                        return;
                    }
                    match &event.key {
                        Key::Character(typed) if typed == "c" => copy(),
                        Key::Character(typed) if typed == "f" => {
                            let mut finding = finding;
                            finding.set(true);
                        }
                        Key::Character(typed) if typed == "g" || typed == "G" => {
                            step(if event.modifiers.contains(Modifiers::SHIFT) {
                                -1
                            } else {
                                1
                            })
                        }
                        _ => {}
                    }
                })
                .child(
                    rect()
                        .width(Size::px(view_width))
                        .height(Size::fill())
                        .child(content)
                        .maybe_child(find_bar),
                )
                .maybe_child(thumbnails)
                .into_element()
        };
        rect().expanded().gesture(magnify).gesture(drag).child(body)
    }
}

// The pages' places in the column at the current zoom.
struct Geometry {
    tops: Vec<f32>,
    sizes: Vec<(f32, f32)>,
    scale: f32,
    column_width: f32,
}

impl Geometry {
    // The page and character under `point`, in the view scrolled by `offset`.
    fn character(
        &self,
        point: (f32, f32),
        (left, top): (f32, f32),
        served: &Served,
    ) -> Option<(usize, usize)> {
        let (x, y) = (point.0 + left, point.1 + top);
        let page = self.tops.iter().rposition(|page_top| *page_top <= y)?;
        let page_left = (self.column_width - self.sizes[page].0 * self.scale) / 2.0;
        let (x, y) = (
            (x - page_left) / self.scale,
            (y - self.tops[page]) / self.scale,
        );
        let layout = served.texts.get(&page)?;
        // Between two lines the nearest character answers, as a drag in Preview selects from the closest line.
        let nearest = || {
            (0..layout.string().chars().count())
                .filter_map(|index| Some((index, layout.character_bounds(index)?)))
                .filter(|(_, bounds)| bounds.max_x > bounds.min_x)
                .min_by(|(_, a), (_, b)| distance(a, x, y).total_cmp(&distance(b, x, y)))
                .map(|(index, _)| index)
        };
        Some((page, layout.character_index(x, y).or_else(nearest)?))
    }
}

type Wake = (Arc<Publisher<u64>>, Arc<AtomicU64>);

fn waker(wake: Option<Wake>) -> impl Fn() + Send + 'static {
    move || {
        if let Some((publisher, arrived)) = &wake {
            publisher.send(arrived.fetch_add(1, Ordering::Relaxed) + 1);
        }
    }
}

// shortcut: a page is cut at PDF's 14,400 pt cap, where a crafted one asked for billions of tiles; scale a real one.
fn bounded((wide, high): (f32, f32)) -> (f32, f32) {
    (wide.min(14_400.0), high.min(14_400.0))
}

// Keeps the reader or the lock where the UI finds it, and says which.
fn settle(slot: &Mutex<Slot>, opened: Opened, asked: bool) -> Status {
    let mut slot = lock(slot);
    match opened {
        Opened::Ready(reader) => {
            let sizes = reader.page_sizes().iter().copied().map(bounded).collect();
            slot.reader = Some(reader);
            Status::Ready(sizes)
        }
        Opened::Locked(locked) => {
            slot.locked = Some(locked);
            Status::Locked(asked)
        }
        Opened::Failed => Status::Failed,
    }
}

// How far `(x, y)` lies from a character's box, a line away counting more than a word away.
fn distance(bounds: &Rect, x: f32, y: f32) -> f32 {
    let outside = |at: f32, low: f32, high: f32| (low - at).max(at - high).max(0.0);
    outside(y, bounds.min_y, bounds.max_y) * 10.0 + outside(x, bounds.min_x, bounds.max_x)
}

// The rows or columns of a page's `side`-long tiles, the first at `origin`, that show in `length` from `start`.
fn in_view(origin: f32, side: f32, count: u32, (start, length): (f32, f32)) -> Range<u32> {
    let at = |point: f32| ((point - origin) / side).clamp(0.0, count as f32);
    at(start).floor() as u32..at(start + length).ceil() as u32
}

// The thumbnails' height for their width: the first page's.
fn thumbnail_ratio(sizes: &[(f32, f32)]) -> f32 {
    sizes
        .first()
        .map_or(1.0, |(width, height)| height / width.max(1.0))
}

// Quick Look's lock: a document with a padlock, two lines and the password field (quick-look.md "PDF").
fn locked_view(
    password: State<PasswordField>,
    wrong: bool,
    unlock: impl Fn(String) + 'static,
) -> Element {
    let unlock = Rc::new(unlock);
    VStack::new()
        .expanded()
        .main_align(Alignment::Center)
        .cross_align(Alignment::Center)
        .spacing(12.0)
        .child(
            rect()
                .center()
                .child(Image::system(Symbol::Document).size(LOCK_ICON))
                .child(
                    rect()
                        .position(Position::new_absolute().left(0.0).top(LOCK_ICON * 0.3))
                        .width(Size::px(LOCK_ICON))
                        .center()
                        .child(Image::system(Symbol::LockFill).size(LOCK_ICON * 0.35)),
                ),
        )
        .child(
            Text::new(tr!("quick-look-pdf-locked"))
                .foreground_style(ShapeStyle::Role(Role::SecondaryLabel)),
        )
        .child(
            Text::new(tr!("quick-look-pdf-locked-ask"))
                .foreground_style(ShapeStyle::Role(Role::SecondaryLabel)),
        )
        .child(
            SecureField::new(password, tr!("quick-look-pdf-password"))
                .width(Size::px(PASSWORD_WIDTH))
                .auto_focus(true)
                .on_submit(typed(move |typed| {
                    let mut password = password;
                    password.write().reset();
                    unlock(typed);
                }))
                // Finder centers the field's text (docs/reference/finder-behavior/quick-look-pdf-locked.png).
                .control_style(|style: TextFieldStyle| TextFieldStyle {
                    text_align: TextAlign::Center,
                    ..style
                }),
        )
        .maybe_child(wrong.then(|| {
            Text::new(tr!("quick-look-pdf-wrong-password"))
                .foreground_style(ShapeStyle::Role(Role::SecondaryLabel))
        }))
        .into_element()
}

// SecureField's submit hands a zeroizing string, a type Fushi does not name.
fn typed<T: std::ops::Deref<Target = String>>(then: impl Fn(String)) -> impl Fn(T) {
    move |typed: T| then(typed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crafted_page_asks_for_few_tiles() {
        assert_eq!(bounded((612.0, 792.0)), (612.0, 792.0));
        let (columns, rows) = tile_count(bounded((1e9, 1e9)), simple::pdf::MAX_ZOOM_LEVEL);
        assert!(columns <= 1800 && rows <= 1800);
        let view = (5_000.0, 800.0);
        assert_eq!(in_view(12.0, 100.0, rows, view), 49..58);
        assert_eq!(in_view(12.0, 100.0, 3, view), 3..3);
        assert_eq!(in_view(5_700.0, 100.0, 3, view), 0..1);
        assert!(in_view(6_000.0, 100.0, 3, view).is_empty());
    }
}
