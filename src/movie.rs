//! Quick Look's movie player: frames decoded in the thumbnail sandbox (`platform::play_video`), paced by their times
//! on a worker thread, with Finder's play/pause, playhead and times over the movie's foot (quick-look.md "Kinds").

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bk::app::{Publisher, use_published};
use bk::prelude::*;
use torin::prelude::Position;

use crate::localize::tr;
use crate::platform::{self, lock};
use crate::quick_look::fitted_size;

// shortcut: frames decode at most 960 pixels wide or high, enough for the panel at 1× and cheap to convert and pipe;
// decode at the panel's pixel size once full screen needs it sharp.
const MOVIE_PIXELS: u32 = 960;
// A paused worker looks for play, a seek or the panel closing this often.
const IDLE: Duration = Duration::from_millis(30);
// The controls' capsule over the movie's foot.
const CONTROLS_INSET: f32 = 12.0;
const PLAYHEAD_WIDTH: f32 = 240.0;
const CONTROLS_GAP: f32 = 10.0;
const CONTROLS_PADDING: f32 = 6.0;

/// The movie at `path` fitted in `area`, `poster` (its thumbnail: a PNG and its pixel size) shown until its first
/// frame or when it cannot play.
#[derive(PartialEq)]
pub struct Movie {
    pub path: PathBuf,
    pub poster: Option<(Vec<u8>, (u32, u32))>,
    pub area: (f32, f32),
}

// What the UI asks the worker.
struct Control {
    playing: bool,
    seek: Option<u64>,
    closed: bool,
}

// What the worker shows: `serial` changes with each frame, so most comparisons stop there.
#[derive(Clone, Default, PartialEq)]
struct Shown {
    serial: u64,
    frame: Option<(u32, u32, Bytes)>,
    at_us: u64,
    length_us: u64,
    playing: bool,
}

impl Component for Movie {
    fn render(&self) -> impl IntoElement {
        // Finder starts a movie when its panel opens.
        let control = use_hook(|| {
            Arc::new(Mutex::new(Control {
                playing: true,
                seek: None,
                closed: false,
            }))
        });
        let shown = use_published(Shown::default(), {
            let (path, control) = (self.path.clone(), control.clone());
            move |publisher| {
                std::thread::spawn(move || play(&path, &control, &publisher));
            }
        });
        use_drop({
            let control = control.clone();
            move || lock(&control).closed = true
        });
        // The playhead follows the movie; a value it did not write is the user's drag, a seek.
        let playhead = use_state(|| 0.0f32);
        let written = use_hook(|| Rc::new(Cell::new(0.0f32)));
        use_side_effect({
            let written = written.clone();
            move || {
                let shown = shown.read();
                let at = match shown.length_us {
                    0 => 0.0,
                    length => shown.at_us as f32 / length as f32,
                };
                written.set(at);
                let mut playhead = playhead;
                playhead.set_if_modified(at);
            }
        });
        use_side_effect({
            let (control, written) = (control.clone(), written.clone());
            move || {
                let wanted = *playhead.read();
                if wanted != written.get() {
                    written.set(wanted);
                    lock(&control).seek =
                        Some((f64::from(wanted) * shown.peek().length_us as f64) as u64);
                }
            }
        });
        let now = shown.read().clone();
        let picture = match (&now.frame, &self.poster) {
            (Some((wide, high, rgba)), _) => {
                let (width, height) = fitted_size((*wide, *high), self.area);
                Image::rgba(*wide, *high, rgba.clone())
                    .frame(width, height)
                    .into_element()
            }
            (None, Some((png, pixels))) => {
                let (width, height) = fitted_size(*pixels, self.area);
                Image::data(png.clone()).frame(width, height).into_element()
            }
            (None, None) => rect().into_element(),
        };
        let toggle = {
            let control = control.clone();
            move |_| {
                let mut control = lock(&control);
                control.playing = !control.playing;
            }
        };
        let button = match now.playing {
            true => IconButton::new(Symbol::Pause, tr!("quick-look-pause")),
            false => IconButton::new(Symbol::Play, tr!("quick-look-play")),
        };
        let controls = rect()
            .position(Position::new_absolute().left(0.0).bottom(CONTROLS_INSET))
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .main_align(Alignment::Center)
            .child(
                HStack::new()
                    .spacing(CONTROLS_GAP)
                    .cross_align(Alignment::Center)
                    .padding(CONTROLS_PADDING)
                    .child(button.on_press(toggle))
                    .child(Text::new(clock(now.at_us)))
                    .child(
                        Slider::new(tr!("quick-look-playhead"), playhead)
                            .continuous(false)
                            .style(|style| SliderStyle {
                                width: PLAYHEAD_WIDTH,
                                ..style
                            }),
                    )
                    .child(Text::new(tr!(
                        "quick-look-remaining",
                        time = clock(now.length_us.saturating_sub(now.at_us))
                    )))
                    .glass_effect(Glass::REGULAR, Shape::Capsule),
            );
        rect()
            .expanded()
            .center()
            .child(picture)
            .maybe_child((now.length_us > 0).then_some(controls))
    }
}

// The worker: opens the movie at `start`, shows each frame at its time, and reopens it where a seek asks.
fn play(path: &std::path::Path, control: &Mutex<Control>, publisher: &Publisher<Shown>) {
    let mut shown = Shown::default();
    let mut start = 0;
    'open: loop {
        let Some((length, frames)) = platform::play_video(path, MOVIE_PIXELS, start) else {
            return;
        };
        shown.length_us = length;
        // The time origin: when the first frame since play showed, and its time.
        let mut origin: Option<(Instant, u64)> = None;
        let mut fresh = true;
        for frame in frames {
            loop {
                let mut asked = lock(control);
                if asked.closed {
                    return;
                }
                if let Some(at) = asked.seek.take() {
                    start = at;
                    continue 'open;
                }
                shown.playing = asked.playing;
                // A seek while paused still shows the frame it lands on.
                if asked.playing || fresh {
                    break;
                }
                drop(asked);
                origin = None;
                std::thread::sleep(IDLE);
            }
            let (when, from) = *origin.get_or_insert((Instant::now(), frame.time_us));
            let due = when + Duration::from_micros(frame.time_us.saturating_sub(from));
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            fresh = false;
            shown.serial += 1;
            shown.at_us = frame.time_us.min(length);
            shown.frame = Some((frame.width, frame.height, Bytes::from(frame.rgba)));
            publisher.send(shown.clone());
        }
        // At the end the movie pauses; play starts it over, a seek goes there.
        lock(control).playing = false;
        shown.playing = false;
        shown.serial += 1;
        publisher.send(shown.clone());
        loop {
            std::thread::sleep(IDLE);
            let mut asked = lock(control);
            if asked.closed {
                return;
            }
            if let Some(at) = asked.seek.take() {
                start = at;
                continue 'open;
            }
            if asked.playing {
                start = 0;
                continue 'open;
            }
        }
    }
}

// A time as Finder's player writes it: minutes and seconds, hours when the movie has them.
fn clock(us: u64) -> String {
    let seconds = us / 1_000_000;
    match seconds / 3600 {
        0 => format!("{}:{:02}", seconds / 60, seconds % 60),
        hours => format!("{hours}:{:02}:{:02}", seconds / 60 % 60, seconds % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn clock_writes_minutes_and_seconds_and_hours_past_one() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(65_400_000), "1:05");
        assert_eq!(clock(3_725_000_000), "1:02:05");
    }
}
