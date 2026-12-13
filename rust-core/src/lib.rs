//! UI-independent core for a gradual Loops migration to Rust.
//!
//! These routines intentionally avoid GTK and network access so they can be
//! validated independently before they are wired into the running application.

use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub mod api;
pub mod oauth;
pub mod translation;

/// Preferences shared by the native client.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct Preferences {
    pub translation_language: String,
    pub theme: String,
    pub muted: bool,
}

/// Session data kept compatible with the current GTK client JSON format.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Session {
    #[serde(default)]
    pub instance: String,
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_secret: Option<String>,
    #[serde(default)]
    pub account: Option<Account>,
}

/// Normalized account shape shared by feed, comments, and profile views.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Account {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    #[serde(alias = "avatar_url")]
    pub avatar: Option<String>,
    #[serde(default)]
    #[serde(alias = "note")]
    pub bio: String,
    #[serde(default)]
    pub followers_count: u64,
    #[serde(default)]
    pub videos_count: u64,
    #[serde(default)]
    pub likes_count: u64,
    #[serde(default)]
    #[serde(alias = "banner")]
    pub header: Option<String>,
    #[serde(default)]
    #[serde(alias = "url")]
    pub website: Option<String>,
    #[serde(default)]
    pub is_following: bool,
}

/// Normalized media metadata; the original API fields remain available to serde callers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Video {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub caption: String,
    #[serde(default)]
    pub thumbnail: Option<String>,
    #[serde(default)]
    pub video_url: Option<String>,
    #[serde(default)]
    pub author_name: String,
    #[serde(default)]
    pub is_liked: bool,
    #[serde(default)]
    pub is_bookmarked: bool,
    #[serde(default)]
    pub author_following: bool,
    #[serde(default)]
    pub account: Option<Account>,
    #[serde(default)]
    pub duration: u64,
    #[serde(default)]
    pub views_count: u64,
    #[serde(default)]
    pub likes_count: u64,
    #[serde(default)]
    pub comments_count: u64,
}

/// Comment record used by the native client.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Comment {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub account: Option<Account>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub media: Option<serde_json::Value>,
    #[serde(default)]
    pub liked: bool,
    #[serde(default)]
    pub likes_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Notification {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub account: Option<Account>,
    #[serde(default)]
    pub created_at: Option<String>,
}

pub fn system_language_code() -> String {
    for key in ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
        if let Ok(val) = std::env::var(key) {
            let trimmed = val.trim();
            if trimmed.is_empty() || trimmed == "C" || trimmed == "POSIX" {
                continue;
            }
            let lang = trimmed
                .split(['_', '-', '.', ':'])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if lang.len() == 2 && lang.bytes().all(|b| b.is_ascii_lowercase()) {
                return lang;
            }
        }
    }
    "pt".to_owned()
}

impl Preferences {
    /// Normalize language/theme choices and provide safe defaults for old files.
    pub fn normalize(&mut self) {
        if self.translation_language.trim().is_empty() {
            self.translation_language = system_language_code();
        }
        self.translation_language = self.translation_language.trim().to_ascii_lowercase();
        if !matches!(self.theme.as_str(), "system" | "light" | "dark") {
            self.theme = "system".to_owned();
        }
    }
}

fn checked_target(path: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let target = path.to_path_buf();
    let parent = target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    if target.file_name().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "target must name a file",
        ));
    }
    Ok((target, parent))
}

/// Persist JSON atomically with owner-only permissions on Unix.
/// A sibling temporary file prevents crashes from leaving truncated state.
pub fn write_json_atomic<T: Serialize>(path: impl AsRef<Path>, value: &T) -> io::Result<()> {
    let (target, parent) = checked_target(path.as_ref())?;
    fs::create_dir_all(&parent)?;

    let mut temp_name = target
        .file_name()
        .expect("checked target filename")
        .to_os_string();
    temp_name.push(format!(".{}.tmp", std::process::id()));
    let temporary = parent.join(temp_name);

    let result = (|| {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file: File = options.open(&temporary)?;
        serde_json::to_writer(&mut file, value)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        fs::rename(&temporary, &target)?;
        if let Ok(directory) = File::open(&parent) {
            let _ = directory.sync_all();
        }
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Load preferences, returning defaults for a missing file while surfacing corruption.
pub fn load_preferences(path: impl AsRef<Path>) -> io::Result<Preferences> {
    let path = path.as_ref();
    let mut preferences = match fs::read(path) {
        Ok(data) => serde_json::from_slice(&data)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Preferences::default(),
        Err(error) => return Err(error),
    };
    preferences.normalize();
    Ok(preferences)
}

/// Read a saved client session and reject incomplete credentials explicitly.
pub fn load_session(path: impl AsRef<Path>) -> io::Result<Option<Session>> {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let session: Session = serde_json::from_slice(&data)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if session.instance.trim().is_empty() || session.access_token.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(session))
}

/// Save session data using the same restricted, atomic writer as preferences.
pub fn save_session(path: impl AsRef<Path>, session: &Session) -> io::Result<()> {
    if session.instance.trim().is_empty() || session.access_token.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "session credentials are incomplete",
        ));
    }
    write_json_atomic(path, session)
}

/// Return the native desktop session path with a private config directory.
pub fn session_path() -> io::Result<PathBuf> {
    let config_root = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "user config directory is unavailable",
            )
        })?;
    let directory = config_root.join("loops");
    fs::create_dir_all(&directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    }
    Ok(directory.join("desktop-session.json"))
}

pub fn preferences_path() -> io::Result<PathBuf> {
    let config_root = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "user config directory is unavailable",
            )
        })?;
    let directory = config_root.join("loops");
    fs::create_dir_all(&directory)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    }
    Ok(directory.join("preferences.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_migrate_legacy_or_partial_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        fs::write(&path, br#"{"muted":true}"#).unwrap();
        let preferences = load_preferences(&path).unwrap();
        assert_eq!(preferences.translation_language, "pt");
        assert_eq!(preferences.theme, "system");
        assert!(preferences.muted);
    }

    #[test]
    fn preferences_reject_corrupt_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        fs::write(&path, b"not json").unwrap();
        assert_eq!(
            load_preferences(path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn atomic_json_write_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/preferences.json");
        let mut expected = Preferences {
            translation_language: "EN".into(),
            theme: "dark".into(),
            muted: true,
        };
        expected.normalize();
        write_json_atomic(&path, &expected).unwrap();
        assert_eq!(load_preferences(path).unwrap(), expected);
    }

    #[test]
    fn session_round_trip_and_incomplete_session_rejection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-session.json");
        let session = Session {
            instance: "loops.video".into(),
            access_token: "secret-token".into(),
            account: Some(Account {
                id: "123".into(),
                username: "celinho".into(),
                ..Default::default()
            }),
        };
        save_session(&path, &session).unwrap();
        assert_eq!(load_session(&path).unwrap(), Some(session));

        let bad_path = dir.path().join("bad-session.json");
        fs::write(&bad_path, br#"{"instance":"loops.video"}"#).unwrap();
        assert_eq!(load_session(bad_path).unwrap(), None);
    }
}
