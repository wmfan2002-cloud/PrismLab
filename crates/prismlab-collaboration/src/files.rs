use crate::CollaborationError as E;
use std::{fs, path::Path};

/// SQLite may write sidecars on open. Reject pre-existing aliases before handing
/// any of those paths to SQLite; the private directory is already lease-owned.
pub(crate) fn check_database(path: &Path) -> Result<(), E> {
    if !path.is_absolute() {
        return Err(E::InvalidInput);
    }
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let candidate = Path::new(&name);
        let metadata = match fs::symlink_metadata(candidate) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(E::Storage),
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(E::Forbidden);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(E::Forbidden);
            }
            let file = fs::OpenOptions::new()
                .read(true)
                .custom_flags(0x0020_0000)
                .open(candidate)
                .map_err(|_| E::Storage)?;
            if winapi_util::file::information(&file)
                .map_err(|_| E::Storage)?
                .number_of_links()
                != 1
            {
                return Err(E::Forbidden);
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if metadata.nlink() != 1 {
                return Err(E::Forbidden);
            }
        }
    }
    Ok(())
}
