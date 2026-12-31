use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;

use bk::app::{Shortcut, use_app_storage, use_published};
use bk::buttons::MenuButton;
use bk::menu::MenuItem;
use bk::prelude::*;
use bk::views::feedback::Alert;
use torin::prelude::Gaps;

use crate::localize::tr;
use crate::platform::{self, Ask};

/// The URI Connect to Server mounts for `typed`: as typed with a scheme, else an SMB share, as Finder assumes.
pub fn server_uri(typed: &str) -> Option<String> {
    match typed.trim() {
        "" => None,
        typed if typed.contains("://") => Some(typed.to_owned()),
        typed => Some(format!("smb://{typed}")),
    }
}

/// The user a URI names before its host, if any: `ana` in `sftp://ana@nas/`.
pub fn server_user(uri: &str) -> Option<String> {
    let authority = uri.split_once("://")?.1.split('/').next()?;
    Some(authority.rsplit_once('@')?.0.to_owned())
}

/// The server a URI names, for the sheet's messages: its host without the user or the port.
pub fn server_name(uri: &str) -> String {
    let authority = uri
        .split_once("://")
        .map_or(uri, |(_, rest)| rest)
        .split('/')
        .next()
        .unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    host.split(':').next().unwrap_or_default().to_owned()
}

/// Finder's Connect to Server sheet (docs/linux-integration.md §11): the server address, then each question the
/// mount asks, in turn. `done` gets the share's folder to open, or None when there is none.
#[derive(PartialEq)]
pub struct ConnectPanel {
    pub address: State<String>,
    pub connecting: State<Option<String>>,
    pub done: Callback<Option<PathBuf>, ()>,
    pub failed: Callback<String, ()>,
    /// «Explorar»: the sheet closes and the window shows the Network place.
    pub browse: Callback<(), ()>,
}

/// How many recent servers the address's clock menu keeps.
const RECENT_SERVERS: usize = 10;

/// `uri` first in `list`, once, keeping at most `limit`: the recent servers after a connection.
fn remembered(list: &[String], uri: &str, limit: usize) -> Vec<String> {
    std::iter::once(uri.to_owned())
        .chain(list.iter().filter(|known| *known != uri).cloned())
        .take(limit)
        .collect()
}

const CLEAR_RECENTS: &str = "clear-recent-servers";

