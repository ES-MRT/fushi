use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use bk::portal::{file_path, file_uri};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::localize::tr;
use crate::platform;

/// Where a window can be: a local folder, a remote one, of which only an iOS device's lists, or one of Finder's virtual
/// places.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Location {
    Local(PathBuf),
    Remote(Remote),
    Recent,
    Trash,
    Tag(String),
    Computer,
    /// Finder's «Todas las etiquetas»: every tag, each an item that opens its `Tag`.
    AllTags,
    Network,
    /// Linux's Applications: the installed apps, as Finder lists /Applications.
    Applications,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Remote {
    pub scheme: Scheme,
    /// Percent-encoded, with a lowercase scheme and no trailing slash.
    pub uri: String,
}

/// The remote URI schemes GVfs and KIO mount (linux-integration.md §11).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Scheme {
    Smb,
    Sftp,
    Ftp,
    Dav,
    Davs,
    Mtp,
    Archive,
    /// An iPhone, iPad or iPod's media folder, which Fushi reads itself (`crate::idevice`).
    Afc,
}

const SCHEMES: [(&str, Scheme); 8] = [
    ("smb", Scheme::Smb),
    ("sftp", Scheme::Sftp),
    ("ftp", Scheme::Ftp),
    ("dav", Scheme::Dav),
    ("davs", Scheme::Davs),
    ("mtp", Scheme::Mtp),
    ("archive", Scheme::Archive),
    (crate::idevice::SCHEME, Scheme::Afc),
];

// GIO's names for the virtual places, and their short forms.
const RECENT_URIS: [&str; 3] = ["recent:///", "recent:", "recents:"];
const TRASH_URIS: [&str; 3] = ["trash:///", "trash:/", "trash:"];
const COMPUTER_URIS: [&str; 2] = ["computer:///", "computer:"];
const NETWORK_URIS: [&str; 2] = ["network:///", "network:"];
const APPLICATIONS_URIS: [&str; 2] = ["applications:///", "applications:"];
const TAG: &str = "tag:";
const ALL_TAGS: &str = "tags:";

impl Location {
    /// An absolute path or a URI Fushi knows; relative paths and other schemes are refused.
    pub fn parse(text: &str) -> Option<Location> {
        if text.starts_with('/') {
            return Some(Location::Local(trimmed(Path::new(text))));
        }
        if text.starts_with("file://") {
            return file_path(text).map(|path| Location::Local(trimmed(&path)));
        }
        if RECENT_URIS.contains(&text) {
            return Some(Location::Recent);
        }
        if TRASH_URIS.contains(&text) {
            return Some(Location::Trash);
        }
        if COMPUTER_URIS.contains(&text) {
            return Some(Location::Computer);
        }
        if NETWORK_URIS.contains(&text) {
            return Some(Location::Network);
        }
        if APPLICATIONS_URIS.contains(&text) {
            return Some(Location::Applications);
        }
        if text == ALL_TAGS {
            return Some(Location::AllTags);
        }
        if let Some(name) = text.strip_prefix(TAG) {
            return (!name.is_empty()).then(|| Location::Tag(decode(name)));
        }
        let (scheme, rest) = text.split_once("://")?;
        let scheme_name = scheme.to_ascii_lowercase();
        let (_, scheme) = SCHEMES.iter().find(|(name, _)| *name == scheme_name)?;
        let mut uri = format!("{scheme_name}://{rest}");
        while uri.len() > scheme_name.len() + 3 && uri.ends_with('/') {
            uri.pop();
        }
        Some(Location::Remote(Remote {
            scheme: *scheme,
            uri,
        }))
    }

    pub fn to_uri(&self) -> String {
        match self {
            Location::Local(path) => file_uri(path),
            Location::Remote(remote) => remote.uri.clone(),
            Location::Recent => RECENT_URIS[0].to_owned(),
            Location::Trash => TRASH_URIS[0].to_owned(),
            Location::Tag(name) => format!("{TAG}{}", encode(name)),
            Location::Computer => COMPUTER_URIS[0].to_owned(),
            Location::AllTags => ALL_TAGS.to_owned(),
            Location::Network => NETWORK_URIS[0].to_owned(),
            Location::Applications => APPLICATIONS_URIS[0].to_owned(),
        }
    }

