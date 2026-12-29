//! The folder window navigates in each view without a crash: BK bd7b9450's hook panic came at the first navigation.

use std::fs;

use bk::prelude::*;
use bk::testing::TestWindow;
use torin::prelude::Size2D;

use crate::localize::tr;
use crate::location::Location;
use crate::menus::{
    AS_COLUMNS, AS_GALLERY, AS_ICONS, AS_LIST, BACK, ENCLOSING_FOLDER, FORWARD, TOGGLE_PATH_BAR,
};
use crate::window::{FinderWindow, Open};

// One folder window per test binary: two on parallel test threads abort in AppKit on macOS (a foreign exception).
#[test]
fn a_first_run_hides_the_path_bar_and_each_view_goes_up_back_and_forward_without_a_crash() {
    let folder = std::env::temp_dir().join(format!("fushi-smoke-{}", std::process::id()));
    fs::create_dir_all(folder.join("inner")).unwrap();
    fs::write(folder.join("note.txt"), "note").unwrap();
    let open = Open::at(Location::Local(folder.clone()), Vec::new());
    let app = Application::new(crate::ID)
        .window("Fushi", move || FinderWindow(Some(open.clone())))
        .options(|window| window.window_style(WindowStyle::HiddenTitleBar));
    // Before the app runs, its settings live in memory only: this window is a first run.
    // Wide enough for the toolbar's four view segments, which follow each view command of the walk below.
    let mut window = TestWindow::new(app, Size2D::new(1100.0, 436.0));
    let shows = |window: &TestWindow, role, label: &str| {
        window
            .runner
            .find(|_, element| {
                let node = &element.accessibility().builder;
                (node.role() == role && node.label() == Some(label)).then_some(())
            })
            .is_some()
    };
    assert!(shows(&window, AccessibilityRole::TabList, tr!("view")));
    let path = tr!("path").to_string();
    let path_bar = |window: &TestWindow| shows(window, AccessibilityRole::Navigation, &path);
    assert!(!path_bar(&window));
    window.perform(TOGGLE_PATH_BAR.id);
    assert!(path_bar(&window));
    for view in [AS_ICONS, AS_LIST, AS_COLUMNS, AS_GALLERY] {
        window.perform(view.id);
        for step in [ENCLOSING_FOLDER, BACK, FORWARD, BACK] {
            window.perform(step.id);
        }
    }
    // Tab stays in the list, where it picks the next name as Finder's, and does not walk on: `Table::tab_selects`.
    window.perform(AS_LIST.id);
    let list = window.runner.find(|_, element| {
        let list = element.accessibility();
        (list.builder.role() == AccessibilityRole::Tree).then_some(list.a11y_id)
    });
    // The list takes the default focus two frames after it mounts.
    for _ in 0..2 {
        window.runner.sync_and_update();
    }
    assert_eq!(Some(window.runner.sync_and_update().focus), list.flatten());
    window.runner.press_key(Key::Named(NamedKey::Tab));
    assert_eq!(Some(window.runner.sync_and_update().focus), list.flatten());
    // The gallery picks the next name itself, and Tab does not walk on from it either.
    window.perform(AS_GALLERY.id);
    for _ in 0..2 {
        window.runner.sync_and_update();
    }
    let gallery = window.runner.sync_and_update().focus;
    assert_ne!(Some(gallery), list.flatten());
    window.runner.press_key(Key::Named(NamedKey::Tab));
    assert_eq!(window.runner.sync_and_update().focus, gallery);
    let _ = fs::remove_dir_all(folder);
}
