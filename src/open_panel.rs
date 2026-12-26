//! macOS's open panel over the FileChooser portal: `fushi --panel` is a process of its own, so a failure here never
//! closes the desktop, and each request is one window of it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use bk::app::{
    Launch, SELECT_ALL, Shortcut, WindowGroup, launch, use_app_storage, use_defaults,
    use_menu_action, use_published, use_task,
};
use bk::buttons::MenuButton;
use bk::main_menu::use_menu_enabled;
use bk::menu::{CheckState, MenuIcon, MenuItem};
use bk::platform::{RunError, WindowControls};
use bk::prelude::*;
use bk::views::navigation::History;
use bk::views::table::{SortOrder, Visibility};
use torin::prelude::{Content, Gaps, Position};

use crate::folder::Item;
use crate::live::{self, ShownDetails};
use crate::localize::tr;
use crate::location::Location;
use crate::menus::{
    AS_ICONS, AS_LIST, BACK, DESKTOP, DOCUMENTS, DOWNLOADS, ENCLOSING_FOLDER, FORWARD,
    GROUP_BY_KIND, GROUP_BY_TAGS, HOME, RECENTS,
};
use crate::places::PlaceKind;
use crate::platform::file_requests::{Answer, Choice, Request, attach, finish, request};
use crate::pool::Priority;
use crate::settings::Preferences;
use crate::view_options::{self, Options};
use crate::views::{self, GroupBy, ViewMode};
use crate::{ID, icons, platform, search, sidebar, tags, toolbar, window};

pub const ARGUMENT: &str = "--panel";
const PANEL_ID: &str = "org.malaysia.Fushi.Panel";
const PANEL_WINDOW: &str = "panel";
const REQUEST: &str = "fushi-panel:";

// The open panel of macOS 27.3, measured on 2026-12-25 in points.
const SIZE: (u32, u32) = (880, 448);
const MIN_SIZE: (u32, u32) = (640, 320);
const SIDEBAR_WIDTH: f32 = 204.0;
const BAR_HEIGHT: f32 = 63.0;
const INSET: f32 = 20.0;
const GAP: f32 = 8.0;
const CONTROL_HEIGHT: f32 = 24.0;
const CONTROL_RADIUS: f32 = 6.0;
const ARROWS_WIDTH: f32 = 46.0;
const VIEW_WIDTH: f32 = 67.0;
const GROUP_WIDTH: f32 = 66.0;
const CHEVRON_GAP: f32 = 20.0;
const SEARCH: (f32, f32) = (196.0, 26.0);
const OPTIONS_HEIGHT: f32 = 44.0;
const FOOTER_HEIGHT: f32 = 65.0;
const BUTTON_WIDTH: f32 = 79.0;
/// What the first row of icons leaves above it, over the kit's own inset.
const TILES_TOP: f32 = 11.0;
const SIDEBAR_TOP_LESS: f32 = 7.0;
const LOCATION_ICON_GAP: f32 = 3.0;
const TILE: (f32, f32) = (127.0, 130.0);

fn asked(url: OpenedUrl) -> Option<Asked> {
    let OpenedUrl::Other(uri) = url else {
        return None;
    };
    Some(Asked(uri.strip_prefix(REQUEST)?.parse().ok()?))
}

/// One request's window, a value of the "panel" window group.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Asked(u64);

pub fn run() -> Result<(), RunError> {
    bk::i18n::use_app_language(ID);
    let Ok(Launch::Primary(instance)) = launch(PANEL_ID) else {
        return Ok(());
    };
    let _ = crate::INSTANCE.set(instance.clone());
    let opener = instance.clone();
    if platform::serve_file_chooser(move |id| opener.open(vec![format!("{REQUEST}{id}")], None))
        .is_err()
    {
        return Ok(());
    }
    std::thread::spawn(platform::warm);
    let options = |window: WindowOptions| {
        window
            .size(SIZE)
            .min_size(Some(MIN_SIZE))
            .window_style(WindowStyle::Plain)
            .standard_window_buttons_hidden(true)
    };
    Application::new(PANEL_ID)
        .window(tr!("open"), move || {
            // A bare activation asks for nothing: its panel finds no request and closes.
            OpenPanel(use_hook(|| {
                instance.take_open(asked).unwrap_or(Asked(u64::MAX))
            }))
        })
        .options(options)
        .scene(WindowGroup::for_value(PANEL_WINDOW, tr!("open"), OpenPanel).options(options))
        .run()
}

