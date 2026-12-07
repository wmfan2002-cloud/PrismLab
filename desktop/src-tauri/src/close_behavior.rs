//! Desktop-owned close preference with atomic, symlink-safe persistence.

use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};

pub const FILE_NAME: &str = "desktop-close-behavior.json";
const MAX_PREF_BYTES: u64 = 4_096;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CloseBehavior {
    #[default]
    Ask,
    Tray,
    Quit,
}

impl CloseBehavior {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "ask" => Some(Self::Ask),
            "tray" => Some(Self::Tray),
            "quit" => Some(Self::Quit),
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct Preference {
    behavior: CloseBehavior,
}

#[derive(Clone, Copy, Debug)]
pub struct Snapshot {
    pub behavior: CloseBehavior,
    pub revision: u64,
    pub persisted: bool,
}

#[derive(Debug)]
pub struct CloseBehaviorStore {
    path: PathBuf,
    state: Mutex<Snapshot>,
}

impl CloseBehaviorStore {
    pub fn new(path: PathBuf) -> Self {
        let value = read_json_limited(&path);
        let saved = value
            .as_ref()
            .and_then(|value| value.get("behavior"))
            .and_then(|value| value.as_str())
            .and_then(CloseBehavior::parse);
        let legacy = saved.is_none()
            && value.as_ref().is_some_and(|value| {
                value.get("closeToTray").and_then(|v| v.as_bool()) == Some(true)
            });
        let store = Self {
            path,
            state: Mutex::new(Snapshot {
                behavior: saved.unwrap_or(if legacy {
                    CloseBehavior::Tray
                } else {
                    CloseBehavior::Ask
                }),
                revision: 0,
                persisted: saved.is_some(),
            }),
        };
        if legacy && let Err(error) = store.set(CloseBehavior::Tray) {
            eprintln!("PrismLab Desktop: could not migrate close preference: {error}");
        }
        store
    }

    pub fn snapshot(&self) -> Snapshot {
        *self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn set(&self, behavior: CloseBehavior) -> io::Result<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("close preference lock failed"))?;
        self.save(&mut state, behavior)
    }

    #[cfg(test)]
    pub fn sync_from_web(&self, revision: u64, behavior: CloseBehavior) -> io::Result<bool> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| io::Error::other("close preference lock failed"))?;
        if state.revision != revision {
            return Ok(false);
        }
        self.save(&mut state, behavior)?;
        Ok(true)
    }

    fn save(&self, state: &mut Snapshot, behavior: CloseBehavior) -> io::Result<()> {
        if state.persisted && state.behavior == behavior {
            return Ok(());
        }
        write_atomic(&self.path, &Preference { behavior })?;
        state.behavior = behavior;
        state.persisted = true;
        state.revision += 1;
        Ok(())
    }
}

fn read_json_limited(path: &Path) -> Option<serde_json::Value> {
    let file = crate::connection::open_regular_file_nofollow(path).ok()?;
    let metadata = file.metadata().ok()?;
    if metadata.len() > MAX_PREF_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_PREF_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_PREF_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn write_atomic(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    write_bytes_atomic_safe(path, &bytes)
}

pub(crate) fn write_bytes_atomic_safe(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if !metadata.is_file() || crate::connection::is_symlink_or_reparse(&metadata) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "destination is not a supported regular file",
                ));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }

    let suffix = crate::config::fresh_id().map_err(io::Error::other)?;
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{suffix}.tmp"));
    let temporary = path.with_file_name(name);

    let write_result = (|| -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.flush()?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }

    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}
