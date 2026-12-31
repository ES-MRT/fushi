mod bars;
mod batch_rename;
mod bring;
mod clipboard;
mod connect;
mod customize;
mod desktop;
mod device_page;
mod edit_tags;
mod folder;
mod folder_style;
mod format;
mod go_to;
mod icons;
mod idevice;
mod info;
mod live;
mod localize;
mod location;
mod menus;
mod movie;
mod open_panel;
mod ops;
mod panels;
mod pdf_view;
mod places;
mod platform;
mod plist;
mod pool;
mod preview_options;
mod progress;
mod quick_look;
mod resume;
mod rotate;
mod rows;
mod search;
mod settings;
mod sidebar;
#[cfg(test)]
mod smoke;
mod split;
mod suggest;
mod tags;
mod toolbar;
mod tools;
mod view_options;
mod views;
mod window;
mod zip;

use std::path::Path;
use std::sync::OnceLock;

use bk::app::{Instance, Launch, Settings, Window, WindowGroup, launch};
use bk::platform::PanelBehavior;
use bk::prelude::*;

use crate::info::{
    INSPECTOR_ID, Info, InfoWindow, Inspector, InspectorWindow, Summary, SummaryWindow,
};
use crate::location::Location;
use crate::places::PlaceKind;
use crate::settings::SettingsView;
use crate::window::{FOLDER_WINDOW, FinderWindow, Open};

const ID: &str = "org.malaysia.Fushi";
const DESKTOP_ID: &str = "desktop";
// Finder's windows stop at 280 pt high (measured 2026-11-27): BK's min_size counts below the 52 pt bar, and its split view keeps the width.
const FOLDER_WINDOW_MIN_SIZE: (u32, u32) = (0, 228);

/// The running instance, which takes the folders a second `fushi` or D-Bus hands over.
static INSTANCE: OnceLock<Instance> = OnceLock::new();

// Finder's Info windows are 265 pt wide and fit their open sections (docs/finder-behavior/get-info.md).
fn info_window(window: WindowOptions) -> WindowOptions {
    window
        .size((265, 600))
        .window_resizability(WindowResizability::ContentSize)
}

