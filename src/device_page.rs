//! Finder's device page (docs/ios-devices.md): the header with the device's name, model, capacity and battery, the
//! tabs, the General tab's Software, Backups and Options, and the storage bar with Sync. The window shows it at a
//! device's root; Get Info on the root opens it in a window of its own.

use bk::choices::RadioGroup;
use bk::platform::WindowControls;
use bk::prelude::*;
use torin::prelude::{Content, Gaps};

use crate::format;
use crate::idevice::{self, Phone};
use crate::localize::tr;
use crate::location::{Location, Remote};

/// The value a device page window opens with: the device's UDID.
#[derive(Clone, Debug, PartialEq)]
pub struct DevicePage(pub String);

#[derive(PartialEq)]
pub struct DevicePageWindow(pub String);

impl Component for DevicePageWindow {
    fn render(&self) -> impl IntoElement {
        let phones = crate::live::use_phones(true);
        // Finder titles the page with the device's name.
        let (controls, udid) = (WindowControls::get(), self.0.clone());
        use_side_effect(move || {
            if let Some(phone) = phones.read().iter().find(|phone| phone.udid == udid) {
                controls.set_title(phone.name.clone());
            }
        });
        let open_window = use_open_window();
        DeviceView(
            self.0.clone(),
            Callback::new(move |folder| {
                open_window.open_value(crate::window::Open::at(folder, Vec::new()))
            }),
        )
    }
}

/// The page of the device with this UDID; the Files tab opens a device folder through the callback.
#[derive(PartialEq)]
pub struct DeviceView(pub String, pub Callback<Location, ()>);

/// What the Files tab lists: the apps that share files, and the media folders (a Linux extra).
type Shared = Option<(Result<Vec<(String, String)>, String>, Vec<String>)>;

// Finder's header glyph and the width of the label column, in points.
const GLYPH: f32 = 40.0;
const LABELS: f32 = 130.0;
// Finder's form is about 680 points wide; a narrower window narrows it, and a row's trailing button then goes
// under its text instead of being clipped.
const CONTENT: f32 = 680.0;
const WIDE_ROW: f32 = 470.0;
// The tabs and the longest option need this much; a narrower window scrolls the page sideways instead of clipping.
const NARROWEST: f32 = 640.0;

// Whether a setting of the device is another than the one the page follows: only then its own box moves, and what the
// person marked in the others stays.
fn changed(
    known: Option<idevice::Settings>,
    now: idevice::Settings,
    setting: fn(&idevice::Settings) -> bool,
) -> bool {
    known.is_none_or(|known| setting(&known) != setting(&now))
}

fn label(text: String) -> Element {
    Text::new(text)
        .font(Font {
            weight: 600,
            ..SUBHEADLINE
        })
        .text_align(TextAlign::End)
        .width(Size::px(LABELS))
        .into_element()
}

fn note(text: String) -> Text {
    Text::new(text)
        .font(FOOTNOTE)
        .foreground_style(ShapeStyle::Role(Role::SecondaryLabel))
}

// One section of a tab: its label on the left, its rows on the right, as Finder's form.
fn section(width: f32, title: String, rows: Vec<Element>) -> Element {
    HStack::new()
        .spacing(12.0)
        .cross_align(Alignment::Start)
        .child(label(title))
        .child(
            VStack::new()
                .spacing(10.0)
                .cross_align(Alignment::Start)
                .width(Size::px(width - LABELS - 12.0))
                .children(rows),
        )
        .into_element()
}

