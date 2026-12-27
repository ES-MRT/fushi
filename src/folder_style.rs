use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use bk::styles::{FolderPalette, Rgba};

use crate::localize::tr;
use crate::platform;
use crate::tags::TagColor;

/// What Customize Folder adds to a folder besides its color (folder-customization.md §6).
#[derive(Clone, Debug, PartialEq)]
pub enum Adornment {
    /// A folder of the icon theme with a figure pressed in, as Fushi chose before it offered symbols: `folder-music`.
    Figure(String),
    /// A symbol of the platform's set pressed into the folder: an SF Symbol on macOS, a theme symbolic icon on Linux.
    Symbol(String),
    Emoji(String),
}

impl Adornment {
    /// The record's value: a theme folder's name (`folder-…`, `user-…`), a symbol's name, else an emoji.
    pub fn parse(value: &[u8]) -> Option<Self> {
        let value = std::str::from_utf8(value).ok()?.trim();
        let name = |byte: u8| byte.is_ascii_alphanumeric() || b"-._".contains(&byte);
        let figure = value.starts_with("folder-") || value.starts_with("user-");
        match value {
            "" => None,
            _ if !value.bytes().all(name) => Some(Self::Emoji(value.to_owned())),
            _ if figure && !value.ends_with("-symbolic") => Some(Self::Figure(value.to_owned())),
            _ => Some(Self::Symbol(value.to_owned())),
        }
    }

    pub fn value(&self) -> &str {
        match self {
            Self::Figure(name) | Self::Symbol(name) | Self::Emoji(name) => name,
        }
    }
}

/// Finder's groups of folder symbols, in its order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Group {
    People,
    AnimalsAndNature,
    FoodAndDrink,
    Activity,
    TravelAndPlaces,
    Objects,
    Symbols,
}

impl Group {
    const ALL: [(Group, &str); 7] = [
        (Group::People, "people"),
        (Group::AnimalsAndNature, "animals_and_nature"),
        (Group::FoodAndDrink, "food_and_drink"),
        (Group::Activity, "activity"),
        (Group::TravelAndPlaces, "travel_and_places"),
        (Group::Objects, "objects"),
        (Group::Symbols, "symbols"),
    ];

    pub fn title(self) -> String {
        match self {
            Group::People => tr!("folder-group-people"),
            Group::AnimalsAndNature => tr!("folder-group-animals"),
            Group::FoodAndDrink => tr!("folder-group-food"),
            Group::Activity => tr!("folder-group-activity"),
            Group::TravelAndPlaces => tr!("folder-group-travel"),
            Group::Objects => tr!("folder-group-objects"),
            Group::Symbols => tr!("folder-group-symbols"),
        }
        .to_owned()
    }
}

// Finder's symbols by group, for macOS's SF Symbols (`sf`) and the theme's symbolic icons (`theme`).
const SYMBOLS: &str = include_str!("../data/folder-symbols.tsv");

/// The symbols of `set` (`platform::FOLDER_SYMBOLS`) in Finder's groups and order.
pub fn symbols(set: &str) -> Vec<(Group, Vec<&'static str>)> {
    let listed: Vec<(&str, &str)> = SYMBOLS
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let group = fields.next()?;
            (fields.next()? == set).then_some((group, fields.next()?))
        })
        .collect();
    Group::ALL
        .iter()
        .map(|&(group, key)| {
            let names = listed
                .iter()
                .filter(|(of, _)| *of == key)
                .map(|(_, name)| *name);
            (group, names.collect::<Vec<_>>())
        })
        .filter(|(_, names)| !names.is_empty())
        .collect()
}

/// A folder's color (its last color tag) and adornment, when it has either.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub tint: Option<TagColor>,
    pub adornment: Option<Adornment>,
}

impl Style {
    /// The theme icon other file managers can show: the color's folder, else the figure's; a free pair of both has
    /// no file of its own.
    pub fn interop_name(&self) -> Option<String> {
        match (self.tint, &self.adornment) {
            (Some(tint), _) => Some(format!("folder-{}", tint.theme_name())),
            (None, Some(Adornment::Figure(name))) => Some(name.clone()),
            _ => None,
        }
    }
}

const THEME: &str = "Malaysia";

