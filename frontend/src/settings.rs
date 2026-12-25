//! What the Settings dialog changes, and the file that remembers it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{env, fs, io};

use slint::Color;
use toml_edit::{DocumentMut, Item, Value};

use crate::{AccentSource, SettingsForm, theme};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub accent: AccentSource,
    /// Remembered while another source is in use, so that switching back brings it back.
    pub custom_accent: Color,
    pub reduced_motion: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            accent: AccentSource::System,
            custom_accent: theme::PRESETS[0].1,
            reduced_motion: false,
        }
    }
}

impl Settings {
    pub fn to_form(self) -> SettingsForm {
        SettingsForm {
            accent: self.accent,
            custom_accent: theme::to_hex(self.custom_accent).into(),
            reduced_motion: self.reduced_motion,
        }
    }

    /// Takes over what's in the form, except for a custom accent that isn't a colour (yet).
    pub fn updated(self, form: &SettingsForm) -> Self {
        Self {
            accent: form.accent,
            custom_accent: theme::parse_hex(&form.custom_accent).unwrap_or(self.custom_accent),
            reduced_motion: form.reduced_motion,
        }
    }
}

const ACCENT: &str = "accent";
const CUSTOM_ACCENT: &str = "custom_accent";
const REDUCED_MOTION: &str = "reduced_motion";

const SOURCES: [(&str, AccentSource); 3] = [
    ("system", AccentSource::System),
    ("neutral", AccentSource::Neutral),
    ("custom", AccentSource::Custom),
];

/// `None` if there's no home directory to put it in.
pub fn path() -> Option<PathBuf> {
    path_in(env::var_os("XDG_CONFIG_HOME"), env::home_dir())
}

fn path_in(config_home: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    let config = config_home
        .map(PathBuf::from)
        // The XDG specification says to ignore anything else.
        .filter(|dir| dir.is_absolute())
        .or_else(|| Some(home?.join(".config")))?;
    Some(config.join("miragevm").join("config.toml"))
}

/// Reads the settings. Whatever is missing or not understood keeps its default, so a file from
/// another version still works. The error is a message for the user.
pub fn load(path: &Path) -> Result<Settings, String> {
    let file = read(path)?;
    let text = |key| file.get(key).and_then(Item::as_str);
    let default = Settings::default();
    Ok(Settings {
        accent: text(ACCENT)
            .and_then(|name| SOURCES.iter().find(|source| source.0 == name))
            .map_or(default.accent, |source| source.1),
        custom_accent: text(CUSTOM_ACCENT)
            .and_then(theme::parse_hex)
            .unwrap_or(default.custom_accent),
        reduced_motion: file
            .get(REDUCED_MOTION)
            .and_then(Item::as_bool)
            .unwrap_or(default.reduced_motion),
    })
}

/// Writes the settings, leaving comments and everything else in the file alone. The error is a
/// message for the user.
pub fn save(path: &Path, settings: &Settings) -> Result<(), String> {
    let mut file = read(path)?;
    let source = SOURCES.iter().find(|source| source.1 == settings.accent);
    let source = source.expect("every source has a name").0;
    set(&mut file, ACCENT, source);
    set(
        &mut file,
        CUSTOM_ACCENT,
        theme::to_hex(settings.custom_accent),
    );
    set(&mut file, REDUCED_MOTION, settings.reduced_motion);
    replace(path, &file.to_string()).map_err(|error| format!("Couldn't save config.toml: {error}"))
}

