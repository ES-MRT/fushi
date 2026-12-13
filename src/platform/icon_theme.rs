//! Icon Theme spec 0.13: find the file of a named icon in a theme, its parents and `hicolor`.
//! https://specifications.freedesktop.org/icon-theme/latest/

use std::collections::HashMap;
use std::path::PathBuf;

use crate::platform::xdg;

// XPM is left out: BK's Image decodes only PNG and SVG.
const EXTENSIONS: [&str; 2] = ["png", "svg"];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Fixed,
    Scalable,
    Threshold,
}

struct Dir {
    path: String,
    size: u32,
    scale: u32,
    min: u32,
    max: u32,
    threshold: u32,
    kind: Kind,
}

impl Dir {
    fn matches(&self, size: u32, scale: u32) -> bool {
        self.scale == scale
            && match self.kind {
                Kind::Fixed => self.size == size,
                Kind::Scalable => (self.min..=self.max).contains(&size),
                Kind::Threshold => (self.size.saturating_sub(self.threshold)
                    ..=self.size.saturating_add(self.threshold))
                    .contains(&size),
            }
    }

    // The spec's DirectorySizeDistance, with its Threshold typos fixed to use (Size ± Threshold) * Scale.
    fn distance(&self, size: u32, scale: u32) -> u32 {
        let wanted = size.saturating_mul(scale);
        let (low, high) = match self.kind {
            Kind::Fixed => (self.size, self.size),
            Kind::Scalable => (self.min, self.max),
            Kind::Threshold => (
                self.size.saturating_sub(self.threshold),
                self.size.saturating_add(self.threshold),
            ),
        };
        let (low, high) = (
            low.saturating_mul(self.scale),
            high.saturating_mul(self.scale),
        );
        low.saturating_sub(wanted).max(wanted.saturating_sub(high))
    }
}

pub struct Theme {
    dirs: Vec<Dir>,
    inherits: Vec<String>,
}

/// An `index.theme`: its `Directories` and `ScaledDirectories` with their keys, and `Inherits`.
pub fn parse_index(contents: &str) -> Theme {
    let groups = xdg::key_file(contents);
    let main = xdg::group(&groups, "Icon Theme");
    let list = |key| {
        main.and_then(|group| group.get(key))
            .map(|value| xdg::list(value, ','))
            .unwrap_or_default()
    };
    let dirs = [list("Directories"), list("ScaledDirectories")]
        .concat()
        .into_iter()
        .filter_map(|path| {
            let group = xdg::group(&groups, &path)?;
            let number = |key, default| {
                group
                    .get(key)
                    .and_then(|value| value.trim().parse().ok())
                    .unwrap_or(default)
            };
            let size = number("Size", 0);
            (size > 0).then(|| Dir {
                size,
                scale: number("Scale", 1),
                min: number("MinSize", size),
                max: number("MaxSize", size),
                threshold: number("Threshold", 2),
                kind: match group.get("Type").map(str::trim) {
                    Some("Fixed") => Kind::Fixed,
                    Some("Scalable") => Kind::Scalable,
                    _ => Kind::Threshold,
                },
                path,
            })
        })
        .collect();
    Theme {
        dirs,
        inherits: list("Inherits"),
    }
}

// hicolor's index.theme ships in its own package, which a system can lack (a Nix profile) while apps still install
// their icons into hicolor: its standard dirs then, as GTK's built-in hicolor index.
fn builtin_hicolor() -> Theme {
    let contexts = [
        "apps",
        "mimetypes",
        "places",
        "devices",
        "status",
        "actions",
        "categories",
        "emblems",
    ];
    let sizes = [16, 22, 24, 32, 36, 48, 64, 72, 96, 128, 192, 256, 512];
    let dirs = contexts
        .iter()
        .flat_map(|context| {
            let fixed = sizes.map(|size| Dir {
                path: format!("{size}x{size}/{context}"),
                size,
                scale: 1,
                min: size,
                max: size,
                threshold: 2,
                kind: Kind::Threshold,
            });
            let scalable = Dir {
                path: format!("scalable/{context}"),
                size: 16,
                scale: 1,
                min: 1,
                max: 512,
                threshold: 2,
                kind: Kind::Scalable,
            };
            fixed.into_iter().chain([scalable])
        })
        .collect();
    Theme {
        dirs,
        inherits: Vec::new(),
    }
}