impl Component for ConnectPanel {
    fn render(&self) -> impl IntoElement {
        let (address, connecting, done) = (self.address, self.connecting, self.done.clone());
        // shortcut: an address counts as recent when Fushi connects to it, not once the mount succeeds.
        let recents = use_app_storage("recent_servers", Vec::<String>::new());
        let favorites = use_app_storage("favorite_servers", Vec::<String>::new());
        let mut clearing = use_state(|| false);
        let chosen = use_state(|| None::<usize>);
        // After the hooks: a place on the network opens the sheet here, and ⌘K then goes back to the address.
        if let Some(uri) = self.connecting.read().clone() {
            return Mounting {
                uri,
                done: self.done.clone(),
                failed: self.failed.clone(),
            }
            .into_element();
        }
        let connect = move || {
            if let Some(uri) = server_uri(&address.peek()) {
                let next = remembered(&recents.peek(), &uri, RECENT_SERVERS);
                let mut recents = recents;
                recents.set(next);
                let mut connecting = connecting;
                connecting.set(Some(uri));
            }
        };
        let submit = connect;
        // Finder's clock menu beside the address: the recent servers, then «Vaciar servidores recientes…».
        let recent_items: Vec<MenuItem> = recents
            .read()
            .iter()
            .enumerate()
            .map(|(index, uri)| MenuItem::action(format!("recent:{index}"), uri.clone()))
            .chain([
                MenuItem::Separator,
                MenuItem::action(CLEAR_RECENTS, tr!("connect-clear-recents"))
                    .with_enabled(!recents.read().is_empty()),
            ])
            .collect();
        let pick_recent = move |id: String| {
            let (mut address, recents) = (address, recents);
            match id
                .strip_prefix("recent:")
                .and_then(|index| index.parse::<usize>().ok())
            {
                Some(index) => {
                    if let Some(uri) = recents.peek().get(index).cloned() {
                        address.set(uri);
                    }
                }
                None if id == CLEAR_RECENTS => clearing.set(true),
                None => {}
            }
        };
        let listed = favorites.read().clone();
        let rows: Vec<Element> = listed
            .iter()
            .enumerate()
            .map(|(index, uri)| {
                let picked = *chosen.read() == Some(index);
                let (shown, uri) = (uri.clone(), uri.clone());
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(2.0, 6.0, 2.0, 6.0))
                    .corner_radius(4.0)
                    .maybe(picked, |row| {
                        row.background_style(ShapeStyle::Role(Role::SelectedContent))
                    })
                    .on_press(move |_| {
                        let (mut address, mut chosen) = (address, chosen);
                        chosen.set(Some(index));
                        address.set(uri.clone());
                    })
                    .child(Text::new(shown))
                    .into_element()
            })
            .collect();
        let browse = self.browse.clone();
        VStack::new()
            .width(Size::px(460.0))
            .spacing(8.0)
            .child(Text::new(tr!("connect-title")))
            .child(
                HStack::new()
                    .width(Size::fill())
                    .spacing(6.0)
                    .child(
                        TextField::new(self.address, tr!("connect-address"))
                            .width(Size::flex(1.0))
                            .auto_focus(true)
                            .on_submit(move |_: String| submit()),
                    )
                    .child(
                        MenuButton::system_image(
                            tr!("connect-recents"),
                            Symbol::Clock,
                            recent_items,
                        )
                        .on_activate(Callback::new(pick_recent)),
                    ),
            )
            .child(Text::new(tr!("connect-favorites")))
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::px(120.0))
                    .child(VStack::new().width(Size::fill()).children(rows)),
            )
            .child(
                HStack::new()
                    .spacing(4.0)
                    .child(
                        IconButton::new(Symbol::Plus, tr!("connect-add")).on_press(move |_| {
                            let mut favorites = favorites;
                            if let Some(uri) = server_uri(&address.peek())
                                && !favorites.peek().contains(&uri)
                            {
                                favorites.write().push(uri);
                            }
                        }),
                    )
                    .child(
                        IconButton::new(Symbol::Minus, tr!("connect-remove"))
                            .disabled(chosen.read().is_none())
                            .on_press(move |_| {
                                let (mut favorites, mut chosen) = (favorites, chosen);
                                if let Some(index) = chosen
                                    .peek()
                                    .filter(|&index| index < favorites.peek().len())
                                {
                                    favorites.write().remove(index);
                                }
                                chosen.set(None);
                            }),
                    ),
            )
            .child(buttons(
                Button::new(tr!("connect-browse")).on_press(move |_| browse.call(())),
                HStack::new()
                    .spacing(8.0)
                    .child(
                        Button::new(tr!("cancel-button"))
                            .keyboard_shortcut(Shortcut::CANCEL_ACTION)
                            .on_press(move |_| done.call(None)),
                    )
                    .child(
                        Button::new(tr!("connect-button"))
                            .keyboard_shortcut(Shortcut::DEFAULT_ACTION)
                            .on_press(move |_| connect()),
                    ),
            ))
            .alert(clearing, move || {
                Alert::new(tr!("connect-clear-recents-question"), "").confirm(
                    tr!("connect-clear-button"),
                    move |_| {
                        let mut recents = recents;
                        recents.set(Vec::new());
                    },
                )
            })
            .into_element()
    }
}

#[derive(Clone, PartialEq)]
enum Progress {
    Working,
    Asking(Ask),
    Mounted(Option<PathBuf>),
    Failed(String),
}

// The mount runs on its own thread; the sheet answers each question through `answers`. Dropping the sheet drops
// the sender, which cancels the mount at its next question.
// shortcut: a mount that asks nothing goes on after Cancel, in GVfs's own process; unmount it when it ends if that bothers.
#[derive(PartialEq)]
struct Mounting {
    uri: String,
    done: Callback<Option<PathBuf>, ()>,
    failed: Callback<String, ()>,
}

impl Component for Mounting {
    fn render(&self) -> impl IntoElement {
        let answers = use_hook(|| Rc::new(RefCell::new(None::<mpsc::Sender<Option<String>>>)));
        let progress = use_published(Progress::Working, {
            let (uri, answers) = (self.uri.clone(), answers.clone());
            move |publisher| {
                let (sender, received) = mpsc::channel();
                *answers.borrow_mut() = Some(sender);
                std::thread::spawn(move || {
                    let result = platform::connect(&uri, &mut |asked| {
                        publisher.send(Progress::Asking(asked));
                        received.recv().ok().flatten()
                    });
                    publisher.send(match result {
                        Ok(share) => Progress::Mounted(share),
                        Err(error) => Progress::Failed(error.to_string()),
                    });
                });
            }
        });
        let (done, failed, server) = (
            self.done.clone(),
            self.failed.clone(),
            server_name(&self.uri),
        );
        use_side_effect({
            let (done, failed, server) = (done.clone(), failed.clone(), server.clone());
            move || match progress.read().clone() {
                Progress::Mounted(share) => done.call(share),
                Progress::Failed(error) => failed.call(format!(
                    "{}\n{error}",
                    tr!("connect-failed", server = server.clone())
                )),
                _ => {}
            }
        });
        let answer = move |value: Option<String>| {
            if let Some(sender) = answers.borrow().as_ref() {
                let _ = sender.send(value);
            }
        };
        let body = match progress.read().clone() {
            Progress::Asking(Ask::Field { label, default }) => Field {
                label,
                default,
                user: server_user(&self.uri),
                server: server.clone(),
                answer: Callback::new(answer),
            }
            .into_element(),
            Progress::Asking(Ask::Choice { message, choices }) => {
                let answer = Callback::new(answer);
                VStack::new()
                    .spacing(8.0)
                    .child(Text::new(message))
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::End)
                            .spacing(8.0)
                            .children(choices.into_iter().enumerate().map(|(index, choice)| {
                                let answer = answer.clone();
                                Button::new(choice)
                                    .on_press(move |_| answer.call(Some((index + 1).to_string())))
                                    .into_element()
                            })),
                    )
                    .into_element()
            }
            _ => buttons(
                Text::new(tr!("connect-connecting", server = server.clone())),
                Button::new(tr!("cancel-button"))
                    .keyboard_shortcut(Shortcut::CANCEL_ACTION)
                    .on_press(move |_| done.call(None)),
            ),
        };
        VStack::new()
            .width(Size::px(460.0))
            .spacing(8.0)
            .child(body)
    }
}

