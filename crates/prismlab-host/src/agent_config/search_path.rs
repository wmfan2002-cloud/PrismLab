//! Explicit read-only discovery refresh. Existing search precedence and native
//! configuration roots are preserved; no process environment is modified.

use std::{collections::BTreeMap, path::PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreshSearchPath {
    pub path: Vec<PathBuf>,
    pub notices: Vec<&'static str>,
    /// Public install-directory variables reread alongside PATH on Windows.
    /// Values stay inside the host discovery snapshot and are never returned by HTTP.
    pub variables: BTreeMap<String, PathBuf>,
}

/// Called by a trusted re-detect/launch-preview entry point. Windows reads the
/// machine/user environment through winreg's safe, sized registry reader and
/// appends new absolute directories. Other platforms retain the process PATH;
/// shell profiles are not executed. The caller shares/caches the returned path
/// for discovery, model/login planning and future authorized launches.
pub fn fresh_search_path(process_path: &[PathBuf]) -> FreshSearchPath {
    #[cfg(windows)]
    {
        match windows::read(process_path) {
            Ok((path, variables)) => FreshSearchPath {
                path,
                notices: Vec::new(),
                variables,
            },
            Err(_) => FreshSearchPath {
                path: process_path.to_vec(),
                notices: vec!["discovery_path_refresh_unavailable"],
                variables: BTreeMap::new(),
            },
        }
    }
    #[cfg(not(windows))]
    FreshSearchPath {
        path: process_path.to_vec(),
        notices: Vec::new(),
        variables: BTreeMap::new(),
    }
}

#[cfg(windows)]
mod windows {
    use std::{
        collections::{BTreeMap, BTreeSet},
        ffi::OsString,
        io,
        path::{Path, PathBuf},
    };

    use winreg::{
        RegKey,
        enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, REG_EXPAND_SZ, REG_SZ},
    };

    const MAX_TEXT_BYTES: usize = 64 * 1024;

    struct RegistryEnvironment {
        machine: Option<RegKey>,
        user: Option<RegKey>,
    }

    fn key(root: RegKey, name: &str) -> io::Result<Option<RegKey>> {
        match root.open_subkey_with_flags(name, KEY_QUERY_VALUE) {
            Ok(key) => Ok(Some(key)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn value(key: Option<&RegKey>, name: &str) -> io::Result<Option<String>> {
        let Some(key) = key else {
            return Ok(None);
        };
        let raw = match key.get_raw_value(name) {
            Ok(value) => value,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !matches!(raw.vtype, REG_SZ | REG_EXPAND_SZ)
            || raw.bytes.len() > MAX_TEXT_BYTES
            || raw.bytes.len() % 2 != 0
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let units = raw
            .bytes
            .chunks_exact(2)
            .map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]]))
            .collect::<Vec<_>>();
        let text = String::from_utf16(&units).map_err(|_| io::ErrorKind::InvalidData)?;
        let text = text.trim_end_matches('\0');
        if text.contains('\0') {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Some(text.to_owned()))
    }

    impl RegistryEnvironment {
        fn variable(&self, name: &str) -> io::Result<Option<String>> {
            // Read only directory variables named by PATH, never an auth/token
            // variable or a full environment inventory.
            let upper = name.to_ascii_uppercase();
            if name.is_empty()
                || name.len() > 128
                || !name
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '(' | ')'))
                || ["KEY", "TOKEN", "SECRET", "PASSWORD", "CREDENTIAL", "AUTH"]
                    .iter()
                    .any(|word| upper.contains(word))
            {
                return Ok(None);
            }
            if let Some(value) = value(self.user.as_ref(), name)? {
                return Ok(Some(value));
            }
            if let Some(value) = value(self.machine.as_ref(), name)? {
                return Ok(Some(value));
            }
            Ok(std::env::var_os(name).and_then(|value| value.into_string().ok()))
        }

        fn expand(&self, input: &str) -> io::Result<Option<OsString>> {
            let mut text = input.to_owned();
            for _ in 0..8 {
                let mut expanded = String::new();
                let mut rest = text.as_str();
                while let Some(start) = rest.find('%') {
                    expanded.push_str(&rest[..start]);
                    let tail = &rest[start + 1..];
                    let Some(end) = tail.find('%') else {
                        return Ok(None);
                    };
                    let Some(value) = self.variable(&tail[..end])? else {
                        return Ok(None);
                    };
                    expanded.push_str(&value);
                    rest = &tail[end + 1..];
                }
                expanded.push_str(rest);
                if expanded.len() > MAX_TEXT_BYTES {
                    return Ok(None);
                }
                if !expanded.contains('%') {
                    return Ok(Some(expanded.into()));
                }
                if expanded == text {
                    return Ok(None);
                }
                text = expanded;
            }
            Ok(None)
        }
    }

    fn path_key(path: &Path) -> String {
        path.to_string_lossy()
            .trim_end_matches(['/', '\\'])
            .to_ascii_lowercase()
    }

    pub(super) fn read(
        process_path: &[PathBuf],
    ) -> io::Result<(Vec<PathBuf>, BTreeMap<String, PathBuf>)> {
        let environment = RegistryEnvironment {
            machine: key(
                RegKey::predef(HKEY_LOCAL_MACHINE),
                r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
            )?,
            user: key(RegKey::predef(HKEY_CURRENT_USER), r"Environment")?,
        };
        let mut path = process_path.to_vec();
        let mut known = path
            .iter()
            .map(|path| path_key(path))
            .collect::<BTreeSet<_>>();
        let mut append = |entry: PathBuf| {
            if entry.is_absolute() && known.insert(path_key(&entry)) {
                path.push(entry);
            }
        };
        for root in [environment.machine.as_ref(), environment.user.as_ref()] {
            if let Some(raw) = value(root, "Path")? {
                // Expand individual entries, so one unresolved variable does
                // not discard the other newly registered directories.
                for entry in raw.split(';').filter(|entry| !entry.is_empty()) {
                    if let Some(entry) = environment.expand(entry)? {
                        append(PathBuf::from(entry));
                    }
                }
            }
        }
        // Refresh the known public package-manager directories as well as PATH.
        // Values are read by name; credentials and arbitrary settings are never enumerated.
        let mut variables = BTreeMap::new();
        for name in [
            "NPM_CONFIG_PREFIX",
            "NVM_SYMLINK",
            "NVM_HOME",
            "PNPM_HOME",
            "FNM_DIR",
            "VOLTA_HOME",
            "BUN_INSTALL",
            "YARN_GLOBAL_FOLDER",
            "CARGO_HOME",
            "UV_TOOL_BIN_DIR",
            "UV_TOOL_DIR",
            "PIPX_BIN_DIR",
            "SCOOP",
            "ChocolateyInstall",
        ] {
            if let Some(raw) = environment.variable(name)?
                && let Some(entry) = environment.expand(&raw)?
            {
                let entry = PathBuf::from(entry);
                if entry.is_absolute() {
                    variables.insert(name.to_ascii_uppercase(), entry.clone());
                }
                if matches!(
                    name,
                    "NPM_CONFIG_PREFIX"
                        | "NVM_SYMLINK"
                        | "PNPM_HOME"
                        | "UV_TOOL_BIN_DIR"
                        | "PIPX_BIN_DIR"
                ) {
                    append(entry);
                }
            }
        }
        Ok((path, variables))
    }
}