// The installed Malaysia theme and its palette, read once.
static MALAYSIA: LazyLock<Option<(PathBuf, FolderPalette)>> = LazyLock::new(|| {
    platform::icon_theme_dirs().into_iter().find_map(|dir| {
        let theme = dir.join(THEME);
        let json = fs::read_to_string(theme.join("folder-palette.json")).ok()?;
        Some((theme, serde_json::from_str(&json).ok()?))
    })
});

thread_local! {
    // The desktop's Folder color (Settings ▸ Appearance), for a folder no tag tints; None for Automatic.
    static COLOR: Cell<Option<Rgba>> = const { Cell::new(None) };
}

pub fn color() -> Option<Rgba> {
    COLOR.get()
}

/// Whether the color changed.
pub fn set_color(color: Option<Rgba>) -> bool {
    COLOR.replace(color) != color
}

/// The SVG of the theme's folder `name`, in `tint` when given; None without the Malaysia theme.
pub fn compose(name: &str, tint: Option<Rgba>) -> Option<Vec<u8>> {
    let (theme, palette) = MALAYSIA.as_ref()?;
    composed(theme, palette, name, tint)
}

// Always the light file: a tint starts from it, as the desktop's folder tint does, and an uncolored folder matches
// the system's, which keeps its color in both schemes on macOS; a Linux theme draws its own figures by name first.
fn composed(
    theme: &Path,
    palette: &FolderPalette,
    name: &str,
    tint: Option<Rgba>,
) -> Option<Vec<u8>> {
    let svg = fs::read_to_string(theme.join(format!("scalable/places/{name}.svg"))).ok()?;
    let svg = match tint {
        Some(tint) => palette.tint(&svg, tint),
        None => svg,
    };
    Some(svg.into_bytes())
}

/// Where an emoji sits on a folder and its height, as fractions of the icon's edge (folder-customization.md §2).
pub const EMOJI_CENTER: (f32, f32) = (0.5, 0.555);
pub const EMOJI_SIZE: f32 = 0.32;
/// Where a symbol sits on a folder and the box it is fitted in, as fractions of the icon's edge (§2: centred at 0.56
/// down, about 0.46 × 0.39 of the edge).
pub const SYMBOL_CENTER: (f32, f32) = (0.5, 0.56);
pub const SYMBOL_BOX: (f32, f32) = (0.46, 0.39);

/// The ink of a symbol pressed into the folder `tint` gives: Finder's face color at 85 % (measured: green 216 → 183),
/// from the middle of the theme's face. None without the Malaysia theme.
pub fn symbol_ink(tint: Option<Rgba>) -> Option<Rgba> {
    let (_, palette) = MALAYSIA.as_ref()?;
    // The face is the third and fourth replacement, after the two back colors.
    let face: Vec<String> = match tint {
        Some(tint) => palette
            .replacements(tint)
            .into_iter()
            .skip(2)
            .take(2)
            .map(|(_, to)| to)
            .collect(),
        None => palette.light.front.to_vec(),
    };
    let [top, bottom] = [face.first()?, face.get(1)?].map(|hex| rgb(hex));
    Some(top?.mix(bottom?, 0.5).darken(1.0 - SYMBOL_SHADE))
}

// Finder draws a folder's symbol in its face color at this share (folder-customization.md §2).
const SYMBOL_SHADE: f32 = 0.85;

