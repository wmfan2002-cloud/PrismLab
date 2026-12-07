//! Explicit, read-only capture sources for Project materials.
//! The caller streams this handle into its immutable revision store and then
//! checks `verify_unchanged`; this module never inventories the workspace.

use std::{
    error::Error,
    fmt,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MaterialFileError {
    InvalidPath,
    Forbidden,
    NotFound,
    NotFile,
    Changed,
    Unreadable,
}

impl fmt::Display for MaterialFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidPath => "material requires a normal workspace-relative file path",
            Self::Forbidden => "this path cannot be captured as a Project material",
            Self::NotFound => "the material source does not exist",
            Self::NotFile => "the material source is not a regular file",
            Self::Changed => "the material source changed during capture",
            Self::Unreadable => "the material source could not be read",
        })
    }
}

impl Error for MaterialFileError {}

/// A checked source handle, positioned at byte zero. MIME describes a safe
/// presentation category; text consumers must still handle non-UTF-8 content.
pub(crate) struct WorkspaceMaterialFile {
    pub file: File,
    pub byte_length: u64,
    pub relative_path: String,
    pub file_name: String,
    pub media_type: String,
    workspace: PathBuf,
    private_state: PathBuf,
    source: PathBuf,
    stamp: FileStamp,
    // On Windows these handles prevent renaming/replacing checked directories
    // while capture is in progress. They do not prohibit editing other files.
    _directory_guards: Vec<File>,
}

impl fmt::Debug for WorkspaceMaterialFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkspaceMaterialFile")
            .field("byte_length", &self.byte_length)
            .field("media_type", &self.media_type)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, PartialEq, Eq)]
struct FileStamp {
    length: u64,
    modified: SystemTime,
    #[cfg(windows)]
    volume: u64,
    #[cfg(windows)]
    index: u64,
    #[cfg(windows)]
    created: Option<u64>,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
    #[cfg(unix)]
    changed: (i64, i64),
}

impl WorkspaceMaterialFile {
    /// Invoke after the caller has copied all bytes. A replaced, removed or
    /// modified source is not published as a successfully captured revision.
    pub(crate) fn verify_unchanged(&self) -> Result<(), MaterialFileError> {
        if file_stamp(&self.file)? != self.stamp {
            return Err(MaterialFileError::Changed);
        }
        check_source_path(&self.workspace, &self.private_state, &self.source)
            .map_err(changed_source)?;
        let current = read_options().open(&self.source).map_err(|error| {
            if error.kind() == io::ErrorKind::NotFound {
                MaterialFileError::Changed
            } else {
                io_error(error)
            }
        })?;
        if file_stamp(&current).map_err(changed_source)? != self.stamp {
            return Err(MaterialFileError::Changed);
        }
        Ok(())
    }
}

pub(crate) fn open_workspace_material(
    workspace: &Path,
    private_state: &Path,
    relative: &str,
) -> Result<WorkspaceMaterialFile, MaterialFileError> {
    let relative_path = normalized_relative(relative)?;
    if protected_path(&relative_path) {
        return Err(MaterialFileError::Forbidden);
    }
    let workspace = canonical_directory(workspace)?;
    let private_state = canonical_directory(private_state)?;
    let source = workspace.join(&relative_path);
    let guards = guard_directories(&workspace, &relative_path)?;
    check_source_path(&workspace, &private_state, &source)?;

    let mut file = read_options().open(&source).map_err(io_error)?;
    let stamp = file_stamp(&file)?;
    let mut prefix = [0u8; 512];
    let count = stamp.length.min(prefix.len() as u64) as usize;
    file.read_exact(&mut prefix[..count]).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            MaterialFileError::Changed
        } else {
            io_error(error)
        }
    })?;
    file.seek(SeekFrom::Start(0)).map_err(io_error)?;
    let file_name = relative_path
        .rsplit('/')
        .next()
        .ok_or(MaterialFileError::InvalidPath)?
        .to_owned();
    let material = WorkspaceMaterialFile {
        file,
        byte_length: stamp.length,
        media_type: safe_media_type(&file_name, &prefix[..count]).into(),
        file_name,
        relative_path,
        workspace,
        private_state,
        source,
        stamp,
        _directory_guards: guards,
    };
    material.verify_unchanged()?;
    Ok(material)
}