impl Component for DeviceView {
    fn render(&self) -> impl IntoElement {
        let phones = crate::live::use_phones(true);
        let phone = phones
            .read()
            .iter()
            .find(|phone| phone.udid == self.0)
            .cloned();
        let tab = use_state(|| 0usize);
        let insets = use_safe_area_insets();
        let mut area = use_state(|| CONTENT + 48.0);
        let states = States {
            place: use_state(|| 0),
            encrypt: use_state(|| false),
            wifi: use_state(|| false),
            synced: use_state(|| false),
            bitrate: use_app_storage("device_bitrate", 0usize),
            convert: use_app_storage("device_convert", false),
            prefer_sd: use_app_storage("device_prefer_sd", false),
            auto_sync: use_app_storage("device_auto_sync", false),
            manual: use_app_storage("device_manual", false),
            checks: use_state(|| 0u32),
            restores: use_state(|| 0u32),
            backups: use_state(|| 0u32),
        };
        // Back Up Now runs the backup in this task, with a row in the progress window.
        let backing_up = use_task(
            (self.0.clone(), *states.backups.read()),
            None,
            |(udid, backups)| (backups > 0).then(|| (backups, back_up(&udid))),
        );
        // The last backup's result stays until the next one ends.
        let backed_up = (backing_up.read().clone())
            .filter(|(backup, _)| *backup == *states.backups.read())
            .map(|(_, result)| result);
        // A backup the device left shows Finder's alert over the page's disconnected state, once per backup.
        let lost = match &backed_up {
            Some(Err(message)) if !message.is_empty() => Some(message.clone()),
            _ => None,
        };
        let mut lost_shown = use_state(|| false);
        let mut lost_for = use_state(|| 0u32);
        if lost.is_some() && *lost_for.peek() != *states.backups.peek() {
            lost_for.set(*states.backups.peek());
            lost_shown.set(true);
        }
        let files = use_task((self.0.clone(), *tab.read() == 5), None, |(udid, shown)| {
            shown.then(|| {
                let apps = idevice::shared_apps(&udid).map_err(|error| error.to_string());
                let folders = idevice::list(&udid, "/")
                    .map(|entries| {
                        entries
                            .into_iter()
                            .filter(|entry| entry.info.is_dir && !entry.name.starts_with('.'))
                            .map(|entry| entry.name)
                            .collect()
                    })
                    .unwrap_or_default();
                (apps, folders)
            })
        });
        // The boxes follow the device's own settings, which are read after the page opens; Show when on Wi-Fi writes its
        // own only when the person changes it.
        let mut synced = use_state(|| None::<idevice::Settings>);
        let settings = phone.as_ref().map(|phone| phone.settings);
        let follows = settings.filter(|_| *synced.peek() != settings);
        let (mut place, mut encrypt, mut wifi) = (states.place, states.encrypt, states.wifi);
        if let Some(settings) = follows {
            let known = *synced.peek();
            synced.set(Some(settings));
            if changed(known, settings, |device| device.cloud_backup) {
                place.set(usize::from(!settings.cloud_backup));
            }
            if changed(known, settings, |device| device.encrypted) {
                encrypt.set(settings.encrypted);
            }
            if changed(known, settings, |device| device.wifi) {
                wifi.set(settings.wifi);
            }
        }
        let device_wifi = settings.map(|settings| settings.wifi);
        let refused = use_task(
            (self.0.clone(), *wifi.read(), device_wifi),
            None,
            |(udid, on, device)| {
                let changed = device.is_some_and(|device| device != on);
                (changed && idevice::set_wifi(&udid, on).is_err()).then_some(on)
            },
        );
        // A change the device did not take leaves the box too.
        if let (Some(refused), Some(device)) = (*refused.read(), device_wifi)
            && refused != device
            && refused == *wifi.peek()
        {
            wifi.set(device);
        }
        let done = backed_up.is_some();
        let last_backup = use_task(
            (self.0.clone(), *states.backups.read(), done),
            None,
            |(udid, _, _)| idevice::last_backup(&udid),
        );
        // Finder checks for an update when the page opens and on Check for Update.
        let software = use_task(
            (self.0.clone(), *states.checks.read()),
            Software::Checking,
            |(udid, checks)| match idevice::latest_release(&udid, checks > 0) {
                Ok(release) => Software::Newest(release),
                Err(_) => Software::Failed,
            },
        );
        // Restore's first step, read-only: whether Apple signs the newest release for this device.
        let signing = use_task(
            (self.0.clone(), *states.restores.read()),
            None,
            |(udid, restores)| {
                (restores > 0).then(|| {
                    idevice::latest_release(&udid, false)
                        .and_then(|release| {
                            idevice::release_signed(&udid, &release)
                                .map(|signed| (release.version, signed))
                        })
                        .map_err(|error| error.to_string())
                })
            },
        );
        let Some(phone) = phone else {
            return rect()
                .width(Size::fill())
                .height(Size::fill())
                .child(bk::views::feedback::ContentUnavailableView::new(
                    tr!("device-disconnected", name = tr!("ios-device")).to_owned(),
                    Symbol::ExclamationMarkTriangle,
                ))
                .alert(lost_shown, move || {
                    crate::window::warning(lost.clone().unwrap_or_default(), "")
                        .confirm(tr!("ok"), |_| {})
                        .single_button()
                })
                .into_element();
        };
        let device = device_word(&phone);
        let tabs = [
            tr!("device-tab-general"),
            tr!("device-tab-music"),
            tr!("device-tab-movies"),
            tr!("device-tab-tv"),
            tr!("device-tab-photos"),
            tr!("device-tab-files"),
            tr!("device-tab-info"),
        ]
        .into_iter()
        .fold(
            SegmentedControl::new(tr!("device-tabs"), tab),
            |control, title| control.segment(title.to_owned()),
        );
        // The form's width: Finder's, or the window's less its margins.
        let laid_out = area.read().max(NARROWEST);
        let width = (laid_out - 48.0).min(CONTENT);
        let page = match *tab.read() {
            0 => general(
                width,
                &phone,
                &device,
                &states,
                (&software.read(), &signing.read()),
                (*last_backup.read(), &backed_up),
            ),
            5 => files_tab(width, &device, &files.read(), &self.0, self.1.clone()),
            _ => sync_tab(width, *tab.read(), &device, states.synced),
        };
        // The scroll view pads its content below the toolbar itself; the storage bar stays at the bottom.
        VStack::new()
            .expanded()
            .spacing(0.0)
            .content(Content::flex())
            .padding(Gaps::new(0.0, 0.0, insets.bottom, 0.0))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::flex(1.0))
                    .on_sized(move |event: Event<SizedEventData>| {
                        area.set_if_modified(event.area.width())
                    })
                    .child(
                        ScrollView::new()
                            .expanded()
                            .direction(Direction::Horizontal)
                            .child(
                                rect().width(Size::px(laid_out)).height(Size::fill()).child(
                                    ScrollView::new().expanded().child(
                                        VStack::new()
                                            .width(Size::fill())
                                            .spacing(0.0)
                                            .child(header(&phone))
                                            .child(Divider::new())
                                            .child(
                                                rect()
                                                    .width(Size::fill())
                                                    .padding(Gaps::new(8.0, 0.0, 8.0, 0.0))
                                                    .center()
                                                    .child(tabs),
                                            )
                                            .child(Divider::new())
                                            .child(
                                                rect()
                                                    .width(Size::fill())
                                                    .padding(Gaps::new(20.0, 0.0, 20.0, 0.0))
                                                    .center()
                                                    .child(page),
                                            ),
                                    ),
                                ),
                            ),
                    ),
            )
            .child(Divider::new())
            .child(storage_bar(&phone))
            .into_element()
    }
}

