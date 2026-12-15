use serde::{Deserialize, Serialize};

use crate::location::Location;

/// A pane of the Split View, a Linux extra (docs/split-view.md): A is the left one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaneId {
    #[default]
    A,
    B,
}

const MIN_RATIO: f32 = 0.2;
const MAX_RATIO: f32 = 0.8;

/// The left pane's share of the width, held within 20–80 % so neither pane vanishes.
pub fn clamped(ratio: f32) -> f32 {
    match ratio.is_finite() {
        true => ratio.clamp(MIN_RATIO, MAX_RATIO),
        false => 0.5,
    }
}

/// What the windows keep of their Split View between launches (app storage `split`); whether it shows is each window's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Split {
    pub ratio: f32,
    /// Where the right pane is; it keeps its folder while the split is hidden.
    pub right: Option<Location>,
}

impl Default for Split {
    fn default() -> Self {
        Self {
            ratio: 0.5,
            right: None,
        }
    }
}

/// The pane a window's toolbar, menus and keys act on, and whether the change asks to swap the panes' places
/// in the window's state: the window keeps one live set of state, the active pane's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Focus {
    pub active: PaneId,
}

impl Focus {
    /// Makes `pane` active while the split shows; true when the panes must trade places.
    pub fn focus(&mut self, pane: PaneId, shown: bool) -> bool {
        let swaps = shown && pane != self.active;
        if swaps {
            self.active = pane;
        }
        swaps
    }

    /// F3: shows or hides the split; hiding while the right pane is active swaps first (`hiding`).
    pub fn toggled(&mut self, shown: &mut bool) -> bool {
        let swaps = *shown && self.hiding();
        *shown = !*shown;
        swaps
    }

    /// Before the split hides, the left pane takes the window back, as it drives the title; true when that swaps.
    pub fn hiding(&mut self) -> bool {
        let swaps = self.active == PaneId::B;
        self.active = PaneId::A;
        swaps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ratio_stays_within_twenty_and_eighty_percent() {
        assert_eq!(clamped(0.05), 0.2);
        assert_eq!(clamped(0.95), 0.8);
        assert_eq!(clamped(0.5), 0.5);
        assert_eq!(clamped(f32::NAN), 0.5);
    }

    #[test]
    fn focus_switches_only_while_the_split_shows() {
        let mut focus = Focus::default();
        assert!(!focus.focus(PaneId::B, false));
        assert_eq!(focus.active, PaneId::A);
        assert!(focus.focus(PaneId::B, true));
        assert_eq!(focus.active, PaneId::B);
        assert!(!focus.focus(PaneId::B, true));
        assert!(focus.hiding());
        assert_eq!(focus.active, PaneId::A);
        assert!(!focus.hiding());
    }

    #[test]
    fn hiding_the_split_gives_the_window_back_to_the_left_pane() {
        let (mut shown, mut focus) = (true, Focus { active: PaneId::B });
        assert!(focus.toggled(&mut shown));
        assert!(!shown);
        assert_eq!(focus.active, PaneId::A);
        assert!(!focus.toggled(&mut shown));
        assert!(shown);
    }
}