pub(crate) fn normalized_relative(relative: &str) -> Result<String, MaterialFileError> {
    if relative.is_empty()
        || relative.starts_with(['/', '\\'])
        || relative
            .chars()
            .any(|c| c.is_control() || ":*?\"<>|".contains(c))
    {
        return Err(MaterialFileError::InvalidPath);
    }
    let normalized = relative.replace('\\', "/");
    for part in normalized.split('/') {
        if part.is_empty()
            || matches!(part, "." | "..")
            || part.ends_with(['.', ' '])
            || windows_device_name(part)
        {
            return Err(MaterialFileError::InvalidPath);
        }
    }
    if Path::new(&normalized)
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(MaterialFileError::InvalidPath);
    }
    Ok(normalized)
}

fn windows_device_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part).to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(*prefix).is_some_and(|number| {
            matches!(
                number,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

pub(crate) fn protected_path(relative: &str) -> bool {
    let normalized = relative.replace('\\', "/").to_ascii_lowercase();
    let parts = normalized.split('/').collect::<Vec<_>>();
    parts.iter().enumerate().any(|(index, &part)| {
        // Coding tools may keep real user checkouts under these directories.
        // Their configuration/session siblings remain private.
        if matches!(part, ".codex" | ".claude") && parts.get(index + 1) == Some(&"worktrees") {
            return false;
        }
        part == ".env"
            || part.starts_with(".env.")
            || matches!(
                part,
                ".git"
                    | ".hg"
                    | ".svn"
                    | ".prismlab"
                    | ".prismlab-owner.json"
                    | ".prismlab-owner.lock"
                    | ".prismlab-private.json"
                    | ".prismlab-conversation.json"
                    | ".ssh"
                    | ".aws"
                    | ".azure"
                    | ".gnupg"
                    | ".codex"
                    | ".claude"
                    | ".opencode"
                    | ".pi"
                    | ".gemini"
                    | ".kimi"
                    | ".qwen"
                    | ".grok"
                    | "auth.json"
                    | "credentials.json"
                    | ".credentials.json"
                    | ".claude.json"
                    | ".npmrc"
                    | ".pypirc"
                    | ".netrc"
                    | ".git-credentials"
                    | "id_rsa"
                    | "id_dsa"
                    | "id_ecdsa"
                    | "id_ed25519"
            )
            || [".pem", ".key", ".p12", ".pfx", ".kdbx"]
                .iter()
                .any(|suffix| part.ends_with(suffix))
    }) || parts.windows(2).any(|pair| {
        pair[0] == ".config" && matches!(pair[1], "opencode" | "claude" | "codex" | "pi")
    }) || parts
        .windows(3)
        .any(|parts| parts[0] == ".local" && parts[1] == "share" && parts[2] == "opencode")
}

pub(crate) fn linked(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x0000_0400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn canonical_directory(path: &Path) -> Result<PathBuf, MaterialFileError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(MaterialFileError::InvalidPath);
    }
    for ancestor in path.ancestors() {
        let metadata = fs::symlink_metadata(ancestor).map_err(io_error)?;
        if linked(&metadata) {
            return Err(MaterialFileError::Forbidden);
        }
    }
    if !fs::metadata(path).map_err(io_error)?.is_dir() {
        return Err(MaterialFileError::NotFile);
    }
    fs::canonicalize(path).map_err(io_error)
}

pub(crate) fn guard_directories(
    workspace: &Path,
    relative: &str,
) -> Result<Vec<File>, MaterialFileError> {
    #[allow(unused_mut)] // Only Windows retains handles which deny replacement.
    let mut guards = Vec::new();
    let mut directory = workspace.to_owned();
    let mut parents = relative.split('/').collect::<Vec<_>>();
    parents.pop();
    for part in std::iter::once("").chain(parents) {
        if !part.is_empty() {
            directory.push(part);
        }
        let metadata = fs::symlink_metadata(&directory).map_err(io_error)?;
        if linked(&metadata) {
            return Err(MaterialFileError::Forbidden);
        }
        if !metadata.is_dir() {
            return Err(MaterialFileError::NotFile);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let file = OpenOptions::new()
                .read(true)
                .share_mode(0x0000_0001 | 0x0000_0002)
                .custom_flags(0x0200_0000 | 0x0020_0000)
                .open(&directory)
                .map_err(io_error)?;
            let metadata = file.metadata().map_err(io_error)?;
            if linked(&metadata) || !metadata.is_dir() {
                return Err(MaterialFileError::Forbidden);
            }
            guards.push(file);
        }
    }
    Ok(guards)
}

fn check_source_path(
    workspace: &Path,
    private_state: &Path,
    source: &Path,
) -> Result<(), MaterialFileError> {
    let relative = source
        .strip_prefix(workspace)
        .map_err(|_| MaterialFileError::Forbidden)?;
    let mut component_path = workspace.to_owned();
    for component in relative.components() {
        component_path.push(component);
        if linked(&fs::symlink_metadata(&component_path).map_err(io_error)?) {
            return Err(MaterialFileError::Forbidden);
        }
    }
    let actual = fs::canonicalize(source).map_err(io_error)?;
    if !actual.starts_with(workspace)
        || actual.starts_with(private_state)
        || protected_path(&actual.to_string_lossy())
    {
        return Err(MaterialFileError::Forbidden);
    }
    if !fs::symlink_metadata(source).map_err(io_error)?.is_file() {
        return Err(MaterialFileError::NotFile);
    }
    Ok(())
}

fn read_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Hold a read-only snapshot source. An existing writer is reported as
        // unreadable instead of racing a capture; no source is modified.
        options.share_mode(0x0000_0001).custom_flags(0x0020_0000);
    }
    options
}