/// Restore's signing check: the release and whether Apple signs it, once asked.
type Signing = Option<Result<(String, bool), String>>;

/// The Software row's state.
#[derive(Clone, Debug, PartialEq)]
enum Software {
    Checking,
    Newest(idevice::software::Release),
    Failed,
}

// Every control's state, made at the top of render as hooks must be.
struct States {
    backups: State<u32>,
    checks: State<u32>,
    restores: State<u32>,
    place: State<usize>,
    encrypt: State<bool>,
    wifi: State<bool>,
    synced: State<bool>,
    bitrate: State<usize>,
    convert: State<bool>,
    prefer_sd: State<bool>,
    auto_sync: State<bool>,
    manual: State<bool>,
}

// The word Finder puts in its labels for the device: "iPhone", "iPad", "iPod".
pub(crate) fn device_word(phone: &Phone) -> String {
    match phone.class.as_str() {
        "" => tr!("ios-device").to_owned(),
        class => class.to_owned(),
    }
}

fn header(phone: &Phone) -> Element {
    let mut summary = vec![idevice::model_name(&phone.model)];
    if let Some((total, free)) = phone.capacity {
        summary.push(
            tr!(
                "device-total",
                total = format::byte_count(total),
                available = format::byte_count(free)
            )
            .to_owned(),
        );
    }
    if let Some(battery) = phone.battery {
        summary.push(tr!("device-battery", level = battery).to_owned());
    }
    HStack::new()
        .spacing(10.0)
        .padding(Gaps::new(14.0, 24.0, 14.0, 24.0))
        .child(Image::system(Symbol::Iphone).size(GLYPH))
        .child(
            VStack::new()
                .spacing(2.0)
                .cross_align(Alignment::Start)
                .child(Text::new(phone.name.clone()).font(TITLE_2))
                .child(note(summary.join(" · "))),
        )
        .into_element()
}

