//! `fushi --bring <plan.json>`: copies folders from another computer's disk or an iPhone, as Greetings asked, in the
//! progress window. The plan is kept until its end was told, so a copy cut by a power failure or by Stop is offered
//! again when Fushi next starts (docs/linux-integration.md §18).

mod copy;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime};

use bk::trash;
use serde::{Deserialize, Serialize};

use crate::idevice::{self, Access};
use crate::localize::tr;
use crate::platform::{self, Volume, lock};
use crate::progress::{self, Job};
use crate::{format, quick_look, window};
use copy::{Choice, Copying, Found, Halt, Left, Source};

pub const ARGUMENT: &str = "--bring";
pub const PHONES: &str = "--phones";
// How old what a kept plan says is left may be when the power goes.
const KEPT_EVERY: Duration = Duration::from_secs(5);
// One copy at a time: two would make each other slower.
static TURN: Mutex<()> = Mutex::new(());

/// What `fushi --bring` is asked to copy.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Plan {
    /// The source's name, as the person chose it.
    name: String,
    from: Origin,
    items: Vec<Item>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    then: Option<Then>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Origin {
    /// A file system's UUID.
    Disk(String),
    /// An iPhone's UDID.
    Phone(String),
}

/// A folder of the source whose contents go into the folder `into`, or a file that goes there itself.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Item {
    from: String,
    into: PathBuf,
}

/// The button of the end: the app it starts.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Then {
    label: String,
    app: String,
}

impl Plan {
    fn parse(text: &str) -> Result<Plan, String> {
        let plan: Plan = serde_json::from_str(text).map_err(|error| error.to_string())?;
        let inside = |path: &str| {
            Path::new(path)
                .components()
                .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
        };
        let whole = |path: &Path| {
            path.is_absolute() && !path.components().any(|part| part == Component::ParentDir)
        };
        let (Origin::Disk(id) | Origin::Phone(id)) = &plan.from;
        if id.is_empty() || plan.items.is_empty() {
            return Err("nothing to copy from, or nothing to copy".to_owned());
        }
        match plan
            .items
            .iter()
            .find(|item| !inside(&item.from) || !whole(&item.into))
        {
            Some(item) => Err(format!(
                "“{}” must stay inside its disk, and “{}” be a whole path",
                item.from,
                item.into.display()
            )),
            None => Ok(plan),
        }
    }
}

/// A plan and how far its copy came, in a file of `platform::bring_dir`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Kept {
    plan: Plan,
    started: bool,
    copied: u64,
    /// 0 until it was counted.
    left: u64,
    /// What could not be read, once the copy ended and until the person was told.
    unread: Option<Vec<String>>,
}

impl Kept {
    fn new(plan: Plan) -> Kept {
        Kept {
            plan,
            started: false,
            copied: 0,
            left: 0,
            unread: None,
        }
    }

    fn read(file: &Path) -> io::Result<Kept> {
        Ok(serde_json::from_slice(&fs::read(file)?)?)
    }

    fn save(&self, file: &Path) -> io::Result<()> {
        ctappearance::replace_file(file, &serde_json::to_vec(self)?, 0o600)
    }

    // A copy goes on without its notes, as on a full disk; a cut then starts from the last ones.
    fn note(&self, file: &Path) {
        if let Err(error) = self.save(file) {
            eprintln!("fushi: {}: {error}", file.display());
        }
    }

    // The folder it goes to, or the nearest one there is before the copy makes it.
    fn icon(&self) -> PathBuf {
        copy::existing(&self.plan.items[0].into).to_path_buf()
    }

    fn unfinished(&self) -> String {
        tr!(
            "bring-unfinished",
            name = self.plan.name.clone(),
            size = match self.left {
                0 => "unknown".to_owned(),
                left => format::byte_count(left),
            }
        )
    }

    fn explain(&self, halt: Halt) -> String {
        let name = self.plan.name.clone();
        match halt {
            Halt::Stopped => self.unfinished(),
            Halt::Gone => tr!("bring-not-connected", name = name),
            Halt::Locked => tr!("bring-locked", name = name),
            Halt::NoRoom(missing) => {
                tr!(
                    "bring-no-room",
                    name = name,
                    size = format::byte_count(missing)
                )
            }
            Halt::Full => tr!("disk-full").to_owned(),
            Halt::Failed(error) => format!("{} ({error})", tr!("copy-failed")),
        }
    }
}

