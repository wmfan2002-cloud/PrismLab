//! Embeds the built-in resource catalog (`resources/builtin` at the repository
//! root) into the library, so that the Web service and the desktop app ship
//! the same Skills and MCP templates without a separate data directory.

use std::{
    env,
    error::Error,
    fs,
    path::{Path, PathBuf},
};

fn collect(
    root: &Path,
    directory: &Path,
    files: &mut Vec<(String, PathBuf)>,
) -> std::io::Result<()> {
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.is_dir() {
            collect(root, &path, files)?;
        } else if let Ok(relative) = path.strip_prefix(root) {
            let relative = relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            files.push((relative, path));
        }
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let root = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?).join("../../resources/builtin");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    if root.is_dir() {
        collect(&root, &root, &mut files)?;
    }
    files.sort();
    let mut source = String::from(
        "/// Every file of `resources/builtin`, by its `/`-separated relative path.\n\
         pub(crate) static BUILTIN_FILES: &[(&str, &[u8])] = &[\n",
    );
    for (relative, absolute) in &files {
        source.push_str(&format!(
            "    ({relative:?}, include_bytes!({:?})),\n",
            absolute.to_string_lossy()
        ));
    }
    source.push_str("];\n");
    fs::write(
        Path::new(&env::var("OUT_DIR")?).join("builtin_resources.rs"),
        source,
    )?;
    Ok(())
}
