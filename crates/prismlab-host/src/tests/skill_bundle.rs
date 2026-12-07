use super::*;

fn bundle(path: &str) -> SkillBundle {
    SkillBundle {
        files: vec![
            SkillFile {
                path: "SKILL.md".into(),
                text: "---\nname: demo\ndescription: Demo\n---\nUse the reference.".into(),
            },
            SkillFile {
                path: path.into(),
                text: "reference".into(),
            },
        ],
    }
}

#[test]
fn pinned_skill_paths_reject_aliases_escape_devices_and_executable_packages() {
    for path in [
        "../a.md",
        "/a.md",
        "a\\b.md",
        "C:/a.md",
        "a:stream.md",
        "a//b.md",
        ".git/a.md",
        "a.md ",
        "a.md.",
        "CON.md",
        "COM¹.txt",
        "lpt2.md",
        "CONOUT$.txt",
        "run.py",
        "skill.MD",
        "a?.md",
    ] {
        assert!(bundle(path).validate().is_err(), "path: {path}");
    }
    assert!(bundle("参考/方法.md").validate().is_ok());
    let mut conflicting = bundle("notes.md");
    conflicting.files.push(SkillFile {
        path: "NOTES.md/child.txt".into(),
        text: "body".into(),
    });
    assert!(conflicting.validate().is_err());
    let mut duplicate = bundle("ref.md");
    duplicate.files.push(duplicate.files[1].clone());
    assert!(duplicate.validate().is_err());
}

#[test]
fn pinned_skill_device_space_short_name_aliases_and_extensions_are_rejected() {
    // Pure validation only: never attempt to open these Windows device names.
    for path in [
        "CON .md",
        "NUL   .txt",
        "LPT1 .json",
        "COM¹ .md",
        "CON .txt/ref.md",
        "REFERE~1/a.md",
        "md",
        "json",
    ] {
        assert!(bundle(path).validate().is_err(), "accepted path: {path}");
    }
}

#[test]
fn pinned_skill_exact_count_and_body_limits_do_not_admit_one_extra() {
    let mut value = bundle("ref.md");
    while value.files.len() < MAX_SKILL_FILES {
        value.files.push(SkillFile {
            path: format!("ref-{}.md", value.files.len()),
            text: String::new(),
        });
    }
    assert!(value.validate().is_ok());
    value.files.push(SkillFile {
        path: "one-extra.md".into(),
        text: String::new(),
    });
    assert!(value.validate().is_err());
    let mut value = bundle("ref.md");
    value.files[1].text = "x".repeat(MAX_SKILL_FILE_BYTES);
    assert!(value.validate().is_ok());
    value.files[1].text.push('x');
    assert!(value.validate().is_err());
    let mut value = bundle("ref.md");
    value.files[0].text = "x".repeat(64 * 1024);
    assert!(value.validate().is_ok());
    value.files[0].text.push('x');
    assert!(value.validate().is_err());
    let mut value = SkillBundle {
        files: vec![SkillFile {
            path: "SKILL.md".into(),
            text: "x".into(),
        }],
    };
    for index in 0..4 {
        value.files.push(SkillFile {
            path: format!("ref-{index}.md"),
            text: "x".repeat(MAX_SKILL_FILE_BYTES - usize::from(index == 3)),
        });
    }
    assert!(value.validate().is_ok());
    value.files[4].text.push('x');
    assert!(value.validate().is_err());
}

#[test]
fn pinned_skill_path_limits_are_utf8_bytes_and_conflicts_are_order_independent() {
    let prefix = format!("{0}/{0}/{0}/", "a".repeat(128));
    let exact = format!("{prefix}{}.md", "b".repeat(122));
    assert_eq!(exact.len(), 512);
    assert!(bundle(&exact).validate().is_ok());
    assert!(
        bundle(&format!("{prefix}{}.md", "b".repeat(123)))
            .validate()
            .is_err()
    );
    assert!(
        bundle(&format!("{}ab.md", "汉".repeat(41)))
            .validate()
            .is_ok()
    );
    assert!(
        bundle(&format!("{}abc.md", "汉".repeat(41)))
            .validate()
            .is_err()
    );
    let mut value = bundle("ref.md/inside.txt");
    value.files.push(SkillFile {
        path: "REF.MD".into(),
        text: "x".into(),
    });
    assert!(value.validate().is_err());
    value.files.reverse();
    assert!(value.validate().is_err());
}

#[test]
fn pinned_skill_sizes_missing_entry_and_private_debug_are_checked() {
    let mut value = bundle("ref.md");
    value.files[0].text = "synthetic-private-skill-body".into();
    assert!(!format!("{value:?}").contains("synthetic-private"));
    assert!(!format!("{:?}", value.files[0]).contains("synthetic-private"));
    assert!(
        !serde_json::to_string(&value.summary())
            .unwrap()
            .contains("synthetic-private")
    );
    value.files[1].text = "x".repeat(MAX_SKILL_FILE_BYTES + 1);
    assert!(value.validate().is_err());
    value.files.remove(0);
    assert!(value.validate().is_err());
    let mut value = bundle("ref.md");
    value.files[0].path = "skill.md".into();
    assert!(value.validate().is_err());
    let mut value = bundle("ref.md");
    value.files[1].text.push('\0');
    assert!(value.validate().is_err());
}