/// Whether the panel lets `path` be chosen or opened; a folder always is, to go into it.
fn allows(request: &Request, filter: usize, path: &Path, is_dir: bool) -> bool {
    is_dir
        || !request.folders
            && request
                .filters
                .get(filter)
                .is_none_or(|filter| filter.patterns.iter().any(|pattern| pattern.matches(path)))
}

/// What Open does with the chosen items: go into a lone folder, unless the app asks for folders, or answer.
#[derive(Clone, Debug, PartialEq)]
enum Opening {
    Nothing,
    Enter(PathBuf),
    Answer(Vec<PathBuf>),
}

fn opening(request: &Request, chosen: &[(PathBuf, bool)], current: Option<&Path>) -> Opening {
    let paths = || chosen.iter().map(|(path, _)| path.clone()).collect();
    // A tag's row stands for no folder on disk.
    if chosen
        .iter()
        .any(|(path, _)| path.starts_with(tags::TAG_ROWS))
    {
        return match chosen {
            [(tag, _)] => Opening::Enter(tag.clone()),
            _ => Opening::Nothing,
        };
    }
    match (request.folders, chosen) {
        (true, []) => current.map_or(Opening::Nothing, |folder| {
            Opening::Answer(vec![folder.to_path_buf()])
        }),
        (true, _) => Opening::Answer(paths()),
        (false, []) => Opening::Nothing,
        (false, [(folder, true)]) => Opening::Enter(folder.clone()),
        (false, _) if chosen.iter().any(|(_, is_dir)| *is_dir) => Opening::Nothing,
        (false, _) => Opening::Answer(paths()),
    }
}

#[derive(PartialEq)]
struct OpenPanel(Asked);