fn file_stamp(file: &File) -> Result<FileStamp, MaterialFileError> {
    let metadata = file.metadata().map_err(io_error)?;
    if linked(&metadata) {
        return Err(MaterialFileError::Forbidden);
    }
    if !metadata.is_file() {
        return Err(MaterialFileError::NotFile);
    }
    #[cfg(windows)]
    let info = winapi_util::file::information(file).map_err(io_error)?;
    #[cfg(windows)]
    if info.number_of_links() != 1 {
        return Err(MaterialFileError::Forbidden);
    }
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    #[cfg(unix)]
    if metadata.nlink() != 1 {
        return Err(MaterialFileError::Forbidden);
    }
    Ok(FileStamp {
        length: metadata.len(),
        modified: metadata.modified().map_err(io_error)?,
        #[cfg(windows)]
        volume: info.volume_serial_number(),
        #[cfg(windows)]
        index: info.file_index(),
        #[cfg(windows)]
        created: info.creation_time(),
        #[cfg(unix)]
        device: metadata.dev(),
        #[cfg(unix)]
        inode: metadata.ino(),
        #[cfg(unix)]
        changed: (metadata.ctime(), metadata.ctime_nsec()),
    })
}

fn io_error(error: io::Error) -> MaterialFileError {
    match error.kind() {
        io::ErrorKind::NotFound => MaterialFileError::NotFound,
        _ => MaterialFileError::Unreadable,
    }
}

fn changed_source(error: MaterialFileError) -> MaterialFileError {
    match error {
        MaterialFileError::Unreadable => error,
        _ => MaterialFileError::Changed,
    }
}