// One field of the credentials the server asks for, asked every time and never kept.
#[derive(PartialEq)]
struct Field {
    label: String,
    default: Option<String>,
    user: Option<String>,
    server: String,
    answer: Callback<Option<String>, ()>,
}

impl Component for Field {
    // Keyed by the question: each prompt starts from gio's default, not the previous answer.
    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.label)
    }

    fn render(&self) -> impl IntoElement {
        let text = use_state({
            let default = self.default.clone();
            move || default.unwrap_or_default()
        });
        let secret = use_state(bk::password::PasswordField::default);
        let password = self.label == "Password";
        let label = match self.label.as_str() {
            "User" => tr!("connect-name"),
            "Domain" => tr!("connect-domain"),
            _ => tr!("connect-password"),
        };
        let (answer, cancel) = (self.answer.clone(), self.answer.clone());
        let send = move || {
            let value = match password {
                true => {
                    let mut secret = secret;
                    secret.write().take().map(|value| value.to_string())
                }
                false => Some(text.peek().clone()),
            };
            answer.call(value);
        };
        let field = match password {
            // The row's label stands beside the field; the kit would repeat it inside as a placeholder.
            true => SecureField::new(secret, "")
                .accessibility_label(label)
                .auto_focus(true)
                .into_element(),
            false => TextField::new(text, "")
                .width(Size::fill())
                .auto_focus(true)
                .into_element(),
        };
        VStack::new()
            .spacing(8.0)
            .child(Text::new(match (password, &self.user) {
                (true, Some(user)) => tr!(
                    "connect-password-for",
                    user = user.clone(),
                    server = self.server.clone()
                ),
                _ => tr!("connect-credentials", server = self.server.clone()),
            }))
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::Center)
                    .spacing(8.0)
                    .child(Text::new(label))
                    .child(field),
            )
            .child(buttons(
                Button::new(tr!("cancel-button"))
                    .keyboard_shortcut(Shortcut::CANCEL_ACTION)
                    .on_press(move |_| cancel.call(None)),
                Button::new(tr!("connect-button"))
                    .keyboard_shortcut(Shortcut::DEFAULT_ACTION)
                    .on_press(move |_| send()),
            ))
    }
}

fn buttons(leading: impl IntoElement, trailing: impl IntoElement) -> Element {
    rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .main_align(Alignment::End)
        .cross_align(Alignment::Center)
        .spacing(8.0)
        .padding(Gaps::new(4.0, 0.0, 0.0, 0.0))
        .child(leading)
        .child(trailing)
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_connected_to_goes_first_in_the_recents_once() {
        let list = vec!["smb://a".to_owned(), "smb://b".to_owned()];
        assert_eq!(remembered(&list, "smb://b", 10), ["smb://b", "smb://a"]);
        assert_eq!(remembered(&list, "smb://c", 2), ["smb://c", "smb://a"]);
    }

    #[test]
    fn a_typed_address_becomes_a_uri_and_a_server_name() {
        assert_eq!(server_uri("  "), None);
        assert_eq!(server_uri("nas/docs").as_deref(), Some("smb://nas/docs"));
        assert_eq!(
            server_uri("sftp://ana@nas:2222/home").as_deref(),
            Some("sftp://ana@nas:2222/home")
        );
        assert_eq!(server_name("sftp://ana@nas:2222/home"), "nas");
        assert_eq!(server_name("smb://nas/docs"), "nas");
        assert_eq!(
            server_user("sftp://ana@nas:2222/home").as_deref(),
            Some("ana")
        );
        assert_eq!(server_user("smb://nas/docs"), None);
    }
}