impl Component for OpenPanel {
    fn render(&self) -> impl IntoElement {
        let Asked(id) = self.0;
        let open_window = use_open_window();
        let dismiss = use_dismiss_window();
        let request = use_hook(|| Rc::new(request(id).unwrap_or_default()));
        use_hook(|| {
            if let Some(instance) = crate::INSTANCE.get() {
                instance.listen();
            }
        });
        let withdrawn = use_published(false, move |publisher| attach(id, publisher));
        use_hook(|| {
            if !request.title.is_empty() {
                WindowControls::get().set_title(request.title.clone());
            }
        });
        use_side_effect({
            let dismiss = dismiss.clone();
            move || {
                if *withdrawn.read() {
                    dismiss.dismiss();
                }
            }
        });
        use_drop(move || finish(id, None));

        let home = use_hook(window::home);
        let places = use_hook(|| window::all_places(&home));
        let preferences = use_defaults::<Preferences>(ID);
        icons::set_tints(preferences.read().folder_tints());
        tags::set_colored(preferences.read().tag_colors());
        let last_folders = use_app_storage("last_folders", BTreeMap::<String, PathBuf>::new());
        let start = use_hook(|| {
            request
                .folder
                .clone()
                .or_else(|| last_folders.peek().get(&request.app).cloned())
                .filter(|folder| folder.is_dir())
                .map_or(Location::Recent, Location::Local)
        });
        let mut history = use_state(|| History::new(start.clone()));
        let place = use_state(|| start.clone());
        let mut view = use_app_storage("view", ViewMode::Icons);
        let mut grouping = use_state(|| None::<GroupBy>);
        let selection = use_state(Vec::<usize>::new);
        let mut show_hidden = use_state(|| false);
        let query = use_state(String::new);
        let filter = use_state(|| request.filter);
        let mut options_shown = use_state(|| false);
        let sort_order = use_state(|| {
            Some(SortOrder {
                column: views::NAME,
                ascending: true,
            })
        });
        let view_settings = use_state(Options::default);
        let list_columns = view_options::use_list_columns(view_settings);
        let restyled = icons::use_icon_updates();
        restyled.read();
        let choices = use_choices(&request);

        let go = move |location: Location| {
            let (mut history, mut query) = (history, query);
            query.set_if_modified(String::new());
            if *history.peek().current() != location {
                history.write().push(location);
            }
        };
        use_side_effect(move || {
            let mut place = place;
            place.set_if_modified(history.read().current().clone());
        });
        use_side_effect(move || go(place.read().clone()));
        let multiple = request.multiple;
        use_side_effect(move || {
            let last = selection.read().last().copied();
            if !multiple && selection.peek().len() > 1 {
                let mut selection = selection;
                selection.set(last.into_iter().collect());
            }
        });

        let shown_place = history.read().current().clone();
        let volumes = live::use_volumes();
        live::use_silent_volumes(&volumes.read());
        let (items, details) = use_items(ItemsShown {
            place: shown_place.clone(),
            home: home.clone(),
            query,
            show_hidden: *show_hidden.read(),
            sort_order,
            grouping,
            preferences,
        });
        // The selection counts rows: it follows its files when the listing changes, so Open never answers another one.
        use_side_effect({
            let mut before: Rc<Vec<Item>> = Rc::default();
            move || {
                let now = items.read().clone();
                let kept: Vec<usize> = selection
                    .peek()
                    .iter()
                    .filter_map(|&row| before.get(row))
                    .filter_map(|item| now.iter().position(|shown| shown.path == item.path))
                    .collect();
                let mut selection = selection;
                selection.set_if_modified(kept);
                before = now;
            }
        });
        use_side_effect(move || {
            filter.read();
            let mut selection = selection;
            selection.set_if_modified(Vec::new());
        });
        use_menu_action({
            let request = request.clone();
            move |id| {
                if id == SELECT_ALL.id && multiple {
                    let all = (items.peek().iter().enumerate())
                        .filter(|(_, item)| {
                            allows(&request, *filter.peek(), &item.path, item.is_dir)
                        })
                        .map(|(index, _)| index)
                        .collect();
                    let mut selection = selection;
                    selection.set(all);
                }
            }
        });
        use_menu_enabled(SELECT_ALL.id, multiple);
        let items = items.read().clone();
        let unselectable = {
            let (items, request, filter) = (items.clone(), request.clone(), *filter.read());
            move |index: usize| {
                items
                    .get(index)
                    .is_none_or(|item| !allows(&request, filter, &item.path, item.is_dir))
            }
        };

        let chosen: Vec<(PathBuf, bool)> = selection
            .read()
            .iter()
            .filter_map(|&index| items.get(index))
            .map(|item| (item.path.clone(), item.is_dir))
            .collect();
        let decided = opening(&request, &chosen, shown_place.as_local());
        let can_open = decided != Opening::Nothing;
        let confirm = Callback::new({
            let (request, dismiss, choices) = (request.clone(), dismiss.clone(), choices.clone());
            let current = shown_place.as_local().map(Path::to_path_buf);
            move |opening: Opening| match opening {
                Opening::Nothing => {}
                Opening::Enter(folder) => go(entered(folder)),
                Opening::Answer(paths) => {
                    if let Some(folder) = &current {
                        let mut last_folders = last_folders;
                        last_folders
                            .write()
                            .insert(request.app.clone(), folder.clone());
                    }
                    finish(
                        id,
                        Some(Answer {
                            paths,
                            choices: choices.values(),
                            filter: *filter.peek(),
                        }),
                    );
                    dismiss.dismiss();
                }
            }
        });
        // A double click goes into a folder even where the app asks for folders.
        let open_items = {
            let (items, confirm, request) = (items.clone(), confirm.clone(), request.clone());
            move |rows: Vec<usize>| {
                let chosen: Vec<(PathBuf, bool)> = rows
                    .iter()
                    .filter_map(|&index| items.get(index))
                    .map(|item| (item.path.clone(), item.is_dir))
                    .collect();
                confirm.call(match &chosen[..] {
                    [(folder, true)] => Opening::Enter(folder.clone()),
                    _ => opening(&request, &chosen, None),
                });
            }
        };

        let content = match *view.read() {
            ViewMode::List => views::list_view(
                (&items, &details),
                selection,
                open_items,
                sort_order,
                *view_settings.read(),
                (list_columns, &Default::default()),
            )
            .selection_disabled(unselectable)
            .into_element(),
            _ => {
                let counted = items.clone();
                views::icon_view(
                    (&items, &details),
                    selection,
                    open_items,
                    CollectionViewStyle::tengen().icon_size,
                    *grouping.read(),
                    *view_settings.read(),
                    (false, Callback::new(|_| {})),
                )
                .style(|style| CollectionViewStyle {
                    tile_width: TILE.0,
                    tile_height: TILE.1,
                    ..style
                })
                // Only a folder says what it holds, as the open panel's icons.
                .item_info(move |index| {
                    counted
                        .get(index)
                        .filter(|item| item.is_dir)
                        .and_then(view_options::item_info)
                })
                .selection_disabled(unselectable)
                .environment(SafeAreaInsets {
                    top: TILES_TOP,
                    bottom: 0.0,
                    trailing: 0.0,
                })
                .into_element()
            }
        };

        let shown_preferences = Preferences {
            sidebar_applications: false,
            sidebar_trash: false,
            sidebar_ios_devices: false,
            sidebar_this_computer: false,
            ..preferences.read().clone()
        };
        let favorites = sidebar::use_favorites();
        let sidebar = sidebar::sidebar(
            &places,
            &shown_preferences,
            place,
            &volumes.read(),
            &favorites.read(),
            &[],
            Callback::new(|_| {}),
            Callback::new(|_| {}),
            Callback::new(|_| {}),
            None,
        )
        .traffic_lights(false)
        .style(|style| SidebarStyle {
            padding_top: style.padding_top - SIDEBAR_TOP_LESS,
            ..style
        });

        let has_options = request.filters.len() > 1 || !request.choices.is_empty();
        let on_action = Callback::new(move |id: String| match id.as_str() {
            id if id == AS_ICONS.id => view.set(ViewMode::Icons),
            id if id == AS_LIST.id => view.set(ViewMode::List),
            id if id == GROUP_BY_KIND.id => grouping.set(Some(GroupBy::Kind)),
            id if id == GROUP_BY_TAGS.id => grouping.set(Some(GroupBy::Tags)),
            _ => grouping.set(None),
        });
        let bar = panel_bar(
            history,
            (*view.read(), *grouping.read()),
            LocationMenu {
                current: shown_place.clone(),
                name: sidebar::location_name(&places, &shown_place),
                go: Callback::new(go),
            },
            query,
            on_action,
        );
        let accept = request
            .accept_label
            .clone()
            .unwrap_or_else(|| tr!("open").to_owned());
        let footer = rect()
            .width(Size::fill())
            .height(Size::px(FOOTER_HEIGHT))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::Center)
            .content(Content::Flex)
            .spacing(GAP)
            .padding(Gaps::new(0.0, INSET, 0.0, INSET))
            .maybe_child(has_options.then(|| {
                Button::new(match *options_shown.read() {
                    true => tr!("hide-options"),
                    false => tr!("show-options"),
                })
                .on_press(move |_| options_shown.toggle())
            }))
            .child(rect().width(Size::flex(1.0)))
            .child(
                Button::new(tr!("cancel-button"))
                    .width(Size::px(BUTTON_WIDTH))
                    .keyboard_shortcut(Shortcut::CANCEL_ACTION)
                    .on_press({
                        let dismiss = dismiss.clone();
                        move |_| dismiss.dismiss()
                    }),
            )
            .child(
                Button::new(accept)
                    .width(Size::px(BUTTON_WIDTH))
                    .keyboard_shortcut(Shortcut::DEFAULT_ACTION)
                    .maybe(can_open, |open| open.style(ButtonStyle::bordered_prominent))
                    .disabled(!can_open)
                    .on_press(move |_| confirm.call(decided.clone())),
            );
        let shortcuts = places.clone();
        rect()
            .expanded()
            .direction(Direction::Horizontal)
            .background_style(ShapeStyle::Role(Role::ContentBackground))
            .on_global_key_down(move |event: Event<KeyboardEventData>| {
                let command = event
                    .modifiers
                    .intersects(Modifiers::META | Modifiers::CONTROL);
                if command
                    && event.modifiers.contains(Modifiers::SHIFT)
                    && event.code == Code::Period
                {
                    show_hidden.toggle();
                }
                let pressed = |action: bk::app::Action| {
                    action
                        .shortcut
                        .is_some_and(|shortcut| shortcut.matches(event.modifiers, &event.key))
                };
                let to = [
                    (DESKTOP, PlaceKind::Desktop),
                    (DOCUMENTS, PlaceKind::Documents),
                    (DOWNLOADS, PlaceKind::Downloads),
                    (HOME, PlaceKind::Home),
                ]
                .into_iter()
                .find(|(action, _)| pressed(*action))
                .and_then(|(_, kind)| sidebar::place_of(&shortcuts, kind))
                .map(Location::Local);
                if let Some(to) = to {
                    go(to);
                } else if pressed(RECENTS) {
                    go(Location::Recent);
                } else if pressed(ENCLOSING_FOLDER) {
                    if let Some(above) = shown_place.parent() {
                        go(above);
                    }
                } else if pressed(BACK) {
                    history.write().back();
                } else if pressed(FORWARD) {
                    history.write().forward();
                }
            })
            .on_open_url(move |url| {
                if let Some(asked) = asked(url) {
                    open_window.open_value(asked);
                }
            })
            .child(rect().width(Size::px(SIDEBAR_WIDTH)).child(sidebar))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .content(Content::Flex)
                    .child(bar)
                    .child(Divider::new())
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::flex(1.0))
                            .child(content),
                    )
                    .maybe_child((has_options && *options_shown.read()).then(|| {
                        rect()
                            .width(Size::fill())
                            .child(Divider::new())
                            .child(options_band(&request, filter, &choices))
                    }))
                    .child(Divider::new())
                    .child(footer),
            )
    }
}