    /// The name a window's title shows.
    pub fn display_name(&self) -> String {
        match self {
            Location::Local(path) => platform::display_name(path),
            Location::Recent => tr!("recents").to_owned(),
            Location::Trash => tr!("trash").to_owned(),
            Location::Tag(name) => name.clone(),
            Location::Computer => computer_name().to_owned(),
            Location::AllTags => tr!("all-tags").to_owned(),
            Location::Network => tr!("network").to_owned(),
            Location::Applications => tr!("applications").to_owned(),
            // A device's root is named by the device, as Finder names it.
            Location::Remote(remote) if remote.scheme == Scheme::Afc => {
                self.file_name().unwrap_or_else(|| {
                    crate::idevice::phone(remote.authority())
                        .map(|phone| phone.name)
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| tr!("ios-device").to_owned())
                })
            }
            Location::Remote(remote) => self
                .file_name()
                .unwrap_or_else(|| remote.authority().to_owned()),
        }
    }

    /// The folder that holds this one; none at a root or a virtual place.
    pub fn parent(&self) -> Option<Location> {
        match self {
            Location::Local(path) => path
                .parent()
                .map(|parent| Location::Local(parent.to_path_buf())),
            Location::Remote(remote) => {
                // A device's root is its media folder, so a folder in it has that root as its parent; a share's
                // first folder is its root.
                let root = remote.root_end() + usize::from(remote.scheme != Scheme::Afc);
                let cut = remote.uri.rfind('/').filter(|&cut| cut >= root)?;
                Some(Location::Remote(Remote {
                    scheme: remote.scheme,
                    uri: remote.uri[..cut].to_owned(),
                }))
            }
            Location::Recent
            | Location::Trash
            | Location::Tag(_)
            | Location::Computer
            | Location::AllTags
            | Location::Network
            | Location::Applications => None,
        }
    }

    /// The last component, decoded; none at a root or a virtual place.
    pub fn file_name(&self) -> Option<String> {
        match self {
            Location::Local(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned()),
            Location::Remote(remote) => {
                let cut = remote
                    .uri
                    .rfind('/')
                    .filter(|&cut| cut >= remote.root_end())?;
                Some(decode(&remote.uri[cut + 1..]))
            }
            Location::Recent
            | Location::Trash
            | Location::Tag(_)
            | Location::Computer
            | Location::AllTags
            | Location::Network
            | Location::Applications => None,
        }
    }

    /// The device's UDID and the decoded path (`/` at its root) of a folder on an iOS device.
    pub fn on_device(&self) -> Option<(&str, String)> {
        let Location::Remote(remote) = self else {
            return None;
        };
        let path = match &remote.uri[remote.root_end()..] {
            "" => "/".to_owned(),
            path => decode(path),
        };
        (remote.scheme == Scheme::Afc).then(|| (remote.authority(), path))
    }

    /// The item `name` inside this remote folder.
    pub fn remote_child(&self, name: &str) -> Option<Location> {
        let Location::Remote(remote) = self else {
            return None;
        };
        Some(Location::Remote(Remote {
            scheme: remote.scheme,
            uri: format!("{}/{}", remote.uri, encode(name)),
        }))
    }

    pub fn as_local(&self) -> Option<&Path> {
        match self {
            Location::Local(path) => Some(path),
            _ => None,
        }
    }
}

impl Remote {
    /// The media folder's root of the iOS device with `udid`.
    pub fn device(udid: &str) -> Remote {
        Remote {
            scheme: Scheme::Afc,
            uri: format!("{}://{udid}", crate::idevice::SCHEME),
        }
    }

    /// The byte where the path after `scheme://authority` starts.
    fn root_end(&self) -> usize {
        let start = self.uri.find("://").map_or(0, |at| at + 3);
        self.uri[start..]
            .find('/')
            .map_or(self.uri.len(), |at| start + at)
    }

    fn authority(&self) -> &str {
        let start = self.uri.find("://").map_or(0, |at| at + 3);
        &self.uri[start..self.root_end()]
    }
}

impl fmt::Display for Location {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(&self.to_uri())
    }
}

// Saved as its URI, so a map keyed by Location is a TOML table and a folder name that is not UTF-8 still saves.
impl Serialize for Location {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Location {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Location::parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("not a location: {text}")))
    }
}

/// A folder map saved with path keys before Location (`folder_views`, `folder_positions`), keyed by Location for the
/// keys that replace them; the old `recents:` path becomes Recent.
pub fn migrated<V>(old: BTreeMap<PathBuf, V>) -> BTreeMap<Location, V> {
    old.into_iter()
        .map(|(path, value)| {
            let location =
                Location::parse(&path.to_string_lossy()).unwrap_or(Location::Local(path));
            (location, value)
        })
        .collect()
}

