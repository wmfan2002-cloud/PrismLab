use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
    workspace: PathBuf,
    private: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-material-file-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        let workspace = root.join("workspace");
        let private = root.join("private");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir(&private).unwrap();
        Self {
            root,
            workspace,
            private,
        }
    }

    fn write(&self, name: &str, content: &[u8]) {
        let path = self.workspace.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn open(&self, path: &str) -> Result<WorkspaceMaterialFile, MaterialFileError> {
        open_workspace_material(&self.workspace, &self.private, path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let (Ok(root), Ok(temp)) = (
            fs::canonicalize(&self.root),
            fs::canonicalize(std::env::temp_dir()),
        ) && root.starts_with(temp)
            && root.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .starts_with("prismlab-material-file-")
            })
        {
            let _ = fs::remove_dir_all(root);
        }
    }
}

#[test]
fn opens_nested_utf8_named_file_at_zero_and_preserves_all_bytes() {
    let fixture = Fixture::new();
    let bytes = "# 实验记录\nseed = 42\n".as_bytes();
    fixture.write("notes/实验.md", bytes);
    let mut source = fixture.open("notes\\实验.md").unwrap();
    assert_eq!(source.relative_path, "notes/实验.md");
    assert_eq!(source.file_name, "实验.md");
    assert_eq!(source.media_type, "text/markdown");
    assert_eq!(source.byte_length, bytes.len() as u64);
    let mut read = Vec::new();
    source.file.read_to_end(&mut read).unwrap();
    assert_eq!(read, bytes);
    source.verify_unchanged().unwrap();
    assert!(!format!("{source:?}").contains("notes"));
}

#[test]
fn invalid_path_syntax_is_rejected_before_filesystem_access() {
    let fixture = Fixture::new();
    for path in [
        "",
        "/outside",
        "\\outside",
        "C:\\outside",
        "C:outside",
        "../x",
        "x/../y",
        "./x",
        "x//y",
        "x/",
        "x:stream",
        "x. ",
        "x.",
        "NUL",
        "con.txt",
        "LPT1.txt",
        "COM²",
        "x\0y",
        "x?y",
    ] {
        assert_eq!(
            fixture.open(path).unwrap_err(),
            MaterialFileError::InvalidPath,
            "{path:?}"
        );
    }
}

#[test]
fn known_credentials_and_native_private_paths_are_not_materials() {
    let fixture = Fixture::new();
    for path in [
        ".env",
        "docs/.ENV.local",
        "auth.json",
        "credentials.json",
        ".credentials.json",
        ".git/config",
        ".codex/config.toml",
        ".claude/settings.json",
        ".pi/agent/sessions/data.json",
        ".opencode/auth.json",
        ".aws/credentials",
        ".config/opencode/opencode.json",
        ".local/share/opencode/session/data.json",
        ".ssh/id_rsa",
        ".prismlab/state.json",
        "keys/client.KEY",
        ".npmrc",
        "private.pfx",
    ] {
        assert_eq!(
            fixture.open(path).unwrap_err(),
            MaterialFileError::Forbidden,
            "{path}"
        );
    }
    fixture.write("docs/environment.md", b"documentation");
    fixture.open("docs/environment.md").unwrap();
}

#[test]
fn rejects_private_state_even_when_it_is_inside_the_workspace() {
    let fixture = Fixture::new();
    let private = fixture.workspace.join("state");
    fs::create_dir(&private).unwrap();
    fs::write(private.join("lab.sqlite"), b"private").unwrap();
    assert_eq!(
        open_workspace_material(&fixture.workspace, &private, "state/lab.sqlite").unwrap_err(),
        MaterialFileError::Forbidden
    );
}

