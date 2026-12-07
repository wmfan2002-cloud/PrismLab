use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

#[test]
fn permission_overlay_is_private_exact_and_never_replaces_existing_files() {
    let root = std::env::temp_dir().join(format!(
        "prismlab-dsh-overlay-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&root).unwrap();
    let patch = paths(&root).unwrap();
    assert!(!prepared(&root, &patch));
    prepare(&root, &patch).unwrap();
    assert!(prepared(&root, &patch));
    let value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&patch).unwrap()).unwrap();
    assert_eq!(value[0]["insert"][0]["id"], "prismlab-permission");
    assert!(
        value[0]["insert"][0]["name"]
            .as_str()
            .unwrap()
            .starts_with("file://")
    );
    assert!(prepare(&root, &patch).is_err());
    fs::write(plugin_path(&patch), "changed").unwrap();
    assert!(!prepared(&root, &patch));
    assert!(!valid_path(&root, &root.join("../outside.json")));
    assert!(!valid_path(&root, &root.join("arbitrary.json")));
    assert_eq!(root.parent(), Some(std::env::temp_dir().as_path()));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn permission_plugin_urls_encode_spaces_and_unicode() {
    let root = std::env::temp_dir().join("模型 space");
    let url = file_url(&root.join("test.mjs")).unwrap();
    assert!(url.contains("%20"));
    assert!(url.contains("%E6%A8%A1"));
    assert!(!url.contains('\\'));
    #[cfg(windows)]
    assert_eq!(
        file_url(Path::new(r"\\server\shared folder\test.mjs")).unwrap(),
        "file://server/shared%20folder/test.mjs"
    );
}
