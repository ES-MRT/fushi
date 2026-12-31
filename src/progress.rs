use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bk::app::{Shortcut, use_menu_action};
use bk::main_menu::{use_menu_enabled, use_menu_label};
use bk::platform::WindowControls;
use bk::prelude::*;
use torin::prelude::{Gaps, Position};

use crate::localize::tr;
use crate::menus::SHOW_PROGRESS_WINDOW;
use crate::platform::lock;
use crate::{format, icons, panels, tags};

pub const PROGRESS_ID: &str = "progress";
/// Finder opens its progress window for an operation that is still running after this long.
pub const SHOWN_AFTER: Duration = Duration::from_secs(1);
/// How long the window stays once nothing is left, for an operation that chains another; the window is empty by then.
const CLOSED_AFTER: Duration = Duration::from_millis(300);

/// The value of the progress window: one window lists every operation under way, as Finder's.
#[derive(Clone, PartialEq)]
pub struct Progress;

/// One operation under way on a thread: its title, bytes done of the total, and whether Stop was pressed.
pub struct Job {
    title: Mutex<String>,
    item: PathBuf,
    started: Instant,
    /// How long it waited for answers.
    held: Mutex<Duration>,
    done: AtomicU64,
    total: AtomicU64,
    stopped: AtomicBool,
    /// Finder's «Preparando …» heading, shown until the work has counted its bytes.
    preparing: Mutex<Option<String>>,
    /// The item it is writing now, which draws the pie on its icon.
    target: Mutex<Option<PathBuf>>,
}

static JOBS: Mutex<Vec<Arc<Job>>> = Mutex::new(Vec::new());

/// A question an operation waits on, asked in the progress window as Finder asks a name conflict there.
pub struct Question {
    /// Good news over the message, in bold: the row then has no alert badge.
    pub heading: Option<String>,
    pub message: String,
    pub item: PathBuf,
    /// Answer ids and labels, left to right; the last is the default.
    pub buttons: Vec<(&'static str, String)>,
    /// Whether the last button is drawn as the default and takes Return.
    pub marked: bool,
    /// Whether «Aplicar a todo» shows, for the items still to go.
    pub apply_all: bool,
    /// Takes the chosen id and «Aplicar a todo»; "stop" when the window closes first.
    pub reply: Box<dyn Fn(&'static str, bool)>,
}

thread_local! {
    static QUESTIONS: RefCell<Vec<Rc<Question>>> = const { RefCell::new(Vec::new()) };
}

pub fn ask(question: Question) {
    QUESTIONS.with(|questions| questions.borrow_mut().push(Rc::new(question)));
}

fn answer(question: &Rc<Question>, id: &'static str, all: bool) {
    QUESTIONS.with(|questions| {
        questions
            .borrow_mut()
            .retain(|asked| !Rc::ptr_eq(asked, question))
    });
    (question.reply)(id, all);
}

/// Lists a new operation; it stays listed until `end`.
pub fn start(title: String, item: PathBuf) -> Arc<Job> {
    let job = Arc::new(Job {
        title: Mutex::new(title),
        item,
        started: Instant::now(),
        held: Mutex::default(),
        done: AtomicU64::new(0),
        total: AtomicU64::new(0),
        stopped: AtomicBool::new(false),
        preparing: Mutex::new(None),
        target: Mutex::new(None),
    });
    lock(&JOBS).push(job.clone());
    job
}

pub fn end(job: &Arc<Job>) {
    lock(&JOBS).retain(|listed| !Arc::ptr_eq(listed, job));
}

/// Takes `job` off the list while `wait` waits for an answer, and out of its time: a question left for hours does not
/// make the rest look slow.
pub fn hold<T>(job: &Arc<Job>, wait: impl FnOnce() -> T) -> T {
    let since = Instant::now();
    end(job);
    let answer = wait();
    *lock(&job.held) += since.elapsed();
    lock(&JOBS).push(job.clone());
    answer
}

pub fn show(open_window: &OpenWindowAction) {
    if !panels::is_open(PROGRESS_ID) {
        open_window.open_value(Progress);
    }
}

/// How far the job writing `path` has come, for the pie Finder draws on an item while it is copied in.
pub fn incoming(path: &Path) -> Option<f32> {
    lock(&JOBS).iter().find_map(|job| {
        let target = lock(&job.target);
        let total = job.total.load(Ordering::Relaxed).max(1);
        (target.as_deref() == Some(path))
            .then(|| (job.done.load(Ordering::Relaxed) as f32 / total as f32).min(1.0))
    })
}

/// A pie `done` full (0 to 1) inside a ring, as SVG, for `bk::symbol::overlay_image`.
pub fn pie(done: f32) -> String {
    let angle = done.clamp(0.0, 0.999) * std::f32::consts::TAU;
    let (x, y) = (50.0 + 40.0 * angle.sin(), 50.0 - 40.0 * angle.cos());
    let large = u8::from(angle > std::f32::consts::PI);
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><circle cx="50" cy="50" r="46" fill="none" stroke="black" stroke-width="6"/><path d="M50 50 L50 10 A40 40 0 {large} 1 {x:.1} {y:.1} Z" fill="black"/></svg>"#
    )
}

pub fn listed(job: &Arc<Job>) -> bool {
    lock(&JOBS).iter().any(|listed| Arc::ptr_eq(listed, job))
}

impl Job {
    pub fn set_title(&self, title: String) {
        *lock(&self.title) = title;
    }