fn safe_media_type(name: &str, prefix: &[u8]) -> &'static str {
    let lower = name.to_ascii_lowercase();
    let extension = lower.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    let compound_text_extension = lower.ends_with(".env.example") || lower.ends_with(".d.ts");
    let env_example = matches!(
        lower.as_str(),
        ".env.example" | ".env.sample" | ".env.template"
    );
    if lower == ".env" || (lower.starts_with(".env.") && !env_example) {
        return "application/octet-stream";
    }
    if matches!(
        extension,
        "html" | "htm" | "xhtml" | "shtml" | "mhtml" | "svg" | "xml" | "drawio"
    ) {
        return "text/plain";
    }
    if prefix.len() >= 24 && prefix.starts_with(b"\x89PNG\r\n\x1a\n") && &prefix[12..16] == b"IHDR"
    {
        return "image/png";
    }
    if prefix.starts_with(b"\xff\xd8\xff") {
        return "image/jpeg";
    }
    if prefix.len() >= 10 && (prefix.starts_with(b"GIF87a") || prefix.starts_with(b"GIF89a")) {
        return "image/gif";
    }
    if prefix.len() >= 16 && prefix.starts_with(b"RIFF") && &prefix[8..12] == b"WEBP" {
        return "image/webp";
    }
    if prefix.starts_with(b"%PDF-") {
        return "application/pdf";
    }
    if !looks_like_text(prefix) {
        return "application/octet-stream";
    }
    if compound_text_extension {
        return "text/plain";
    }
    if matches!(
        lower.as_str(),
        "makefile"
            | "dockerfile"
            | "justfile"
            | "procfile"
            | "gemfile"
            | "rakefile"
            | "cmakelists.txt"
            | "cargo.lock"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "license"
            | "readme"
            | "copying"
            | "authors"
            | "changelog"
            | "codeowners"
            | ".gitignore"
            | ".gitattributes"
            | ".gitmodules"
            | ".editorconfig"
            | ".dockerignore"
            | ".eslintrc"
            | ".prettierrc"
            | ".babelrc"
            | ".nvmrc"
            | ".npmrc"
            | ".yarnrc"
            | ".browserslistrc"
            | ".node-version"
            | ".rust-version"
            | ".python-version"
            | ".env.example"
            | ".env.sample"
            | ".env.template"
            | ".clang-format"
            | ".flake8"
            | ".pylintrc"
            | ".mailmap"
            | ".prettierrc.json"
    ) {
        return "text/plain";
    }
    match extension {
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "json" | "ipynb" => "application/json",
        "txt" | "jsonl" | "ndjson" | "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf"
        | "properties" | "log" | "py" | "rs" | "js" | "mjs" | "cjs" | "ts" | "cts" | "mts"
        | "tsx" | "jsx" | "vue" | "svelte" | "astro" | "css" | "scss" | "sass" | "less"
        | "styl" | "mdx" | "c" | "cc" | "cpp" | "h" | "hpp" | "java" | "kt" | "kts" | "swift"
        | "zig" | "lua" | "rb" | "php" | "cs" | "dart" | "ex" | "exs" | "hs" | "ml" | "mli"
        | "nix" | "proto" | "graphql" | "gql" | "prisma" | "tf" | "tfvars" | "hcl" | "cmake"
        | "mk" | "lock" | "rst" | "adoc" | "org" | "typ" | "go" | "r" | "rmd" | "jl" | "sh"
        | "fish" | "bash" | "zsh" | "ps1" | "bat" | "cmd" | "sql" | "tex" | "bib" | "diff"
        | "patch" | "gitignore" | "gitattributes" | "gitmodules" | "editorconfig"
        | "dockerignore" => "text/plain",
        _ => "application/octet-stream",
    }
}

fn looks_like_text(prefix: &[u8]) -> bool {
    let text = match std::str::from_utf8(prefix) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() => {
            // The fixed-size header can end in the middle of a UTF-8 scalar.
            let Ok(text) = std::str::from_utf8(&prefix[..error.valid_up_to()]) else {
                return false;
            };
            text
        }
        Err(_) => return false,
    };
    !text.chars().any(|character| {
        character == '\0'
            || (character.is_control() && !matches!(character, '\t' | '\n' | '\r' | '\u{000c}'))
    })
}

#[cfg(test)]
#[path = "tests/material_files.rs"]
mod tests;