// Two controls of one row: side by side when the form has room, else one under the other.
fn pair(
    width: f32,
    first: impl IntoElement + 'static,
    second: impl IntoElement + 'static,
) -> Element {
    match width - LABELS - 12.0 >= WIDE_ROW {
        true => HStack::new()
            .spacing(12.0)
            .child(first)
            .child(second)
            .into_element(),
        false => VStack::new()
            .spacing(8.0)
            .cross_align(Alignment::Start)
            .child(first)
            .child(second)
            .into_element(),
    }
}

fn general(
    width: f32,
    phone: &Phone,
    device: &str,
    states: &States,
    (checked, signing): (&Software, &Signing),
    (last_backup, backing_up): (Option<std::time::SystemTime>, &Option<Result<(), String>>),
) -> Element {
    let running = *states.backups.read() > 0 && backing_up.is_none();
    let mut backups_pressed = states.backups;
    let last = last_backup.map_or_else(|| tr!("device-never").to_owned(), format::date_modified);
    let backup_note = match backing_up {
        _ if running => Some(tr!("device-backing-up", device = phone.name.as_str()).to_owned()),
        Some(Err(_)) => Some(tr!("device-backup-failed").to_owned()),
        _ => None,
    };
    let tomorrow = std::time::SystemTime::now() + std::time::Duration::from_secs(24 * 60 * 60);
    let next_check = format::date_short(tomorrow);
    let next_check = next_check.split(',').next().unwrap_or_default();
    let status = match checked {
        Software::Checking => tr!("device-update-checking").to_owned(),
        Software::Newest(release) if release.version == phone.version => {
            tr!("device-update-current", device = device, date = next_check).to_owned()
        }
        Software::Newest(release) => tr!(
            "device-update-available",
            device = device,
            version = release.version.as_str()
        )
        .to_owned(),
        Software::Failed => tr!("device-update-failed").to_owned(),
    };
    let signing = signing.as_ref().map(|answer| match answer {
        Ok((version, true)) => tr!("device-restore-signed", version = version.as_str()).to_owned(),
        Ok((version, false)) => {
            tr!("device-restore-unsigned", version = version.as_str()).to_owned()
        }
        Err(_) => tr!("device-restore-unknown").to_owned(),
    });
    let (mut checks, mut restores) = (states.checks, states.restores);
    let software = vec![
        Text::new(tr!("device-version", version = phone.version.as_str()).to_owned())
            .font(SUBHEADLINE)
            .into_element(),
        Text::new(status).font(SUBHEADLINE).into_element(),
        pair(
            width,
            Button::new(tr!("device-check-update"))
                .disabled(*checked == Software::Checking)
                .on_press(move |_| *checks.write() += 1),
            Button::new(tr!("device-restore", device = device))
                .on_press(move |_| *restores.write() += 1),
        ),
    ];
    let software = match signing {
        Some(signing) => [software, vec![note(signing).into_element()]].concat(),
        None => software,
    };
    let backups = vec![
        RadioGroup::new(tr!("device-backups"), states.place)
            .option(tr!("device-backup-icloud", device = device).to_owned())
            .option(tr!("device-backup-local", device = device).to_owned())
            .disabled(true)
            .into_element(),
        // shortcut: encryption and its password are shown, not changed: turning them on sets a password on the
        // device, held until the owner approves a test on a real one.
        pair(
            width,
            Checkbox::new(tr!("device-encrypt"), states.encrypt).disabled(true),
            Button::new(tr!("device-change-password")).disabled(true),
        ),
        note(tr!("device-encrypt-note").to_owned()).into_element(),
        pair(
            width,
            Text::new(tr!("device-last-backup", date = last.as_str()).to_owned()).font(SUBHEADLINE),
            Button::new(tr!("device-back-up-now"))
                .disabled(running)
                .on_press(move |_| *backups_pressed.write() += 1),
        ),
        // shortcut: restoring a backup overwrites the device; held until the owner approves it on a real one.
        pair(
            width,
            Button::new(tr!("device-manage-backups")).on_press(|_| manage_backups()),
            Button::new(tr!("device-restore-backup")).disabled(true),
        ),
    ];
    let backups = match backup_note {
        Some(text) => [backups, vec![note(text).into_element()]].concat(),
        None => backups,
    };
    let bitrate = (0..3).fold(
        PopUpButton::new(tr!("device-bitrate"), states.bitrate),
        |popup, index| popup.item(tr!("device-aac", rate = [128, 192, 256][index]).to_owned()),
    );
    let convert = states.convert;
    let options = vec![
        Checkbox::new(tr!("device-prefer-sd"), states.prefer_sd).into_element(),
        Checkbox::new(tr!("device-show-wifi", device = device), states.wifi).into_element(),
        Checkbox::new(tr!("device-auto-sync", device = device), states.auto_sync).into_element(),
        Checkbox::new(tr!("device-manual"), states.manual).into_element(),
        Checkbox::new(tr!("device-convert"), convert).into_element(),
        bitrate.disabled(!*convert.read()).into_element(),
        Button::new(tr!("device-accessibility"))
            .disabled(true)
            .into_element(),
        Button::new(tr!("device-reset-warnings")).into_element(),
    ];
    VStack::new()
        .spacing(16.0)
        .width(Size::px(width))
        .child(section(width, tr!("device-software").to_owned(), software))
        .child(Divider::new())
        .child(section(width, tr!("device-backups").to_owned(), backups))
        .child(Divider::new())
        .child(section(width, tr!("device-options").to_owned(), options))
        .into_element()
}