/// Takes the plan `file` as Fushi's own and deletes it, then has the session's Fushi copy it, or becomes it where no
/// service starts one. The exit status: 2 for a plan it refuses, which stays where it was.
pub fn hand_over(file: &Path) -> i32 {
    let plan = fs::read_to_string(file)
        .map_err(|error| error.to_string())
        .and_then(|text| Plan::parse(&text));
    let plan = match plan {
        Ok(plan) => plan,
        Err(error) => {
            eprintln!("fushi {ARGUMENT}: {}: {error}", file.display());
            return 2;
        }
    };
    let since_1970 = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let name = format!("{}-{}.json", since_1970.as_millis(), std::process::id());
    let kept = Kept::new(plan).save(&platform::bring_dir().join(name));
    if let Err(error) = kept {
        eprintln!("fushi {ARGUMENT}: {error}");
        return 1;
    }
    if let Err(error) = fs::remove_file(file) {
        eprintln!("fushi {ARGUMENT}: {}: {error}", file.display());
    }
    if platform::start_service() {
        return 0;
    }
    let started = std::env::current_exe().map(|fushi| {
        std::process::Command::new(fushi)
            .arg("--gapplication-service")
            .exec()
    });
    let (Ok(error) | Err(error)) = started;
    eprintln!("fushi {ARGUMENT}: {error}");
    1
}

/// The iPhones, iPads and iPods on USB as `fushi --phones` writes them; `bytes` is what their photos and videos take,
/// null while the device is locked or does not trust this computer.
pub fn phones() -> String {
    let phones: Vec<_> = idevice::on_usb()
        .into_iter()
        .map(|(phone, files)| {
            let bytes = files.and_then(|files| {
                let source = Source::Phone(RefCell::new(files));
                // Nothing lies inside a device file, so nothing counts as copied already.
                let found = copy::measure(&source, "DCIM", Path::new("/dev/null"), &|| true);
                found.ok().map(|found| found.bytes)
            });
            let name = [phone.name, phone.class, "iPhone".to_owned()]
                .into_iter()
                .find(|name| !name.is_empty());
            serde_json::json!({ "id": phone.udid, "name": name, "bytes": bytes })
        })
        .collect();
    serde_json::Value::from(phones).to_string()
}

/// Copies the plans in `platform::bring_dir`, and each one `hand_over` adds while Fushi runs.
pub fn serve() {
    let dir = platform::bring_dir();
    if let Err(error) = ctappearance::create_private_dir(&dir) {
        eprintln!("fushi: {}: {error}", dir.display());
        return;
    }
    let (sender, added) = mpsc::channel();
    let _watcher = platform::watch(vec![dir.clone()], move |_| {
        let _ = sender.send(());
    });
    let mut known = HashSet::new();
    loop {
        for file in plans(&dir) {
            if known.insert(file.clone()) {
                std::thread::spawn(move || run(&file));
            }
        }
        if added.recv().is_err() {
            return;
        }
    }
}