/// A tag's row or a folder's, as Fushi's window opens it.
fn entered(folder: PathBuf) -> Location {
    match folder.strip_prefix(tags::TAG_ROWS) {
        Ok(tag) => Location::Tag(tag.to_string_lossy().into_owned()),
        Err(_) => Location::Local(folder),
    }
}

/// The app's extra controls, each with the state its control edits.
#[derive(Clone, PartialEq)]
struct Choices(Rc<Vec<(Choice, ChoiceState)>>);

#[derive(Clone, Copy, PartialEq)]
enum ChoiceState {
    Checked(State<bool>),
    Chosen(State<usize>),
}

fn use_choices(request: &Request) -> Choices {
    use_hook(|| {
        let made = request.choices.iter().map(|choice| {
            let state = match choice.options.is_empty() {
                true => ChoiceState::Checked(State::create(choice.initial == "true")),
                false => ChoiceState::Chosen(State::create(
                    choice
                        .options
                        .iter()
                        .position(|(id, _)| *id == choice.initial)
                        .unwrap_or(0),
                )),
            };
            (choice.clone(), state)
        });
        Choices(Rc::new(made.collect()))
    })
}

impl Choices {
    fn values(&self) -> Vec<(String, String)> {
        self.0
            .iter()
            .map(|(choice, state)| {
                let value = match state {
                    ChoiceState::Checked(checked) => checked.peek().to_string(),
                    ChoiceState::Chosen(chosen) => choice.options[*chosen.peek()].0.clone(),
                };
                (choice.id.clone(), value)
            })
            .collect()
    }
}