fn read(path: &Path) -> Result<DocumentMut, String> {
    match fs::read_to_string(path) {
        // Overwriting a file with a typo in it would throw away what someone wrote by hand.
        Ok(text) => text.parse().map_err(|_| {
            "config.toml has a syntax error. Until it's fixed, changes aren't saved.".into()
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(DocumentMut::new()),
        Err(error) => Err(format!("Couldn't read config.toml: {error}")),
    }
}

/// Sets a value and keeps the comment behind it.
fn set(file: &mut DocumentMut, key: &str, value: impl Into<Value>) {
    let mut value = value.into();
    if let Some(old) = file.get(key).and_then(Item::as_value) {
        *value.decor_mut() = old.decor().clone();
    }
    file[key] = Item::Value(value);
}

/// Swaps the file for a new one, so that a crash can't leave half of it behind.
fn replace(path: &Path, text: &str) -> io::Result<()> {
    // Someone may keep their configuration elsewhere and link to it. The link has to survive.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let new = path.with_extension("toml.new");
    fs::write(&new, text)?;
    fs::rename(new, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CUSTOM: Settings = Settings {
        accent: AccentSource::Custom,
        custom_accent: Color::from_rgb_u8(0x12, 0xab, 0xef),
        reduced_motion: true,
    };

    /// An empty directory that's gone again after the test.
    struct Dir(PathBuf);

    impl Dir {
        fn new(test: &str) -> Self {
            let name = format!("miragevm-settings-{test}-{}", std::process::id());
            let dir = env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self, text: &str) -> PathBuf {
            let path = self.0.join("config.toml");
            fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn follows_the_xdg_specification() {
        let find = |config_home: Option<&str>, home: Option<&str>| {
            path_in(config_home.map(Into::into), home.map(Into::into))
        };
        let expected = |path: &str| Some(PathBuf::from(path));
        assert_eq!(
            find(Some("/cfg"), Some("/home/me")),
            expected("/cfg/miragevm/config.toml")
        );
        for ignored in [None, Some(""), Some("relative/dir")] {
            assert_eq!(
                find(ignored, Some("/home/me")),
                expected("/home/me/.config/miragevm/config.toml")
            );
        }
        assert_eq!(find(None, None), None);
    }

    #[test]
    fn remembers_everything() {
        let dir = Dir::new("remembers");
        let path = dir.0.join("not/there/yet/config.toml");
        assert_eq!(load(&path), Ok(Settings::default()));
        for (_, accent) in SOURCES {
            let settings = Settings { accent, ..CUSTOM };
            save(&path, &settings).unwrap();
            assert_eq!(load(&path), Ok(settings));
        }
        let files = fs::read_dir(path.parent().unwrap()).unwrap().count();
        assert_eq!(files, 1, "no temporary file stays behind");
    }

    #[test]
    fn writes_plain_toml() {
        let dir = Dir::new("plain");
        let path = dir.file("");
        save(&path, &CUSTOM).unwrap();
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            "accent = \"custom\"\ncustom_accent = \"#12abef\"\nreduced_motion = true\n"
        );
    }

    #[test]
    fn leaves_the_rest_of_the_file_alone() {
        let dir = Dir::new("rest");
        let path = dir.file(
            "# Mine\naccent = \"system\" # for now\nlater = 1\n\n[storage]\naccent = \"other\"\n",
        );
        save(&path, &CUSTOM).unwrap();
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            "# Mine\naccent = \"custom\" # for now\nlater = 1\ncustom_accent = \"#12abef\"\n\
             reduced_motion = true\n\n[storage]\naccent = \"other\"\n"
        );
    }

    #[test]
    fn values_it_does_not_understand_become_defaults() {
        let dir = Dir::new("values");
        let path = dir.file("accent = \"plaid\"\ncustom_accent = 7\nreduced_motion = true\n");
        let expected = Settings {
            reduced_motion: true,
            ..Settings::default()
        };
        assert_eq!(load(&path), Ok(expected));
    }

    #[test]
    fn a_broken_file_is_reported_and_not_overwritten() {
        let dir = Dir::new("broken");
        let path = dir.file("accent = \"neutral");
        assert!(load(&path).is_err());
        assert!(save(&path, &CUSTOM).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), "accent = \"neutral");
    }

    #[test]
    fn a_linked_file_stays_a_link() {
        let dir = Dir::new("link");
        let target = dir.file("");
        let link = dir.0.join("link.toml");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        save(&link, &CUSTOM).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(load(&target), Ok(CUSTOM));
    }

    #[test]
    fn an_unfinished_colour_changes_nothing() {
        let form = |custom_accent: &str| SettingsForm {
            custom_accent: custom_accent.into(),
            ..CUSTOM.to_form()
        };
        assert_eq!(CUSTOM.updated(&form("#12ab")), CUSTOM);
        let red = Color::from_rgb_u8(255, 0, 0);
        assert_eq!(CUSTOM.updated(&form("#ff0000")).custom_accent, red);
    }
}