fn plans(dir: &Path) -> Vec<PathBuf> {
    let mut plans: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|file| {
            file.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    plans.sort();
    plans
}

// A new plan starts at once; one that was cut, or stops, waits for the person.
fn run(file: &Path) {
    let mut kept = match Kept::read(file) {
        Ok(kept) => kept,
        Err(error) => return eprintln!("fushi: {}: {error}", file.display()),
    };
    let mut halted = kept.started.then(|| kept.unfinished());
    while kept.unread.is_none() {
        if let Some(message) = halted.take()
            && !goes_on(&kept, message)
        {
            return;
        }
        let _turn = lock(&TURN);
        if let Err(halt) = bring(&mut kept, file) {
            halted = Some(kept.explain(halt));
        }
    }
    tell(&kept);
    let _ = fs::remove_file(unread_list());
    let _ = fs::remove_file(file);
}

fn goes_on(kept: &Kept, message: String) -> bool {
    let buttons = vec![
        ("not-now", tr!("not-now").to_owned()),
        ("resume", tr!("resume-copy").to_owned()),
    ];
    ask(None, message, kept.icon(), buttons, false).0 == "resume"
}

fn open(from: &Origin) -> Result<Source, Halt> {
    match from {
        Origin::Disk(uuid) => {
            let disk = platform::disk(uuid)
                .map_err(Halt::Failed)?
                .ok_or(Halt::Gone)?;
            let mounted = platform::mount_read_only(&disk).map_err(Halt::Failed)?;
            let root = fs::canonicalize(&mounted).map_err(Halt::Failed)?;
            let uuid = uuid.clone();
            let present = move || {
                platform::disk(&uuid)
                    .is_ok_and(|disk| disk.and_then(|disk| disk.path).as_ref() == Some(&mounted))
            };
            Ok(Source::Disk {
                root,
                present: Box::new(present),
            })
        }
        Origin::Phone(udid) => match idevice::Files::open(udid) {
            Ok(files) => Ok(Source::Phone(RefCell::new(files))),
            Err(error) => Err(match idevice::access_of(&error) {
                Access::Disconnected => Halt::Gone,
                Access::NotTrusted | Access::Locked => Halt::Locked,
                _ => Halt::Failed(error),
            }),
        },
    }
}

/// Copies what of the plan is not there yet, and keeps in `file` how far it came.
fn bring(kept: &mut Kept, file: &Path) -> Result<(), Halt> {
    kept.started = true;
    kept.note(file);
    let plan = kept.plan.clone();
    let source = open(&plan.from)?;

    let counting = progress::start(tr!("calculating-size").to_owned(), kept.icon());
    show_if_slow(&counting);
    let counted = count(&source, &plan, &|| !counting.stopped());
    progress::end(&counting);
    let folders = counted?;
    let total = folders.values().map(|left| left.bytes).sum();
    kept.left = total;
    let missing = copy::missing(folders.iter().map(|(into, left)| (*into, left.room)));
    if missing > 0 {
        return Err(Halt::NoRoom(missing));
    }
    kept.note(file);

    let job = progress::start(String::new(), kept.icon());
    job.set_total(total);
    show_if_slow(&job);
    let copied_before = kept.copied;
    let (done, noted) = (Cell::new(0u64), Cell::new(Instant::now()));
    let notes = RefCell::new(&mut *kept);
    let going = |bytes: u64| {
        done.set(done.get() + bytes);
        if noted.get().elapsed() >= KEPT_EVERY {
            noted.set(Instant::now());
            let mut kept = notes.borrow_mut();
            kept.copied = copied_before + done.get();
            kept.left = total.saturating_sub(done.get());
            kept.note(file);
        }
        job.advance(bytes)
    };
    let mut copying = Copying {
        source: &source,
        ask: &|found: &Found, target: &Path| progress::hold(&job, || conflict(found, target)),
        trash: &|item: &Path| trash::trash_item(item),
        going: &going,
        all: None,
        copied: 0,
        unread: Vec::new(),
    };
    let ended = plan.items.iter().try_for_each(|item| {
        job.set_title(title(&plan, item, folders[item.into.as_path()].files));
        copying.bring(&item.from, &item.into)
    });
    progress::end(&job);
    let (copied, unread) = (copying.copied, copying.unread);
    kept.copied = copied_before + copied;
    kept.left = total.saturating_sub(copied);
    if ended.is_ok() {
        let names = unread
            .iter()
            .map(|path| path.to_string_lossy().into_owned());
        kept.unread = Some(names.collect());
    }
    kept.note(file);
    ended
}

/// What is left to copy into each folder of the plan: the loose files of a disk are many items of one.
fn count<'a>(
    source: &Source,
    plan: &'a Plan,
    going: &dyn Fn() -> bool,
) -> Result<HashMap<&'a Path, Left>, Halt> {
    let mut folders: HashMap<&Path, Left> = HashMap::new();
    for item in &plan.items {
        let left = copy::measure(source, &item.from, &item.into, going)?;
        *folders.entry(&item.into).or_default() += left;
    }
    Ok(folders)
}

fn title(plan: &Plan, item: &Item, files: usize) -> String {
    let name = Path::new(&item.from).file_name().map_or_else(
        || plan.name.clone(),
        |name| name.to_string_lossy().into_owned(),
    );
    tr!(
        "copying-items",
        count = files,
        name = name,
        folder = platform::display_name(&item.into)
    )
}

/// Finder's question about a taken name, with Keep Both marked: nobody watches this copy, so Return never sends a file
/// to the Trash.
fn conflict(found: &Found, target: &Path) -> (Choice, bool) {
    let ours = target
        .symlink_metadata()
        .and_then(|item| item.modified())
        .ok();
    let age = match (ours, found.modified) {
        (Some(ours), Some(theirs)) if ours > theirs => "newer",
        (Some(ours), Some(theirs)) if ours < theirs => "older",
        _ => "same",
    };
    let name = target
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let message = tr!(
        "conflict-item",
        name = name,
        extension = "none",
        age = age,
        moving = "no"
    );
    let buttons = vec![
        ("skip", tr!("skip").to_owned()),
        ("stop", tr!("stop").to_owned()),
        ("replace", tr!("replace").to_owned()),
        ("keep-both", tr!("keep-both").to_owned()),
    ];
    let (answer, all) = ask(None, message, target.to_path_buf(), buttons, true);
    let choice = match answer {
        "skip" => Choice::Skip,
        "replace" => Choice::Replace,
        "keep-both" => Choice::KeepBoth,
        _ => Choice::Stop,
    };
    (choice, all)
}