fn options_band(request: &Request, filter: State<usize>, choices: &Choices) -> Element {
    let labeled = |label: &str, control: Element| {
        rect()
            .direction(Direction::Horizontal)
            .cross_align(Alignment::Center)
            .spacing(GAP)
            .child(Text::new(label.to_owned()))
            .child(control)
            .into_element()
    };
    let filters = (request.filters.len() > 1).then(|| {
        let menu = request.filters.iter().fold(
            PopUpButton::new(tr!("panel-show"), filter),
            |menu, filter| menu.item(filter.name.clone()),
        );
        labeled(tr!("panel-show"), menu.into_element())
    });
    let choices = choices.0.iter().map(|(choice, state)| match *state {
        ChoiceState::Checked(checked) => {
            Checkbox::new(choice.label.clone(), checked).into_element()
        }
        ChoiceState::Chosen(chosen) => {
            let menu = choice.options.iter().fold(
                PopUpButton::new(choice.label.clone(), chosen),
                |menu, (_, label)| menu.item(label.clone()),
            );
            labeled(&choice.label, menu.into_element())
        }
    });
    rect()
        .width(Size::fill())
        .height(Size::px(OPTIONS_HEIGHT))
        .direction(Direction::Horizontal)
        .center()
        .spacing(INSET)
        .children(filters.into_iter().chain(choices))
        .into_element()
}