/// The icon base dirs, in order, with the themes read from them once.
pub struct Icons {
    bases: Vec<PathBuf>,
    themes: HashMap<String, Option<Theme>>,
}

impl Icons {
    pub fn new(bases: Vec<PathBuf>) -> Self {
        Self {
            bases,
            themes: HashMap::new(),
        }
    }

    /// The spec's FindBestIcon: each theme tries every name before its parents; then `hicolor`, then the bare base dirs.
    pub fn find(&mut self, names: &[&str], size: u32, scale: u32, theme: &str) -> Option<PathBuf> {
        let mut seen = Vec::new();
        self.find_in(names, size, scale, theme, &mut seen)
            .or_else(|| self.find_in(names, size, scale, "hicolor", &mut seen))
            .or_else(|| {
                names.iter().find_map(|name| {
                    self.bases
                        .iter()
                        .flat_map(|base| {
                            EXTENSIONS.map(|extension| base.join(format!("{name}.{extension}")))
                        })
                        .find(|path| path.is_file())
                })
            })
    }

    fn find_in(
        &mut self,
        names: &[&str],
        size: u32,
        scale: u32,
        theme: &str,
        seen: &mut Vec<String>,
    ) -> Option<PathBuf> {
        if seen.iter().any(|known| known == theme) {
            return None;
        }
        seen.push(theme.to_owned());
        if !self.themes.contains_key(theme) {
            // Lossy: old themes carry Latin-1 comments, and the first index.theme found is the theme's.
            let index = self
                .bases
                .iter()
                .find_map(|base| std::fs::read(base.join(theme).join("index.theme")).ok());
            let index = index.map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
            let definition = index
                .as_deref()
                .map(parse_index)
                .or_else(|| (theme == "hicolor").then(builtin_hicolor));
            self.themes.insert(theme.to_owned(), definition);
        }
        let found = {
            let definition = self.themes.get(theme)?.as_ref()?;
            names
                .iter()
                .find_map(|name| self.lookup(definition, name, theme, size, scale))
        };
        found.or_else(|| {
            let parents = self.themes.get(theme)?.as_ref()?.inherits.clone();
            parents
                .iter()
                .find_map(|parent| self.find_in(names, size, scale, parent, seen))
        })
    }