#[test]
fn checks_native_private_ancestors_but_allows_managed_working_copies() {
    let fixture = Fixture::new();
    let native_root = fixture.workspace.join(".codex");
    fs::create_dir(&native_root).unwrap();
    fs::write(native_root.join("config.toml"), b"provider configuration").unwrap();
    assert_eq!(
        open_workspace_material(&native_root, &fixture.private, "config.toml").unwrap_err(),
        MaterialFileError::Forbidden
    );
    let checkout = native_root.join("worktrees").join("project");
    fs::create_dir_all(&checkout).unwrap();
    fs::write(checkout.join("report.md"), b"ordinary project material").unwrap();
    open_workspace_material(&checkout, &fixture.private, "report.md").unwrap();
    assert!(!protected_path(".claude/worktrees/project/src/main.rs"));
    assert!(protected_path(".codex/worktrees/project/.env"));
}

#[test]
fn distinguishes_missing_files_directories_and_bad_roots() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture.open("missing.txt").unwrap_err(),
        MaterialFileError::NotFound
    );
    fs::create_dir(fixture.workspace.join("directory")).unwrap();
    assert_eq!(
        fixture.open("directory").unwrap_err(),
        MaterialFileError::NotFile
    );
    fixture.write("file.txt", b"content");
    assert_eq!(
        fixture.open("file.txt/child").unwrap_err(),
        MaterialFileError::NotFile
    );
    assert_eq!(
        open_workspace_material(Path::new("relative"), &fixture.private, "file.txt").unwrap_err(),
        MaterialFileError::InvalidPath
    );
    assert_eq!(
        open_workspace_material(
            &fixture.workspace.join("file.txt"),
            &fixture.private,
            "anything"
        )
        .unwrap_err(),
        MaterialFileError::NotFile
    );
}

#[test]
fn refuses_hard_linked_source() {
    let fixture = Fixture::new();
    let outside = fixture.private.join("ordinary.txt");
    fs::write(&outside, b"not exportable through an alias").unwrap();
    fs::hard_link(outside, fixture.workspace.join("alias.txt")).unwrap();
    assert_eq!(
        fixture.open("alias.txt").unwrap_err(),
        MaterialFileError::Forbidden
    );
}

#[test]
fn recognizes_supported_binary_signatures_and_keeps_active_content_inert() {
    let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01";
    for (name, bytes, expected) in [
        ("figure.bin", png.as_slice(), "image/png"),
        ("photo.jpg", b"\xff\xd8\xff\xe0".as_slice(), "image/jpeg"),
        ("clip.gif", b"GIF89a\x01\0\x01\0".as_slice(), "image/gif"),
        (
            "plot.webp",
            b"RIFF\x08\0\0\0WEBPVP8 ".as_slice(),
            "image/webp",
        ),
        ("paper.pdf", b"%PDF-1.7\n".as_slice(), "application/pdf"),
        (
            "fake.png",
            b"<html>not a PNG</html>".as_slice(),
            "application/octet-stream",
        ),
        ("active.html", png.as_slice(), "text/plain"),
        (
            "figure.svg",
            b"<svg onload='run()'/>".as_slice(),
            "text/plain",
        ),
        (
            "unknown.bin",
            b"\0\xff".as_slice(),
            "application/octet-stream",
        ),
    ] {
        let fixture = Fixture::new();
        fixture.write(name, bytes);
        let source = fixture.open(name).unwrap();
        assert_eq!(source.media_type, expected, "{name}");
    }
}

#[test]
fn text_presentation_never_selects_executable_mime_types() {
    for (name, expected) in [
        ("data.csv", "text/csv"),
        ("data.tsv", "text/tab-separated-values"),
        ("result.json", "application/json"),
        ("notebook.ipynb", "application/json"),
        ("source.js", "text/plain"),
        ("source.ps1", "text/plain"),
        ("paper.tex", "text/plain"),
        ("Dockerfile", "text/plain"),
        ("README", "text/plain"),
    ] {
        assert_eq!(safe_media_type(name, b"content"), expected);
    }
    assert_eq!(
        safe_media_type("empty.png", b""),
        "application/octet-stream"
    );
}