struct ItemsShown {
    place: Location,
    home: PathBuf,
    query: State<String>,
    show_hidden: bool,
    sort_order: State<Option<SortOrder>>,
    grouping: State<Option<GroupBy>>,
    preferences: Memo<Preferences>,
}

/// The items of a place or of the search in it, in the order shown, and what their rows read as they show.
fn use_items(shown: ItemsShown) -> (Memo<Rc<Vec<Item>>>, ShownDetails) {
    let ItemsShown {
        place,
        home,
        query,
        show_hidden,
        sort_order,
        grouping,
        preferences,
    } = shown;
    let folder = place.as_local().map(Path::to_path_buf);
    let (changes, _) = live::use_folder_changes(folder.iter().cloned().collect());
    let changed = *changes.read();
    let extensions = preferences.read().show_all_extensions;
    platform::show_all_extensions(extensions);
    let listed = live::use_listing(
        folder
            .clone()
            .filter(|folder| !live::on_silent_volume(folder))
            .map(|folder| (folder, show_hidden, (extensions, changed))),
        false,
        Priority::Visible,
    );
    let recents = use_task(
        (place == Location::Recent).then_some(changed),
        Vec::new(),
        |asked| {
            asked
                .map(|_| window::items_at(&platform::recents()))
                .unwrap_or_default()
        },
    );
    let tag = match &place {
        Location::Tag(tag) => Some((home.clone(), tag.clone())),
        _ => None,
    };
    let tagged = use_task(tag, Vec::new(), |asked| {
        asked
            .map(|(root, tag)| window::items_at(&tags::tagged(&root, &tag)))
            .unwrap_or_default()
    });
    let known = use_task(
        (place == Location::AllTags).then_some(home),
        Vec::new(),
        |asked| asked.map(|root| tags::known(&root)).unwrap_or_default(),
    );
    let found = live::use_search(
        query.read().trim().to_owned(),
        search::day_of(std::time::SystemTime::now()),
        folder.unwrap_or_else(platform::this_computer),
        // Search results come without Kind and tags but where the view orders or groups by them.
        grouping.read().is_some()
            || sort_order
                .read()
                .is_some_and(|order| [views::KIND, views::TAGS].contains(&order.column)),
    );
    let place = use_reactive(&place);
    let items = use_memo(move || {
        let place = place.read().clone();
        let mut items: Vec<Item> = if !query.read().trim().is_empty() {
            let found = found.read();
            found
                .iter()
                .flat_map(|batch| batch.iter().cloned())
                .collect()
        } else {
            match &place {
                Location::Local(folder) => listed
                    .read()
                    .as_ref()
                    .filter(|(at, ..)| at == folder)
                    .map(|(_, _, items)| items.clone())
                    .unwrap_or_default(),
                Location::Recent => recents.read().clone(),
                Location::Tag(_) => tagged.read().clone(),
                Location::AllTags => window::tag_items(&preferences.read(), &known.read()),
                _ => Vec::new(),
            }
        };
        let order = *sort_order.read();
        // Recents stay newest first until the person sorts them.
        let by_name = order.is_none_or(|order| order.column == views::NAME && order.ascending);
        if place != Location::Recent || !by_name {
            views::sort(&mut items, order);
        }
        if preferences.read().folders_on_top && by_name {
            items.sort_by_key(|item| !item.is_dir);
        }
        match *grouping.read() {
            Some(GroupBy::Kind) => items.sort_by_cached_key(views::kind_group),
            Some(GroupBy::Tags) => items.sort_by_key(views::tag_group),
            None => {}
        }
        Rc::new(items)
    });
    let details = live::use_shown_details(&items.read(), changed);
    (items, details)
}