fn rgb(hex: &str) -> Option<Rgba> {
    let rgb = u32::from_str_radix(hex.strip_prefix('#')?, 16).ok()?;
    Some(Rgba::rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bk::styles::FolderColors;

    #[test]
    fn a_record_holds_a_theme_name_or_an_emoji() {
        assert_eq!(
            Adornment::parse(b"folder-music"),
            Some(Adornment::Figure("folder-music".into()))
        );
        assert_eq!(
            Adornment::parse("😍".as_bytes()),
            Some(Adornment::Emoji("😍".into()))
        );
        assert_eq!(Adornment::parse(b" "), None);
        assert_eq!(
            Adornment::parse(b"music.note"),
            Some(Adornment::Symbol("music.note".into()))
        );
        assert_eq!(
            Adornment::parse(b"pencil"),
            Some(Adornment::Symbol("pencil".into()))
        );
        assert_eq!(
            Adornment::parse(b"user-trash-symbolic"),
            Some(Adornment::Symbol("user-trash-symbolic".into()))
        );
        assert_eq!(
            Adornment::parse(b"user-home"),
            Some(Adornment::Figure("user-home".into()))
        );
        let emoji = Adornment::Emoji("👩‍💻".into());
        assert_eq!(Adornment::parse(emoji.value().as_bytes()), Some(emoji));
    }

    #[test]
    fn others_get_the_colors_folder_else_the_figures() {
        let style = |tint, figure: Option<&str>| Style {
            tint,
            adornment: figure.map(|name| Adornment::Figure(name.into())),
        };
        let red_music = style(Some(TagColor::Red), Some("folder-music"));
        assert_eq!(red_music.interop_name().as_deref(), Some("folder-red"));
        let gray = style(Some(TagColor::Gray), None);
        assert_eq!(gray.interop_name().as_deref(), Some("folder-grey"));
        let music = style(None, Some("folder-music"));
        assert_eq!(music.interop_name().as_deref(), Some("folder-music"));
        let emoji = Style {
            tint: None,
            adornment: Some(Adornment::Emoji("😍".into())),
        };
        assert_eq!(emoji.interop_name(), None);
    }

    #[test]
    fn a_folder_is_composed_from_the_light_file_with_or_without_a_tint() {
        let root = std::env::temp_dir().join(format!("fushi-compose-{}", std::process::id()));
        let places = root.join(THEME).join("scalable/places");
        fs::create_dir_all(&places).unwrap();
        fs::write(places.join("folder.svg"), "<svg fill=\"#87ccf2\"/>").unwrap();
        let palette = palette();
        let theme = root.join(THEME);
        let svg =
            |tint| String::from_utf8(composed(&theme, &palette, "folder", tint).unwrap()).unwrap();
        let orange = Some(Rgba::rgb8(0xe8, 0xa3, 0x3d));
        assert_eq!(svg(orange), "<svg fill=\"#e2b46e\"/>");
        assert_eq!(svg(None), "<svg fill=\"#87ccf2\"/>");
        assert_eq!(composed(&theme, &palette, "folder-nope", None), None);
        fs::remove_dir_all(root).unwrap();
    }

    // The Malaysia theme's light palette (folder-palette.json at af948bbfa).
    fn palette() -> FolderPalette {
        FolderPalette {
            light: FolderColors {
                back: ["#7ebee8".into(), "#6cb5e1".into()],
                front: ["#87ccf2".into(), "#66b1de".into()],
                glyph: "#5596bc".into(),
                hi: 0.65,
            },
            tinted: FolderColors {
                back: [[0.46, 0.75], [0.34, 0.75]],
                front: [[0.66, 0.85], [0.52, 0.85]],
                glyph: [0.22, 0.8],
                hi: 0.35,
            },
        }
    }

    // The theme's build writes each light color once per folder and the figure's glyph color only in a figure folder;
    // these fixtures follow it, so a part the tint missed would keep its light color.
    #[test]
    fn a_plain_folder_takes_five_replacements_a_figure_folder_six_and_no_light_color_stays() {
        let plain = r##"<svg><path fill="#7ebee8"/><path fill="#6cb5e1"/><path fill="#87ccf2"/><path fill="#66b1de" stroke="#fff" stroke-opacity="0.65"/></svg>"##;
        let figure = plain.replace("</svg>", r##"<path stroke="#5596bc"/></svg>"##);
        let palette = palette();
        let red = Rgba::rgb8(255, 0, 0);
        let replacements = palette.replacements(red);
        let hits = |svg: &str| {
            replacements
                .iter()
                .filter(|(from, _)| svg.contains(from.as_str()))
                .count()
        };
        assert_eq!((hits(plain), hits(&figure)), (5, 6));
        let tinted = palette.tint(&figure, red);
        assert!(
            replacements
                .iter()
                .all(|(from, _)| !tinted.contains(from.as_str()))
        );
    }

    #[test]
    fn each_set_lists_finders_groups_in_order() {
        let sf = symbols("sf");
        assert_eq!(sf.len(), 7);
        assert_eq!(sf[0], (Group::People, sf[0].1.clone()));
        assert_eq!(sf[0].1[0], "person.fill");
        assert_eq!(sf.iter().map(|(_, names)| names.len()).sum::<usize>(), 527);
        let theme = symbols("theme");
        assert!(
            theme
                .iter()
                .all(|(_, names)| names.iter().all(|name| name.ends_with("-symbolic")))
        );
        assert!(symbols("none").is_empty());
    }
}