// The backup, as one row of the progress window that Stop ends. Its error is Finder's alert when the device left,
// with the raw error only in the log, and empty otherwise.
fn back_up(udid: &str) -> Result<(), String> {
    let phone = idevice::phone(udid);
    let name = phone
        .as_ref()
        .map(|phone| phone.name.clone())
        .unwrap_or_default();
    let job = crate::progress::start(
        tr!("device-backing-up-title", name = name.as_str()).to_owned(),
        idevice::backups_root().join(udid),
    );
    job.set_total(100);
    let mut shown = 0u64;
    let result = idevice::back_up(udid, &mut |percent| {
        let now = percent.clamp(0.0, 100.0) as u64;
        let more = job.advance(now.saturating_sub(shown));
        shown = shown.max(now);
        more
    });
    crate::progress::end(&job);
    if job.stopped() {
        return Ok(());
    }
    result.map_err(|error| {
        eprintln!("fushi: backing up {name}: {error}");
        if !idevice::connection_lost(&error) {
            return String::new();
        }
        let device = phone
            .as_ref()
            .map_or_else(|| tr!("ios-device").to_owned(), device_word);
        tr!("device-lost-backup", device = device, name = name.as_str()).to_owned()
    })
}

// Manage Backups: the backups folder, opened as any folder.
fn manage_backups() {
    let root = idevice::backups_root();
    if std::fs::create_dir_all(&root).is_ok() {
        crate::platform::open(&root);
    }
}