/// Says that the copy ended, what it could not read, and what comes next: the plan's app, else ejecting the disk.
fn tell(kept: &Kept) {
    let unread = kept.unread.as_deref().unwrap_or_default();
    let disk = match (&kept.plan.then, &kept.plan.from) {
        (None, Origin::Disk(uuid)) => platform::disk(uuid)
            .ok()
            .flatten()
            .filter(|disk| disk.ejectable && disk.path.is_some()),
        _ => None,
    };
    let copied = tr!("bring-copied", size = format::byte_count(kept.copied));
    let message = match unread.len() {
        0 => copied,
        count => format!("{copied} {}", tr!("bring-unread", count = count)),
    };
    let next = match (&kept.plan.then, &disk) {
        (Some(then), _) => vec![("then", then.label.clone())],
        (None, Some(_)) => vec![
            ("eject", tr!("eject").to_owned()),
            ("ok", tr!("ok").to_owned()),
        ],
        (None, None) => vec![("ok", tr!("ok").to_owned())],
    };
    let which = (!unread.is_empty()).then(|| ("which", tr!("bring-which").to_owned()));
    let buttons: Vec<_> = which.into_iter().chain(next).collect();
    loop {
        let heading = Some(tr!("bring-done").to_owned());
        let answer = ask(
            heading,
            message.clone(),
            kept.icon(),
            buttons.clone(),
            false,
        )
        .0;
        let done = match (answer, &kept.plan.then, &disk) {
            ("which", ..) => show_unread(unread),
            ("then", Some(then), _) => launch(then),
            ("eject", _, Some(disk)) => eject(disk),
            _ => return,
        };
        match done {
            Ok(()) if answer != "which" => return,
            Ok(()) => {}
            Err(error) => notice(kept, error),
        }
    }
}

fn unread_list() -> PathBuf {
    platform::bring_dir().join(format!("{}.txt", tr!("bring-unread-list")))
}

// In Quick Look, which needs no other app: a new computer may have no text editor.
fn show_unread(unread: &[String]) -> io::Result<()> {
    let list = unread_list();
    ctappearance::replace_file(&list, format!("{}\n", unread.join("\n")).as_bytes(), 0o600)?;
    // No window's selection drives the panel, so its arrow keys step through nothing.
    window::on_ui(move |open_window| quick_look::show(open_window, u64::MAX, vec![list]));
    Ok(())
}

fn launch(then: &Then) -> io::Result<()> {
    let (sender, started) = mpsc::channel();
    let app = then.app.clone();
    window::on_ui(move |_| {
        let _ = sender.send(platform::launch_app(&app));
    });
    match started.recv() {
        Ok(true) => Ok(()),
        _ => Err(io::Error::new(io::ErrorKind::NotFound, then.app.clone())),
    }
}

// A disk with other mounted file systems stays on: only this one goes.
fn eject(disk: &Volume) -> io::Result<()> {
    platform::eject(disk, false, platform::disk_volumes(disk) > 1)
}

fn notice(kept: &Kept, error: io::Error) {
    let message = format!("{} ({error})", tr!("operation-failed"));
    let buttons = vec![("ok", tr!("ok").to_owned())];
    ask(None, message, kept.icon(), buttons, false);
}