    /// The spec's LookupIcon: the first file in a directory that matches the size, else the closest one.
    fn lookup(
        &self,
        theme: &Theme,
        name: &str,
        theme_name: &str,
        size: u32,
        scale: u32,
    ) -> Option<PathBuf> {
        let files = || {
            theme.dirs.iter().flat_map(move |dir| {
                self.bases.iter().flat_map(move |base| {
                    EXTENSIONS.map(|extension| {
                        (
                            dir,
                            base.join(theme_name)
                                .join(&dir.path)
                                .join(format!("{name}.{extension}")),
                        )
                    })
                })
            })
        };
        files()
            .find(|(dir, path)| dir.matches(size, scale) && path.is_file())
            .or_else(|| {
                files()
                    .filter(|(_, path)| path.is_file())
                    .min_by_key(|(dir, _)| dir.distance(size, scale))
            })
            .map(|(_, path)| path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn write(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    #[test]
    fn index_defaults_and_size_rules_follow_the_spec() {
        let theme = parse_index(
            "[Icon Theme]\nName=T\nInherits=Parent, hicolor\nDirectories=16x16/places,scalable/places,48x48@2/places\n\n[16x16/places]\nSize=16\nType=Fixed\n\n[scalable/places]\nSize=64\nType=Scalable\nMinSize=8\nMaxSize=512\n\n[48x48@2/places]\nSize=48\nScale=2\n",
        );
        assert_eq!(theme.inherits, ["Parent", "hicolor"]);
        let [fixed, scalable, threshold] = &theme.dirs[..] else {
            panic!()
        };
        assert!(fixed.matches(16, 1) && !fixed.matches(17, 1));
        assert!(scalable.matches(500, 1) && !scalable.matches(500, 2));
        assert!(
            threshold.kind == Kind::Threshold
                && threshold.matches(50, 2)
                && !threshold.matches(51, 2)
        );
        assert_eq!(fixed.distance(32, 1), 16);
        assert_eq!(scalable.distance(4, 1), 4);
        assert_eq!(threshold.distance(20, 1), 72);
        let huge = parse_index(
            "[Icon Theme]\nDirectories=s\n[s]\nSize=64 \nScale=2\nType=Scalable\nMaxSize=4294967295\n",
        );
        assert!(huge.dirs[0].kind == Kind::Scalable && huge.dirs[0].size == 64);
        assert_eq!(huge.dirs[0].distance(16, 1), 112);
    }

    #[test]
    fn find_walks_names_then_parents_then_hicolor_then_bare_dirs() {
        let root = std::env::temp_dir().join(format!("fushi-icon-theme-{}", std::process::id()));
        let (user, system) = (root.join("user"), root.join("system"));
        write(
            &user.join("Mine/index.theme"),
            "[Icon Theme]\nInherits=Base\nDirectories=32x32/places\n[32x32/places]\nSize=32\nType=Fixed\n",
        );
        write(&user.join("Mine/32x32/places/folder.png"), "mine");
        write(
            &system.join("Base/index.theme"),
            "[Icon Theme]\nDirectories=16x16/places,64x64/places\n[16x16/places]\nSize=16\nType=Fixed\n[64x64/places]\nSize=64\nType=Fixed\n",
        );
        write(&system.join("Base/16x16/places/folder-documents.svg"), "16");
        write(&system.join("Base/64x64/places/folder-documents.svg"), "64");
        write(
            &system.join("hicolor/index.theme"),
            "[Icon Theme]\nDirectories=48x48/apps\n[48x48/apps]\nSize=48\n",
        );
        write(&system.join("hicolor/48x48/apps/editor.png"), "editor");
        write(&system.join("loose.png"), "loose");
        let mut icons = Icons::new(vec![user.clone(), system.clone()]);
        let base = system.join("Base");
        assert_eq!(
            icons.find(&["folder-documents", "folder"], 32, 1, "Mine"),
            Some(user.join("Mine/32x32/places/folder.png"))
        );
        assert_eq!(
            icons.find(&["folder-documents"], 56, 1, "Mine"),
            Some(base.join("64x64/places/folder-documents.svg"))
        );
        assert_eq!(
            icons.find(&["folder-documents"], 20, 1, "Mine"),
            Some(base.join("16x16/places/folder-documents.svg"))
        );
        assert_eq!(
            icons.find(&["editor"], 128, 1, "Mine"),
            Some(system.join("hicolor/48x48/apps/editor.png"))
        );
        assert_eq!(
            icons.find(&["loose"], 16, 1, "Missing"),
            Some(system.join("loose.png"))
        );
        assert_eq!(icons.find(&["nothing"], 16, 1, "Mine"), None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn hicolor_without_its_index_uses_the_standard_dirs() {
        let root = std::env::temp_dir().join(format!("fushi-hicolor-{}", std::process::id()));
        write(&root.join("hicolor/48x48/apps/foot.png"), "48");
        write(&root.join("hicolor/scalable/apps/foot.svg"), "svg");
        let mut icons = Icons::new(vec![root.clone()]);
        assert_eq!(
            icons.find(&["foot"], 48, 1, "Missing"),
            Some(root.join("hicolor/48x48/apps/foot.png"))
        );
        assert_eq!(
            icons.find(&["foot"], 128, 1, "Missing"),
            Some(root.join("hicolor/scalable/apps/foot.svg"))
        );
        fs::remove_dir_all(root).unwrap();
    }
}