// Music, Movies, TV Shows, Photos, Files and Info: Finder's sync switch for each kind.
fn sync_tab(width: f32, tab: usize, device: &str, synced: State<bool>) -> Element {
    let title = match tab {
        1 => tr!("device-sync-music", device = device),
        2 => tr!("device-sync-movies", device = device),
        3 => tr!("device-sync-tv", device = device),
        4 => tr!("device-sync-photos", device = device),
        _ => tr!("device-sync-info", device = device),
    };
    VStack::new()
        .width(Size::px(width))
        .cross_align(Alignment::Start)
        .child(Checkbox::new(title.to_owned(), synced).disabled(true))
        .into_element()
}

// Finder's Files tab lists the apps that share files; Fushi adds the media folders it browses (a Linux extra).
fn files_tab(
    width: f32,
    device: &str,
    shared: &Shared,
    udid: &str,
    open: Callback<Location, ()>,
) -> Element {
    let Some((apps, folders)) = shared else {
        return VStack::new()
            .width(Size::px(width))
            .child(note(tr!("device-files-loading").to_owned()))
            .into_element();
    };
    let apps: Vec<Element> = match apps {
        Ok(apps) if apps.is_empty() => {
            vec![note(tr!("device-files-no-apps", device = device).to_owned()).into_element()]
        }
        Ok(apps) => apps
            .iter()
            .map(|(_, name)| Text::new(name.clone()).font(SUBHEADLINE).into_element())
            .collect(),
        Err(_) => vec![note(tr!("device-files-unreadable").to_owned()).into_element()],
    };
    let root = Location::Remote(Remote::device(udid));
    let folders: Vec<Element> = folders
        .iter()
        .filter_map(|name| {
            let folder = root.remote_child(name)?;
            let open = open.clone();
            Some(
                Button::new(name.clone())
                    .on_press(move |_| open.call(folder.clone()))
                    .into_element(),
            )
        })
        .collect();
    VStack::new()
        .spacing(16.0)
        .width(Size::px(width))
        .child(section(width, tr!("device-files-apps").to_owned(), apps))
        .child(Divider::new())
        .child(section(
            width,
            tr!("device-files-media").to_owned(),
            folders,
        ))
        .into_element()
}

// Finder's bar of what fills the device, over the window's width, with Sync at its end.
fn storage_bar(phone: &Phone) -> Element {
    let used = phone.capacity.map_or(0.0, |(total, free)| {
        total.saturating_sub(free) as f32 / total.max(1) as f32
    });
    HStack::new()
        .spacing(16.0)
        .padding(Gaps::new(10.0, 20.0, 10.0, 20.0))
        .width(Size::fill())
        .child(
            rect()
                .width(Size::flex(1.0))
                .child(bk::indicator::CapacityIndicator::new(
                    tr!("device-usage"),
                    used,
                )),
        )
        .child(Button::new(tr!("device-sync")).disabled(true))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_the_device_changed_moves_only_its_own_box() {
        let known = idevice::Settings::default();
        let now = idevice::Settings {
            wifi: true,
            ..known
        };
        assert!(changed(Some(known), now, |device| device.wifi));
        assert!(!changed(Some(known), now, |device| device.cloud_backup));
        assert!(!changed(Some(known), now, |device| device.encrypted));
        // The page's first reading fills every box.
        assert!(changed(None, now, |device| device.cloud_backup));
    }
}