/// Asks in the progress window and waits for the answer and its «Apply to all»; "stop" when the window closes first.
fn ask(
    heading: Option<String>,
    message: String,
    item: PathBuf,
    buttons: Vec<(&'static str, String)>,
    apply_all: bool,
) -> (&'static str, bool) {
    let (sender, answered) = mpsc::channel();
    window::on_ui(move |open_window| {
        progress::ask(progress::Question {
            heading,
            message,
            item,
            buttons,
            marked: true,
            apply_all,
            reply: Box::new(move |id, all| {
                let _ = sender.send((id, all));
            }),
        });
        progress::show(open_window);
    });
    answered.recv().unwrap_or(("stop", false))
}

fn show_if_slow(job: &Arc<Job>) {
    let job = job.clone();
    std::thread::spawn(move || {
        std::thread::sleep(progress::SHOWN_AFTER);
        if progress::listed(&job) {
            window::on_ui(progress::show);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAN: &str = r#"{"name": "Disco de Ana", "from": {"disk": "5e1f-22"},
        "items": [{"from": "home/ana/Documentos", "into": "/home/ana/Documents"}],
        "then": {"label": "Ver mis líneas", "app": "org.malaysia.Restore"}}"#;

    #[test]
    fn a_plan_reads_as_greetings_writes_it() {
        let plan = Plan::parse(PLAN).unwrap();
        assert_eq!(plan.from, Origin::Disk("5e1f-22".into()));
        assert_eq!(plan.items[0].into, Path::new("/home/ana/Documents"));
        assert_eq!(plan.then.unwrap().app, "org.malaysia.Restore");
        let phone = r#"{"name": "iPhone de Ana", "from": {"phone": "00008110"},
            "items": [{"from": "DCIM", "into": "/home/ana/Pictures/iPhone de Ana"}]}"#;
        let plan = Plan::parse(phone).unwrap();
        assert_eq!(plan.from, Origin::Phone("00008110".into()));
        assert_eq!(plan.then, None);
    }

    #[test]
    fn a_plan_that_leaves_its_disk_or_copies_nothing_is_refused() {
        for (is, was) in [
            ("home/ana/Documentos", "/home/ana/Documentos"),
            ("home/ana/Documentos", "home/ana/../../etc"),
            ("/home/ana/Documents", "Documents"),
            ("/home/ana/Documents", "/home/ana/../root"),
            ("5e1f-22", ""),
        ] {
            let plan = PLAN.replacen(&format!("\"{is}\""), &format!("\"{was}\""), 1);
            assert_ne!(plan, PLAN);
            assert!(Plan::parse(&plan).is_err(), "{was}");
        }
        let empty = r#"{"name": "a", "from": {"disk": "b"}, "items": []}"#;
        assert!(Plan::parse(empty).is_err());
    }

    #[test]
    fn a_kept_plan_comes_back_as_it_was_and_only_plans_are_listed() {
        let dir = std::env::temp_dir().join(format!("fushi-kept-{}", std::process::id()));
        let file = dir.join("2.json");
        let mut kept = Kept::new(Plan::parse(PLAN).unwrap());
        kept.started = true;
        (kept.copied, kept.left) = (7, 9);
        kept.unread = Some(vec!["home/ana/Documentos/cerrado.txt".into()]);
        kept.save(&file).unwrap();
        Kept::new(Plan::parse(PLAN).unwrap())
            .save(&dir.join("1.json"))
            .unwrap();
        fs::write(dir.join("Archivos.txt"), "x").unwrap();
        assert_eq!(Kept::read(&file).unwrap(), kept);
        assert_eq!(plans(&dir), [dir.join("1.json"), file]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_iphones_photos_go_on_where_a_pulled_cable_cut_them() {
        use idevice::fake::{self, Moment, UDID, Unplug};

        let _turn = lock(&fake::TURN);
        let dir = std::env::temp_dir().join(format!("fushi-photos-{}", std::process::id()));
        let into = dir.join("iPhone de Ana");
        let file = dir.join("1.json");
        let mut kept = Kept::new(Plan {
            name: "iPhone de Ana".into(),
            from: Origin::Phone(UDID.into()),
            items: vec![Item {
                from: "DCIM".into(),
                into: into.clone(),
            }],
            then: None,
        });
        fake::shared().unplug();
        assert_eq!(phones(), "[]");
        assert!(matches!(bring(&mut kept, &file), Err(Halt::Gone)));

        fake::plug(Moment::Copy, Unplug::Both);
        let listed: serde_json::Value = serde_json::from_str(&phones()).unwrap();
        let movie = 8 * (1 << 20);
        let all = serde_json::json!([{ "id": UDID, "name": "Fake iPhone", "bytes": 4096 + movie }]);
        assert_eq!(listed, all);
        assert!(matches!(bring(&mut kept, &file), Err(Halt::Gone)));
        assert_eq!((kept.copied, kept.left), (4096, movie));
        assert_eq!(Kept::read(&file).unwrap(), kept);
        assert!(!into.join("100APPLE/IMG_0002.MOV").exists());

        fake::plug(Moment::Never, Unplug::Both);
        bring(&mut kept, &file).unwrap();
        assert_eq!((kept.copied, kept.left), (4096 + movie, 0));
        assert_eq!(kept.unread, Some(Vec::new()));
        let mut names: Vec<_> = fs::read_dir(into.join("100APPLE"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["IMG_0001.JPG", "IMG_0002.MOV"]);
        fake::shared().unplug();
        fs::remove_dir_all(dir).unwrap();
    }
}