fn main() -> Result<(), RunError> {
    // `args` panics on a path that is not UTF-8.
    let arguments: Vec<String> = std::env::args_os()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    if arguments.get(1).map(String::as_str) == Some(simple::thumbnailing::sandbox::RENDER) {
        std::process::exit(simple::thumbnailing::sandbox::render(&arguments[2..]));
    }
    if arguments.get(1).map(String::as_str) == Some(simple::thumbnailing::sandbox::RENDER_PDF) {
        std::process::exit(simple::thumbnailing::sandbox::render_pdf(&arguments[2..]));
    }
    if arguments.get(1).map(String::as_str) == Some(simple::thumbnailing::reader::SERVE_PDF) {
        std::process::exit(simple::thumbnailing::reader::serve_pdf(&arguments[2..]));
    }
    if arguments.get(1).map(String::as_str) == Some(platform::MEDIA) {
        std::process::exit(platform::run_media(&arguments[2..]));
    }
    if arguments.get(1).map(String::as_str) == Some(open_panel::ARGUMENT) {
        return open_panel::run();
    }
    if arguments.get(1).map(String::as_str) == Some(bring::PHONES) {
        println!("{}", bring::phones());
        return Ok(());
    }
    if arguments.get(1).map(String::as_str) == Some(bring::ARGUMENT) {
        let plan = arguments.get(2).map(Path::new).unwrap_or(Path::new(""));
        std::process::exit(bring::hand_over(plan));
    }
    bk::i18n::use_app_language(ID);
    match launch(ID) {
        Ok(Launch::Forwarded) => return Ok(()),
        Ok(Launch::Primary(instance)) => {
            // Served before any window, so the bus can start Fushi for a FileManager1 call.
            let opener = instance.clone();
            let _ = platform::serve_file_manager(move |request| {
                let token = Some(request.startup_id.clone()).filter(|token| !token.is_empty());
                opener.open(request.uris(), token);
            });
            let _ = INSTANCE.set(instance);
            let _ = platform::serve_tools(tools::list, tools::call);
        }
        // Without a session bus Fushi runs as a process of its own.
        Err(_) => {}
    }
    std::thread::spawn(idevice::clean_opened);
    // The MIME database and the apps' entries are read off the UI thread, so the first open does not stall.
    std::thread::spawn(platform::warm);
    std::thread::spawn(bring::serve);
    let app = Application::new(ID)
        .theme(
            Theme::tengen()
                .style(IconButtonStyle::bordered)
                .style(MenuButtonStyle::bordered),
        )
        .window("Fushi", || FinderWindow(None))
        .options(|window| {
            window
                .size((920, 436))
                .window_style(WindowStyle::HiddenTitleBar)
                .min_size(Some(FOLDER_WINDOW_MIN_SIZE))
                .tabbing_identifier(FOLDER_WINDOW)
        })
        .scene(
            WindowGroup::for_value(FOLDER_WINDOW, "Fushi", |open: Open| {
                FinderWindow(Some(open))
            })
            .options(|window| {
                window
                    .size((920, 436))
                    .window_style(WindowStyle::HiddenTitleBar)
                    .min_size(Some(FOLDER_WINDOW_MIN_SIZE))
                    .tabbing_identifier(FOLDER_WINDOW)
            }),
        )
        .scene(Settings::new(|| SettingsView).options(|window| {
            window
                .size((377, 527))
                .window_style(WindowStyle::HiddenTitleBar)
                .window_resizability(WindowResizability::ContentSize)
        }))
        .scene(
            WindowGroup::for_value("info", localize::tr!("get-info"), |info: Info| {
                InfoWindow(info.0)
            })
            .options(info_window),
        )
        .scene(
            WindowGroup::for_value(
                "device",
                localize::tr!("device-page"),
                |page: device_page::DevicePage| device_page::DevicePageWindow(page.0),
            )
            .options(|window| {
                window
                    .size((460, 300))
                    .window_resizability(WindowResizability::ContentSize)
            }),
        )
        .scene(
            WindowGroup::for_value(
                "summary",
                localize::tr!("get-summary-info"),
                |summary: Summary| SummaryWindow(summary.0),
            )
            .options(info_window),
        )
        .scene(
            WindowGroup::for_value(
                progress::PROGRESS_ID,
                localize::tr!("progress-title"),
                |_: progress::Progress| progress::ProgressWindow,
            )
            // Finder's progress window fits its rows.
            .options(|window| {
                window
                    .size((404, 120))
                    .window_resizability(WindowResizability::ContentSize)
            }),
        )
        .scene(
            WindowGroup::for_value(
                view_options::ID,
                localize::tr!("view-options"),
                |_: view_options::ViewOptions| view_options::ViewOptionsPanel,
            )
            .options(|window| {
                window
                    .size((286, 607))
                    .window_resizability(WindowResizability::ContentSize)
                    // Finder's panel floats and never takes the keyboard: the browser keeps the menu bar.
                    .panel(PanelBehavior::UTILITY)
            }),
        )
        .scene(
            WindowGroup::for_value(
                preview_options::ID,
                localize::tr!("preview-options"),
                |_: preview_options::PreviewOptions| preview_options::PreviewOptionsPanel,
            )
            // Finder's panel is 240 pt wide and as tall as the boxes of the selection's kind.
            .options(|window| {
                window
                    .size((240, 816))
                    .window_resizability(WindowResizability::ContentSize)
                    .panel(PanelBehavior::UTILITY)
            }),
        )
        .scene(
            WindowGroup::for_value(
                go_to::ID,
                localize::tr!("go-to-placeholder"),
                |opened: go_to::GoToFolder| go_to::GoToPanel(opened),
            )
            // Finder's panel floats bare over the desktop, takes the keyboard and fits its rows.
            .options(|window| {
                window
                    .size(go_to::PANEL_SIZE)
                    .window_style(WindowStyle::Plain)
                    .standard_window_buttons_hidden(true)
                    .window_resizability(WindowResizability::ContentSize)
                    .panel(PanelBehavior {
                        key_only_if_needed: false,
                        utility_bar: false,
                        ..PanelBehavior::UTILITY
                    })
            }),
        )
        .scene(
            WindowGroup::for_value(
                INSPECTOR_ID,
                localize::tr!("show-inspector"),
                |_: Inspector| InspectorWindow,
            )
            .options(info_window),
        )
        .scene(
            WindowGroup::for_value(
                clipboard::ID,
                localize::tr!("clipboard"),
                |_: clipboard::Clipboard| clipboard::ClipboardWindow,
            )
            // Finder's clipboard window opens 488 × 365 pt (docs/finder-menus.md, Edit #14).
            .options(|window| window.size((488, 365))),
        )
        .scene(
            WindowGroup::for_value(
                quick_look::ID,
                localize::tr!("quick-look"),
                |_: quick_look::QuickLook| quick_look::QuickLookPanel,
            )
            // docs/finder-behavior/quick-look.md: the panel draws Finder's bar, fits each preview and resizes.
            .options(|window| {
                window
                    .size((594, 328))
                    .window_style(WindowStyle::HiddenTitleBar)
                    .standard_window_buttons_hidden(true)
            }),
        )
        .commands(menus::commands())
        // Fushi runs in the background as Finder does; SIGTERM, from its unit or the session's end, stops it.
        .should_terminate_after_last_window_closed(false)
        // With no window, Finder's menu bar keeps About, New Finder Window, Settings and the Go menu's places on.
        .windowless_menu_items(
            [
                bk::app::ABOUT.id,
                bk::app::NEW_WINDOW.id,
                bk::app::SETTINGS.id,
                menus::RECENTS.id,
                menus::DOCUMENTS.id,
                menus::DESKTOP.id,
                menus::DOWNLOADS.id,
                menus::HOME.id,
                menus::COMPUTER.id,
                menus::NETWORK.id,
                menus::APPLICATIONS.id,
                menus::UTILITIES.id,
                menus::GO_TO_FOLDER.id,
                menus::CONNECT_TO_SERVER.id,
            ]
            .into_iter()
            .filter(|id| *id != menus::NETWORK.id || platform::BROWSES_NETWORK),
        );
    match platform::OWNS_DESKTOP {
        true => app.scene(desktop_scene()),
        false => app,
    }
    .run()
}

/// Finder's desktop: `~/Desktop` and the volumes on a grid above the wallpaper, one per screen (docs/desktop.md).
fn desktop_scene() -> Window {
    let home = window::home();
    let folder = sidebar::place_of(&platform::places(&home), PlaceKind::Desktop)
        .unwrap_or_else(|| home.join("Desktop"));
    let open = Open {
        desktop: true,
        ..Open::at(Location::Local(folder), Vec::new())
    };
    Window::new(DESKTOP_ID, localize::tr!("desktop"), move || {
        FinderWindow(Some(open.clone()))
    })
    .options(|window| window.level(WindowLevel::DesktopIcon))
}