struct LocationMenu {
    current: Location,
    name: String,
    go: Callback<Location, ()>,
}

fn panel_bar(
    history: State<History<Location>>,
    (view, grouping): (ViewMode, Option<GroupBy>),
    location: LocationMenu,
    query: State<String>,
    on_action: Callback<String, ()>,
) -> Element {
    let field = |width: f32| {
        move |style: MenuButtonStyle| MenuButtonStyle {
            height: CONTROL_HEIGHT,
            icon_only_size: (width, CONTROL_HEIGHT),
            icon_only_background: style.background.clone(),
            chevron: StateValue::new(ShapeStyle::Role(Role::Label)),
            chevron_gap: CHEVRON_GAP,
            shape: control_shape(),
            ..style
        }
    };
    rect()
        .width(Size::fill())
        .height(Size::px(BAR_HEIGHT))
        .direction(Direction::Horizontal)
        .cross_align(Alignment::Center)
        .content(Content::Flex)
        .spacing(GAP)
        .padding(Gaps::new(0.0, INSET, 0.0, INSET))
        // The panel has no title bar: it moves by its toolbar, under the controls.
        .child(
            rect()
                .position(Position::new_absolute().top(0.0).left(0.0))
                .width(Size::fill())
                .height(Size::fill())
                .on_mouse_down(|_| WindowControls::get().move_window()),
        )
        .child(arrows(history))
        .child(
            view_menu(view, on_action.clone())
                .style(field(VIEW_WIDTH))
                .width(Size::px(VIEW_WIDTH)),
        )
        .child(
            toolbar::group_menu(grouping, view, on_action)
                .style(field(GROUP_WIDTH))
                .width(Size::px(GROUP_WIDTH)),
        )
        .child(
            rect()
                .width(Size::flex(1.0))
                .child(LocationButton::new(location)),
        )
        .child(
            SearchField::new(query, tr!("search"))
                .width(Size::px(SEARCH.0))
                .style(|style| SearchFieldStyle {
                    height: SEARCH.1,
                    shape: control_shape(),
                    ..style
                }),
        )
        .into_element()
}

// shortcut: macOS's panel also has columns; they come once the panel's columns can gray files out.
fn view_menu(view: ViewMode, on_action: Callback<String, ()>) -> MenuButton {
    let item = |action: bk::app::Action, mode: ViewMode| {
        MenuItem::action(action.id, action.title()).with_check(CheckState::Checkbox(view == mode))
    };
    let symbol = match view {
        ViewMode::List => Symbol::ListBullet,
        _ => Symbol::SquareGrid,
    };
    MenuButton::system_image(
        tr!("view"),
        symbol,
        vec![
            item(AS_ICONS, ViewMode::Icons),
            item(AS_LIST, ViewMode::List),
        ],
    )
    .menu_indicator(Visibility::Visible)
    .on_activate(on_action)
}

fn control_shape() -> Shape {
    Shape::RoundedRectangle {
        radius: CONTROL_RADIUS,
        style: CornerStyle::Continuous,
    }
}

fn arrows(mut history: State<History<Location>>) -> Element {
    let (back, forward) = {
        let history = history.read();
        (history.can_go_back(), history.can_go_forward())
    };
    let arrow = |symbol: Symbol, title: &'static str, enabled: bool| {
        IconButton::new(symbol, title)
            .disabled(!enabled)
            .style(|style| IconButtonStyle {
                size: (ARROWS_WIDTH / 2.0, CONTROL_HEIGHT),
                ..style
            })
    };
    ToolGroup::new()
        .style(|style| ToolGroupStyle {
            item_size: (ARROWS_WIDTH / 2.0, CONTROL_HEIGHT),
            padding: 0.0,
            shape: control_shape(),
            background: StateValue::new(ShapeStyle::Role(Role::ControlBackground)),
            separator: Some(StateValue::new(ShapeStyle::Role(Role::Separator))),
            border: None,
            ..style
        })
        .child(
            arrow(Symbol::ChevronLeft, BACK.title(), back)
                .on_press(move |_| history.write().back()),
        )
        .child(
            arrow(Symbol::ChevronRight, FORWARD.title(), forward)
                .on_press(move |_| history.write().forward()),
        )
        .into_element()
}

