use std::{collections::HashMap, ffi::OsString, fs, path::PathBuf};

use crate::Result;

#[derive(Debug)]
pub struct Options {
    pub workspace: PathBuf,
    pub private_state: PathBuf,
    pub project: String,
    pub agent_config: PathBuf,
    pub smoke: bool,
    pub smoke_root: Option<tempfile::TempDir>,
}

impl Options {
    pub fn parse(args: impl IntoIterator<Item = OsString>, data_root: PathBuf) -> Result<Self> {
        let mut args = args.into_iter();
        let mut values = HashMap::new();
        let mut smoke = false;
        while let Some(flag) = args.next() {
            if flag == "--smoke" && !smoke {
                smoke = true;
            } else if [
                "--workspace",
                "--private-state",
                "--project",
                "--agent-config-root",
            ]
            .iter()
            .any(|v| flag == *v)
            {
                let value = args
                    .next()
                    .filter(|v| !v.to_string_lossy().starts_with("--"))
                    .ok_or("启动参数缺少值。")?;
                if values.insert(flag, value).is_some() {
                    return Err("启动参数重复。".into());
                }
            } else {
                return Err(
                    "支持 --workspace、--private-state、--project、--agent-config-root 或独立的 --smoke。".into(),
                );
            }
        }
        if smoke && !values.is_empty() {
            return Err("--smoke 必须单独使用，不能连接真实工作区。".into());
        }
        let smoke_root = if smoke {
            Some(
                tempfile::Builder::new()
                    .prefix("prismlab-desktop-smoke-")
                    .tempdir()
                    .map_err(|_| "无法创建临时验收目录。")?,
            )
        } else {
            None
        };
        let root = smoke_root
            .as_ref()
            .map_or(data_root.join("PrismLab"), |v| v.path().to_owned());
        let project = values
            .remove(&OsString::from("--project"))
            .unwrap_or_else(|| OsString::from(if smoke { "desktop-smoke" } else { "first-lab" }))
            .into_string()
            .map_err(|_| "Project 标识必须是有效文本。")?;
        if !valid_id(&project, 64) {
            return Err(
                "Project 标识须为 1–64 位字母、数字、横线或下划线，并以字母或数字开头。".into(),
            );
        }
        let workspace = values
            .remove(&OsString::from("--workspace"))
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("workspaces").join(&project));
        let private_state = values
            .remove(&OsString::from("--private-state"))
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("state").join(&project));
        let agent_config = values
            .remove(&OsString::from("--agent-config-root"))
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("agent-config"));
        if !agent_config.is_absolute()
            || agent_config
                .components()
                .any(|part| part == std::path::Component::ParentDir)
        {
            return Err("渠道目录必须是没有上级跳转的绝对路径。".into());
        }
        fs::create_dir_all(&workspace).map_err(|_| "无法创建工作区或私有状态目录。")?;
        {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder
                .create(&private_state)
                .map_err(|_| "无法创建工作区或私有状态目录。")?;
        }
        #[cfg(unix)]
        {
            if let Some(parent) = private_state.parent()
                && parent.starts_with(&root)
            {
                secure_unix_dir_nofollow(parent, "无法设置私有状态父目录权限。")?;
            }
            secure_unix_dir_nofollow(
                &private_state,
                "私有状态目录必须是常规目录，不能是符号链接。",
            )?;
            if fs::symlink_metadata(&agent_config).is_ok() {
                secure_unix_dir_nofollow(&agent_config, "无法设置渠道配置目录权限。")?;
            }
        }
        Ok(Self {
            workspace: fs::canonicalize(workspace).map_err(|_| "无法解析工作区目录。")?,
            private_state: fs::canonicalize(private_state).map_err(|_| "无法解析私有状态目录。")?,
            project,
            agent_config,
            smoke,
            smoke_root,
        })
    }
}

#[cfg(unix)]
fn secure_unix_dir_nofollow(path: &std::path::Path, error_message: &str) -> Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
    const NOFOLLOW_NONBLOCK: i32 = 0x0000_8000 | 0x0000_0800;
    #[cfg(all(
        target_os = "linux",
        not(any(target_arch = "aarch64", target_arch = "arm"))
    ))]
    const NOFOLLOW_NONBLOCK: i32 = 0x0002_0000 | 0x0000_0800;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    const NOFOLLOW_NONBLOCK: i32 = 0x0000_0100 | 0x0000_0004;
    #[cfg(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    options.custom_flags(NOFOLLOW_NONBLOCK);
    let handle = options.open(path).map_err(|_| error_message.to_owned())?;
    let meta = handle.metadata().map_err(|_| error_message.to_owned())?;
    if !meta.is_dir() || meta.is_symlink() {
        return Err(error_message.to_owned());
    }
    handle
        .set_permissions(fs::Permissions::from_mode(0o700))
        .map_err(|_| error_message.to_owned())
}

pub fn valid_id(value: &str, maximum: usize) -> bool {
    !value.is_empty()
        && value.len() <= maximum
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || v == b'-' || v == b'_')
}

pub fn fresh_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| "无法生成安全的本地启动标识。")?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(all(test, unix))]
mod unix_tests {
    use std::{
        ffi::OsString,
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    use super::Options;

    #[test]
    fn private_state_directories_use_0700_and_reject_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let parsed = Options::parse([], root.path().to_owned()).unwrap();
        let state_mode = fs::metadata(&parsed.private_state)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(state_mode, 0o700);
        let parent_mode = fs::metadata(parsed.private_state.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(parent_mode, 0o700);

        let real_target = root.path().join("real-target");
        fs::create_dir(&real_target).unwrap();
        let link_state = root.path().join("state-link");
        symlink(&real_target, &link_state).unwrap();
        let err = Options::parse(
            [
                OsString::from("--private-state"),
                link_state.into_os_string(),
            ],
            root.path().to_owned(),
        );
        assert!(err.is_err());
    }
}