/// The device item a path stands for: a listed item's `afc://` path, or the same after the pasteboard or a drag took it
/// through a file URL (`/cwd/afc:/<udid>/DCIM`).
pub fn device_item(path: &Path) -> Option<Location> {
    let text = path.to_string_lossy();
    let marker = format!("{}:/", crate::idevice::SCHEME);
    // At a component's start: a local folder named `xafc:` is no device.
    let (at, _) = text
        .match_indices(&marker)
        .find(|(at, _)| *at == 0 || text[..*at].ends_with('/'))?;
    let rest = text[at + marker.len()..].trim_start_matches('/');
    Location::parse(&format!("{}://{rest}", crate::idevice::SCHEME))
        .filter(|item| item.on_device().is_some())
}

// Read once: on macOS each read runs `scutil`.
fn computer_name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        Some(platform::computer_name())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| tr!("computer").to_owned())
    })
}

fn trimmed(path: &Path) -> PathBuf {
    path.components().collect()
}

// RFC 3986 unreserved characters and the sub-delimiters GLib keeps; `/` is escaped, as a name holds no separator.
fn encode(text: &str) -> String {
    text.bytes()
        .map(
            |byte| match byte.is_ascii_alphanumeric() || b"-._~!$&'()*+,=:@".contains(&byte) {
                true => (byte as char).to_string(),
                false => format!("%{byte:02X}"),
            },
        )
        .collect()
}