#[test]
fn common_dotfiles_lockfiles_and_modern_source_are_plain_text() {
    for name in [
        ".gitignore",
        ".editorconfig",
        "Cargo.lock",
        "Dockerfile",
        "App.vue",
        "config.env.example",
        "types.d.ts",
    ] {
        assert_eq!(safe_media_type(name, b"content"), "text/plain", "{name}");
    }
    assert_eq!(
        safe_media_type(".ENV", b"SECRET=value"),
        "application/octet-stream"
    );
    assert_eq!(
        safe_media_type(".env.production", b"SECRET=value"),
        "application/octet-stream"
    );
    assert_eq!(
        safe_media_type(".env.example", b"KEY=example"),
        "text/plain"
    );
    assert_eq!(
        safe_media_type("App.vue", b"<script>\0binary</script>"),
        "application/octet-stream"
    );
}

#[test]
fn header_probe_is_bounded_and_stream_is_rewound() {
    let fixture = Fixture::new();
    let content = vec![b'a'; 8 * 1024];
    fixture.write("large.txt", &content);
    let mut source = fixture.open("large.txt").unwrap();
    assert_eq!(source.byte_length, content.len() as u64);
    assert_eq!(source.file.stream_position().unwrap(), 0);
    let mut copied = Vec::new();
    io::copy(&mut source.file, &mut copied).unwrap();
    source.verify_unchanged().unwrap();
    assert_eq!(copied, content);
}

#[cfg(windows)]
#[test]
fn windows_source_handle_denies_writing_and_replacement_during_capture() {
    let fixture = Fixture::new();
    fixture.write("source.txt", b"stable");
    let source = fixture.open("source.txt").unwrap();
    assert!(
        OpenOptions::new()
            .write(true)
            .open(fixture.workspace.join("source.txt"))
            .is_err()
    );
    assert!(
        fs::rename(
            fixture.workspace.join("source.txt"),
            fixture.workspace.join("other.txt")
        )
        .is_err()
    );
    source.verify_unchanged().unwrap();
}

#[cfg(unix)]
#[test]
fn unix_detects_a_mutated_or_replaced_source() {
    let fixture = Fixture::new();
    fixture.write("source.txt", b"original");
    let source = fixture.open("source.txt").unwrap();
    fixture.write("source.txt", b"changed and longer");
    assert_eq!(source.verify_unchanged(), Err(MaterialFileError::Changed));
    drop(source);
    let source = fixture.open("source.txt").unwrap();
    fs::rename(
        fixture.workspace.join("source.txt"),
        fixture.workspace.join("old.txt"),
    )
    .unwrap();
    fixture.write("source.txt", b"changed and longer");
    assert_eq!(source.verify_unchanged(), Err(MaterialFileError::Changed));
}

#[cfg(unix)]
#[test]
fn unix_rejects_leaf_and_ancestor_symlinks() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    fs::write(fixture.private.join("outside.txt"), b"private").unwrap();
    symlink(
        fixture.private.join("outside.txt"),
        fixture.workspace.join("leaf.txt"),
    )
    .unwrap();
    symlink(&fixture.private, fixture.workspace.join("directory")).unwrap();
    assert_eq!(
        fixture.open("leaf.txt").unwrap_err(),
        MaterialFileError::Forbidden
    );
    assert_eq!(
        fixture.open("directory/outside.txt").unwrap_err(),
        MaterialFileError::Forbidden
    );
}

#[test]
fn stable_errors_do_not_disclose_paths_or_io_diagnostics() {
    assert_eq!(
        io_error(io::Error::new(io::ErrorKind::NotFound, "private path")),
        MaterialFileError::NotFound
    );
    assert_eq!(
        io_error(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private path"
        )),
        MaterialFileError::Unreadable
    );
    assert_eq!(
        io_error(io::Error::other("private path")),
        MaterialFileError::Unreadable
    );
    assert_eq!(
        changed_source(MaterialFileError::Forbidden),
        MaterialFileError::Changed
    );
    assert_eq!(
        changed_source(MaterialFileError::Unreadable),
        MaterialFileError::Unreadable
    );
    for error in [
        MaterialFileError::InvalidPath,
        MaterialFileError::Forbidden,
        MaterialFileError::NotFound,
        MaterialFileError::NotFile,
        MaterialFileError::Changed,
        MaterialFileError::Unreadable,
    ] {
        assert!(!error.to_string().contains("private path"));
    }
}