/// The pop-up with the place shown and the folders above it.
#[derive(PartialEq)]
struct LocationButton {
    places: Vec<Location>,
    name: String,
    go: Callback<Location, ()>,
}

impl LocationButton {
    fn new(menu: LocationMenu) -> Self {
        Self {
            places: std::iter::successors(Some(menu.current), Location::parent).collect(),
            name: menu.name,
            go: menu.go,
        }
    }
}

impl Component for LocationButton {
    fn render(&self) -> impl IntoElement {
        let mut chosen = use_state(|| 0usize);
        let places = use_reactive(&self.places);
        let go = self.go.clone();
        use_side_effect(move || {
            let at = *chosen.read();
            if at > 0 {
                chosen.set(0);
                if let Some(place) = places.peek().get(at) {
                    go.call(place.clone());
                }
            }
        });
        self.places
            .iter()
            .enumerate()
            .fold(
                PopUpButton::new(tr!("panel-location"), chosen),
                |menu, (index, place)| {
                    let name = match index {
                        0 => self.name.clone(),
                        _ => place.display_name(),
                    };
                    let icon = place
                        .as_local()
                        .and_then(|path| icons::icon(path, 16.0))
                        .map_or(MenuIcon::System(Symbol::Folder), MenuIcon::Image);
                    menu.icon_item(name, icon)
                },
            )
            .style(|style| PopUpButtonStyle {
                height: CONTROL_HEIGHT,
                gap: LOCATION_ICON_GAP,
                shape: control_shape(),
                ..style
            })
            .width(Size::fill())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::file_requests::{Filter, Pattern};

    fn pictures() -> Request {
        let patterns = |globs: &[&str]| -> Vec<Pattern> {
            globs
                .iter()
                .map(|glob| Pattern::Glob(glob.to_string()))
                .collect()
        };
        Request {
            filters: vec![
                Filter {
                    name: "Pictures".to_owned(),
                    patterns: patterns(&["*.png", "*.[jJ][pP][gG]"]),
                },
                Filter {
                    name: "All".to_owned(),
                    patterns: patterns(&["*"]),
                },
            ],
            ..Request::default()
        }
    }

    #[test]
    fn a_filter_grays_the_files_it_leaves_out_and_never_a_folder() {
        let request = pictures();
        assert!(allows(&request, 0, Path::new("/a/sea.png"), false));
        assert!(allows(&request, 0, Path::new("/a/sea.JPG"), false));
        assert!(!allows(&request, 0, Path::new("/a/notes.txt"), false));
        assert!(allows(&request, 1, Path::new("/a/notes.txt"), false));
        assert!(allows(&request, 0, Path::new("/a/Trip"), true));
        let folders = Request {
            folders: true,
            ..Request::default()
        };
        assert!(!allows(&folders, 0, Path::new("/a/sea.png"), false));
    }

    #[test]
    fn open_enters_a_folder_answers_files_and_takes_the_shown_folder_only_when_asked_for_one() {
        let (file, folder) = (
            (PathBuf::from("/a/sea.png"), false),
            (PathBuf::from("/a/Trip"), true),
        );
        let here = Some(Path::new("/a"));
        let files = Request::default();
        assert_eq!(opening(&files, &[], here), Opening::Nothing);
        assert_eq!(
            opening(&files, std::slice::from_ref(&folder), here),
            Opening::Enter(folder.0.clone())
        );
        assert_eq!(
            opening(&files, std::slice::from_ref(&file), here),
            Opening::Answer(vec![file.0.clone()])
        );
        assert_eq!(
            opening(&files, &[file, folder.clone()], here),
            Opening::Nothing
        );
        let folders = Request {
            folders: true,
            ..Request::default()
        };
        assert_eq!(
            opening(&folders, &[], here),
            Opening::Answer(vec![PathBuf::from("/a")])
        );
        assert_eq!(
            opening(&folders, std::slice::from_ref(&folder), here),
            Opening::Answer(vec![folder.0.clone()])
        );
        let tag = Path::new(tags::TAG_ROWS).join("Red");
        assert_eq!(
            opening(&folders, &[(tag.clone(), true)], None),
            Opening::Enter(tag)
        );
    }
}