/// Percent-decodes `text`; a `%` not followed by two hex digits stays as it is.
fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            // `from_str_radix` takes a sign too: «%+1» is no escape.
            .filter(|hex| hex.iter().all(u8::is_ascii_hexdigit))
            .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        match escaped {
            Some(byte) => {
                out.push(byte);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::IntoDeserializer;
    use serde::de::value::{Error, StrDeserializer};

    fn local(path: &str) -> Option<Location> {
        Some(Location::Local(PathBuf::from(path)))
    }

    fn remote(scheme: Scheme, uri: &str) -> Option<Location> {
        Some(Location::Remote(Remote {
            scheme,
            uri: uri.to_owned(),
        }))
    }

    #[test]
    fn parse_takes_paths_file_uris_virtual_places_and_remote_uris() {
        let table = [
            ("/home/ana", local("/home/ana")),
            ("/home/ana/", local("/home/ana")),
            ("/", local("/")),
            ("file:///home/ana/Mis%20cosas", local("/home/ana/Mis cosas")),
            ("file:///tmp/a%2Fb", local("/tmp/a/b")),
            ("file://localhost/tmp/", local("/tmp")),
            ("file://otro/tmp", None),
            ("recents:", Some(Location::Recent)),
            ("recent:///", Some(Location::Recent)),
            ("trash:///", Some(Location::Trash)),
            ("computer:///", Some(Location::Computer)),
            ("computer:", Some(Location::Computer)),
            ("network:///", Some(Location::Network)),
            ("applications:", Some(Location::Applications)),
            ("tag:Rojo", Some(Location::Tag("Rojo".into()))),
            ("tags:", Some(Location::AllTags)),
            (
                "tag:Mi%20etiqueta",
                Some(Location::Tag("Mi etiqueta".into())),
            ),
            ("tag:", None),
            ("smb://srv/share/", remote(Scheme::Smb, "smb://srv/share")),
            ("SFTP://h/x", remote(Scheme::Sftp, "sftp://h/x")),
            ("smb://", remote(Scheme::Smb, "smb://")),
            ("smb:///share", remote(Scheme::Smb, "smb:///share")),
            (
                "mtp://Pixel/Internal",
                remote(Scheme::Mtp, "mtp://Pixel/Internal"),
            ),
            (
                "davs://nube/remote.php",
                remote(Scheme::Davs, "davs://nube/remote.php"),
            ),
            (
                "archive://file%3A%2F%2F%2Fa.zip/d",
                remote(Scheme::Archive, "archive://file%3A%2F%2F%2Fa.zip/d"),
            ),
            ("Documentos", None),
            ("http://example.com", None),
            ("", None),
        ];
        for (text, expected) in table {
            assert_eq!(Location::parse(text), expected, "{text}");
        }
    }

    #[test]
    fn to_uri_encodes_and_parses_back() {
        let table = [
            (local("/a b/ñ"), "file:///a%20b/%C3%B1"),
            (Some(Location::Recent), "recent:///"),
            (Some(Location::Trash), "trash:///"),
            (Some(Location::Computer), "computer:///"),
            (Some(Location::Network), "network:///"),
            (Some(Location::Applications), "applications:///"),
            (Some(Location::AllTags), "tags:"),
            (
                Some(Location::Tag("Mi etiqueta".into())),
                "tag:Mi%20etiqueta",
            ),
            (remote(Scheme::Smb, "smb://srv/share"), "smb://srv/share"),
        ];
        for (location, uri) in table {
            let location = location.unwrap();
            assert_eq!(location.to_uri(), uri);
            assert_eq!(Location::parse(uri), Some(location));
        }
    }

    #[test]
    fn a_device_item_survives_a_trip_through_a_file_url() {
        let photo = Location::parse("afc://ab12/DCIM/IMG%201.JPG").unwrap();
        for path in [
            "afc://ab12/DCIM/IMG%201.JPG",
            "/Users/ana/afc:/ab12/DCIM/IMG%201.JPG",
        ] {
            assert_eq!(device_item(Path::new(path)), Some(photo.clone()), "{path}");
        }
        assert_eq!(device_item(Path::new("/home/ana/fotos")), None);
        assert_eq!(device_item(Path::new("/home/ana/xafc:/ab12/DCIM")), None);
    }

    #[test]
    fn a_device_location_gives_its_udid_and_decoded_path() {
        let root = Location::parse("afc://0123abcd/").unwrap();
        assert_eq!(root, remote(Scheme::Afc, "afc://0123abcd").unwrap());
        assert_eq!(root.on_device(), Some(("0123abcd", "/".to_owned())));
        let photos = root
            .remote_child("DCIM")
            .unwrap()
            .remote_child("100 APPLE")
            .unwrap();
        assert_eq!(photos.to_uri(), "afc://0123abcd/DCIM/100%20APPLE");
        assert_eq!(
            photos.on_device(),
            Some(("0123abcd", "/DCIM/100 APPLE".to_owned()))
        );
        assert_eq!(photos.parent().and_then(|dcim| dcim.parent()), Some(root));
        assert_eq!(
            remote(Scheme::Smb, "smb://srv/share").unwrap().on_device(),
            None
        );
    }

    #[test]
    fn parent_and_file_name_follow_the_path() {
        assert_eq!(local("/a/b").unwrap().parent(), local("/a"));
        assert_eq!(local("/").unwrap().parent(), None);
        let share = remote(Scheme::Smb, "smb://srv/share").unwrap();
        assert_eq!(share.parent(), None);
        let folder = remote(Scheme::Smb, "smb://srv/share/a%2Fb%20c").unwrap();
        assert_eq!(folder.file_name().as_deref(), Some("a/b c"));
        assert_eq!(folder.parent(), Some(share.clone()));
        assert_eq!(share.file_name().as_deref(), Some("share"));
        assert_eq!(remote(Scheme::Sftp, "sftp://h").unwrap().file_name(), None);
        assert_eq!(remote(Scheme::Smb, "smb:///share").unwrap().parent(), None);
        assert_eq!(local("/").unwrap().file_name(), None);
        assert_eq!(Location::Computer.parent(), None);
        assert_eq!(Location::Tag("Rojo".into()).display_name(), "Rojo");
        assert_eq!(folder.display_name(), "a/b c");
        assert_eq!(
            remote(Scheme::Sftp, "sftp://h").unwrap().display_name(),
            "h"
        );
        assert_eq!(local("/x").unwrap().as_local(), Some(Path::new("/x")));
    }

    #[test]
    fn percent_coding_keeps_odd_escapes() {
        assert_eq!(encode("a b/ñ%"), "a%20b%2F%C3%B1%25");
        assert_eq!(decode("a%20b%2F%C3%B1"), "a b/ñ");
        assert_eq!(decode("100%zz%2%+1"), "100%zz%2%+1");
    }

    #[test]
    fn locations_save_as_their_uri() {
        let read = |text: &str| {
            let deserializer: StrDeserializer<Error> = text.into_deserializer();
            Location::deserialize(deserializer).ok()
        };
        assert_eq!(read("file:///a%20b"), local("/a b"));
        assert_eq!(read("/a b"), local("/a b"));
        assert_eq!(read("http://x"), None);
        assert_eq!(local("/a b").unwrap().to_string(), "file:///a%20b");
    }

    #[test]
    fn old_folder_maps_move_to_location_keys() {
        let old = BTreeMap::from([(PathBuf::from("/a"), 1), (PathBuf::from("recents:"), 2)]);
        let new = migrated(old);
        assert_eq!(new.get(&Location::Local(PathBuf::from("/a"))), Some(&1));
        assert_eq!(new.get(&Location::Recent), Some(&2));
    }
}