    fn elapsed(&self) -> Duration {
        self.started.elapsed().saturating_sub(*lock(&self.held))
    }

    /// Shows `heading` while the work counts what it has to do; `set_total` ends it.
    pub fn prepare(&self, heading: String) {
        *lock(&self.preparing) = Some(heading);
    }

    pub fn set_total(&self, bytes: u64) {
        self.total.store(bytes, Ordering::Relaxed);
        *lock(&self.preparing) = None;
    }

    pub fn set_target(&self, path: Option<PathBuf>) {
        *lock(&self.target) = path;
    }

    fn preparing(&self) -> Option<String> {
        lock(&self.preparing).clone()
    }

    /// Counts `bytes` done; false once Stop was pressed, so the work ends there.
    pub fn advance(&self, bytes: u64) -> bool {
        self.done.fetch_add(bytes, Ordering::Relaxed);
        !self.stopped.load(Ordering::Relaxed)
    }

    /// Grows the total once more work is known: a paste measures each item as its turn comes.
    pub fn grow_total(&self, bytes: u64) {
        self.total.fetch_add(bytes, Ordering::Relaxed);
        *lock(&self.preparing) = None;
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }
}

/// Finder's line under the bar: "^0 of ^1 – ^2" (PW3), with the time left once there is enough to guess it.
pub fn status(done: u64, total: u64, elapsed: Duration) -> String {
    let (done, total, left) = (
        format::byte_count(done),
        format::byte_count(total),
        remaining(done, total, elapsed),
    );
    match left {
        Some(left) => tr!(
            "progress-status",
            done = done,
            total = total,
            left = time_left(left)
        ),
        None => tr!("progress-estimating", done = done, total = total),
    }
}

fn remaining(done: u64, total: u64, elapsed: Duration) -> Option<Duration> {
    if done == 0 || elapsed < Duration::from_secs(2) {
        return None;
    }
    let rate = done as f64 / elapsed.as_secs_f64();
    Some(Duration::from_secs_f64(
        total.saturating_sub(done) as f64 / rate,
    ))
}

/// Finder's rounded time left (U20–U26).
fn time_left(left: Duration) -> String {
    let seconds = left.as_secs();
    match seconds {
        // Finder reads «Menos de un minuto» (U22) even with seconds left.
        0..=59 => tr!("less-than-a-minute").to_owned(),
        60..=89 => tr!("about-a-minute").to_owned(),
        90..=3299 => tr!("about-minutes", count = seconds.div_ceil(60)),
        3300..=5399 => tr!("about-an-hour").to_owned(),
        _ => tr!("about-hours", count = seconds.div_ceil(3600)),
    }
}

#[derive(PartialEq)]
pub struct ProgressWindow;

impl Component for ProgressWindow {
    fn render(&self) -> impl IntoElement {
        panels::use_panel(PROGRESS_ID);
        let listed = lock(&JOBS).clone();
        let controls = WindowControls::get();
        use_hook(move || controls.set_title(tr!("progress-title")));
        let dismiss = use_dismiss_window();
        use_drop(|| {
            let waiting = QUESTIONS.with(|questions| questions.borrow().clone());
            waiting
                .iter()
                .for_each(|question| answer(question, "stop", false));
        });
        let questions = QUESTIONS.with(|questions| questions.borrow().clone());
        // Finder's window goes away once its last operation ends; one opened from the menu stays until then. It waits a
        // moment, as an ended copy may still report an error here. Cells, not states: the timeline redraws anyway, and
        // a state written while the window closes panics.
        let (had_work, idle_since) = use_hook(|| {
            (
                Rc::new(Cell::new(false)),
                Rc::new(Cell::new(None::<Instant>)),
            )
        });
        let busy = !listed.is_empty() || !questions.is_empty();
        had_work.set(had_work.get() || busy);
        // Opened from the menu with nothing under way, it only waits for the first operation.
        let every = if had_work.get() { 100 } else { 1000 };
        use_timeline(true, Duration::from_millis(every));
        match (busy, idle_since.get()) {
            (true, _) => idle_since.set(None),
            (false, None) if had_work.get() => idle_since.set(Some(Instant::now())),
            (false, Some(since)) if since.elapsed() >= CLOSED_AFTER => dismiss.dismiss(),
            _ => {}
        }
        use_menu_enabled(SHOW_PROGRESS_WINDOW.id, true);
        use_menu_label(SHOW_PROGRESS_WINDOW.id, tr!("hide-progress-window"));
        use_menu_action(move |id| {
            if id == SHOW_PROGRESS_WINDOW.id {
                dismiss.dismiss();
            }
        });
        // The newest operation on top, as Finder lists them.
        let rows = listed.into_iter().rev().map(|job| {
            let (done, total) = (
                job.done.load(Ordering::Relaxed),
                job.total.load(Ordering::Relaxed),
            );
            // A job that cannot count its bytes (expanding an archive), or is still counting them, shows a moving bar
            // and no line.
            let preparing = job.preparing();
            let title = preparing
                .clone()
                .unwrap_or_else(|| lock(&job.title).clone());
            let bar = match (total, &preparing) {
                (0, _) | (_, Some(_)) => ProgressView::indeterminate(title.clone()),
                (total, None) => {
                    ProgressView::determinate(title.clone(), done as f32 / total as f32)
                }
            };
            let line = match (job.stopped(), total) {
                (true, _) => tr!("stopping").to_owned(),
                _ if preparing.is_some() => String::new(),
                (false, 0) => String::new(),
                (false, total) => status(done, total, job.elapsed()),
            };
            let stop = job.clone();
            let icon = icons::icon(&job.item, ASKED_ICON)
                .map_or_else(|| Image::system(Symbol::Document), Image::data)
                .size(ASKED_ICON);
            let details = VStack::new()
                .width(Size::flex(1.0))
                .cross_align(Alignment::Start)
                .spacing(4.0)
                .child(Text::new(title).line_limit(1))
                .child(
                    HStack::new()
                        .width(Size::fill())
                        .spacing(8.0)
                        .child(rect().width(Size::flex(1.0)).child(bar))
                        .child(
                            IconButton::new(Symbol::XMarkCircleFill, tr!("stop-button"))
                                .on_press(move |_| stop.stopped.store(true, Ordering::Relaxed)),
                        ),
                )
                .child(
                    Text::new(line)
                        .font(FOOTNOTE)
                        .foreground_style(ShapeStyle::Role(Role::SecondaryLabel)),
                );
            HStack::new()
                .width(Size::fill())
                .spacing(10.0)
                .child(icon)
                .child(details)
                .into_element()
        });
        // Finder's window is 404 pt wide and as tall as its rows (docs/finder-behavior: «Copiar» window).
        let width = match questions.iter().any(|question| question.marked) {
            true => MARKED_WIDTH,
            false => WINDOW_WIDTH,
        };
        VStack::new()
            .width(Size::px(width))
            .padding(Gaps::new_all(16.0))
            .spacing(16.0)
            .children(
                questions
                    .into_iter()
                    .map(|question| Asked(question).into_element()),
            )
            .children(rows)
    }
}

const WINDOW_WIDTH: f32 = 404.0;
// Room for four answers with Keep Both marked: in Spanish they pass Finder's width.
const MARKED_WIDTH: f32 = 440.0;

// docs/finder-behavior: Finder's conflict row in its «Copiar» window, a 34 pt item icon with an 18 pt alert badge.
const ASKED_ICON: f32 = 34.0;
const ASKED_BADGE: f32 = 18.0;

/// One question's row: the item's icon with the alert badge, the message, and the answers in a row.
struct Asked(Rc<Question>);

impl PartialEq for Asked {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Component for Asked {
    fn render(&self) -> impl IntoElement {
        let all = use_state(|| false);
        let question = self.0.clone();
        let icon = icons::icon(&question.item, ASKED_ICON)
            .map_or_else(|| Image::system(Symbol::Document), Image::data)
            .size(ASKED_ICON);
        let badge = Image::system(Symbol::ExclamationMarkTriangleFill)
            .color(tags::TagColor::Yellow.rgba())
            .size(ASKED_BADGE);
        let buttons = question.buttons.iter().map(|(id, label)| {
            let (question, id) = (question.clone(), *id);
            let marked =
                question.marked && (question.buttons.last()).is_some_and(|(last, _)| *last == id);
            Button::new(label.clone())
                .maybe(marked, |button| {
                    button
                        .style(ButtonStyle::bordered_prominent)
                        .keyboard_shortcut(Shortcut::DEFAULT_ACTION)
                })
                .on_press(move |_| answer(&question, id, *all.peek()))
                .into_element()
        });
        HStack::new()
            .width(Size::fill())
            .spacing(10.0)
            .child(
                rect()
                    .width(Size::px(ASKED_ICON))
                    .height(Size::px(ASKED_ICON))
                    .child(icon)
                    .maybe_child(question.heading.is_none().then(|| {
                        rect()
                            .position(
                                Position::new_absolute()
                                    .left(ASKED_ICON - ASKED_BADGE)
                                    .top(ASKED_ICON - ASKED_BADGE),
                            )
                            .child(badge)
                    })),
            )
            .child(
                VStack::new()
                    .width(Size::flex(1.0))
                    .spacing(10.0)
                    .cross_align(Alignment::Start)
                    .maybe_child(
                        (question.heading.clone()).map(|heading| Text::new(heading).font(HEADLINE)),
                    )
                    .child(Text::new(question.message.clone()))
                    // On its own line: beside four buttons it does not fit.
                    .maybe_child(
                        question
                            .apply_all
                            .then(|| Checkbox::new(tr!("apply-to-all"), all)),
                    )
                    .child(
                        HStack::new()
                            .width(Size::fill())
                            .spacing(6.0)
                            .cross_align(Alignment::Center)
                            .child(rect().width(Size::flex(1.0)))
                            .children(buttons),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_left_waits_two_seconds_then_follows_the_rate() {
        assert_eq!(remaining(10, 100, Duration::from_secs(1)), None);
        assert_eq!(remaining(0, 100, Duration::from_secs(5)), None);
        assert_eq!(
            remaining(50, 100, Duration::from_secs(10)),
            Some(Duration::from_secs(10))
        );
    }

    #[test]
    fn incoming_reports_the_fraction_of_the_item_being_written() {
        let job = start("x".into(), PathBuf::new());
        job.set_total(100);
        job.advance(25);
        job.set_target(Some(PathBuf::from("/dest/a")));
        assert_eq!(incoming(Path::new("/dest/a")), Some(0.25));
        assert_eq!(incoming(Path::new("/dest/b")), None);
        end(&job);
        assert!(pie(0.75).contains("A40 40 0 1 1"));
    }

    #[test]
    fn a_job_reads_preparing_until_it_has_counted() {
        let job = start("Copiando".into(), PathBuf::new());
        job.prepare("Preparando".into());
        assert_eq!(job.preparing().as_deref(), Some("Preparando"));
        job.set_total(10);
        assert_eq!(job.preparing(), None);
        end(&job);
    }

    #[test]
    fn a_stopped_job_asks_the_work_to_end() {
        let job = start("x".into(), PathBuf::new());
        assert!(job.advance(5));
        job.stopped.store(true, Ordering::Relaxed);
        assert!(!job.advance(5));
        assert_eq!(job.done.load(Ordering::Relaxed), 10);
        end(&job);
    }

    #[test]
    fn return_gives_the_last_answer_only_where_it_is_marked() {
        thread_local! {
            static ANSWER: Cell<Option<&'static str>> = const { Cell::new(None) };
        }
        for (marked, answer) in [(true, Some("keep-both")), (false, None)] {
            ANSWER.set(None);
            ask(Question {
                heading: None,
                message: "¿Quieres reemplazarlo?".into(),
                item: std::env::temp_dir(),
                buttons: ["replace", "keep-both"]
                    .map(|id| (id, id.to_owned()))
                    .into(),
                marked,
                apply_all: false,
                reply: Box::new(|id, _| ANSWER.set(Some(id))),
            });
            let app = Application::new(crate::ID).window("Copiar", || ProgressWindow);
            let size = torin::prelude::Size2D::new(WINDOW_WIDTH, 200.0);
            let mut window = bk::testing::TestWindow::new(app, size);
            window.runner.sync_and_update();
            window.runner.press_key(Key::Named(NamedKey::Enter));
            assert_eq!(ANSWER.get(), answer);
        }
    }
}
