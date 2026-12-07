//! Anonymous GitHub import. Resolve the ref once, then read the complete
//! selected tree and all supported files at that immutable commit. A package
//! with unsupported attachments remains a preview and is never filtered into
//! a different, supposedly complete Skill.

use std::{
    collections::BTreeMap,
    io::Read,
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use oauth2::url::Url;
use prismlab_domain::{SkillUrlError, validate_public_skill_url, validate_resolved_ips};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ureq::{
    config::Config,
    unversioned::{
        resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
};

use super::{
    RemoteSkillOrigin, ResourceInput, ResourceReceipt, SkillBundle, SkillFile, SkillFinding, io,
    validation,
};
use crate::agent_config::{AgentConfigError, AgentConfigService};

const DEADLINE: Duration = Duration::from_secs(90);
const MAX_METADATA: usize = 4 * 1024 * 1024;
const MAX_DIRECTORY_DEPTH: usize = 16;
const MAX_DNS_THREADS: usize = 16;

static DNS_LOOKUP_THREADS: AtomicUsize = AtomicUsize::new(0);

struct DnsThreadPermit;

impl DnsThreadPermit {
    fn try_acquire() -> Option<Self> {
        let mut current = DNS_LOOKUP_THREADS.load(Ordering::Acquire);
        loop {
            if current >= MAX_DNS_THREADS {
                return None;
            }
            match DNS_LOOKUP_THREADS.compare_exchange_weak(
                current,
                current + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(Self),
                Err(observed) => current = observed,
            }
        }
    }
}

impl Drop for DnsThreadPermit {
    fn drop(&mut self) {
        DNS_LOOKUP_THREADS.fetch_sub(1, Ordering::Release);
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteSkillRequest {
    pub repository: String,
    #[serde(default)]
    pub revision: String,
    #[serde(default)]
    pub directory: String,
    pub resource_id: String,
    pub name: String,
    pub description: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct RemoteSkillFile {
    pub path: String,
    pub byte_length: Option<u64>,
    pub limitation: Option<String>,
    /// Complete UTF-8 content where supported, for the user's preview.
    pub text: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RemoteSkillPreview {
    pub preview_id: String,
    pub resource_id: String,
    pub name: String,
    pub description: String,
    pub origin: RemoteSkillOrigin,
    pub files: Vec<RemoteSkillFile>,
    pub complete: bool,
    pub importable: bool,
    pub notices: Vec<String>,
    pub findings: Vec<SkillFinding>,
    pub held_on_import: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteSkillImport {
    pub command_id: String,
    pub preview_id: String,
    pub resource_id: String,
    pub confirmed: bool,
}

struct Prepared {
    expires: Instant,
    request: RemoteSkillRequest,
    bundle: SkillBundle,
    origin: RemoteSkillOrigin,
}

#[derive(Default)]
pub(crate) struct RemoteSkillPreviews(Mutex<BTreeMap<String, Prepared>>);

impl std::fmt::Debug for RemoteSkillPreviews {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RemoteSkillPreviews([REDACTED])")
    }
}

fn failure(reason: &'static str) -> AgentConfigError {
    AgentConfigError::InvalidInput(reason)
}

fn invalid_public_url(error: SkillUrlError) -> AgentConfigError {
    failure(match error {
        SkillUrlError::HttpsRequired => "公开技能导入仅接受 HTTPS 地址。",
        SkillUrlError::EmbeddedCredentials => "公开技能导入不接受包含凭据的地址。",
        SkillUrlError::CredentialQueryParameter => "匿名技能导入不接受凭据查询参数。",
        SkillUrlError::NonPublicIp | SkillUrlError::NoResolvedAddresses => {
            "公开技能导入不能访问本地或非公网地址。"
        }
        _ => "公开技能地址无效，请使用公开 GitHub 仓库地址。",
    })
}

/// The same DNS answer is checked and handed to ureq for connection, so the
/// socket layer cannot perform a second, unchecked lookup.
#[derive(Debug, Default)]
struct PublicResolver;

impl Resolver for PublicResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        if uri.scheme_str() != Some("https") {
            return Err(ureq::Error::BadUri(
                "public Skill imports require HTTPS".into(),
            ));
        }
        let authority = uri
            .authority()
            .ok_or_else(|| ureq::Error::BadUri("public Skill URL has no host".into()))?;
        let host = authority
            .host()
            .trim_start_matches('[')
            .trim_end_matches(']');
        let port = authority.port_u16().unwrap_or(443);
        if port != 443 {
            return Err(ureq::Error::BadUri("port not allowed".into()));
        }
        let host = host.to_owned();
        let resolved = if timeout.after.is_not_happening() {
            (host.as_str(), port)
                .to_socket_addrs()
                .map_err(ureq::Error::Io)?
                .collect::<Vec<_>>()
        } else {
            let permit = DnsThreadPermit::try_acquire()
                .ok_or_else(|| ureq::Error::Timeout(timeout.reason))?;
            let (sender, receiver) = mpsc::sync_channel(1);
            let spawned = thread::Builder::new()
                .name("prismlab-skill-dns".into())
                .spawn(move || {
                    let _permit = permit;
                    let result = (host.as_str(), port)
                        .to_socket_addrs()
                        .map(|addresses| addresses.collect::<Vec<_>>());
                    let _ = sender.send(result);
                });
            if spawned.is_err() {
                return Err(ureq::Error::HostNotFound);
            }
            match receiver.recv_timeout(*timeout.after) {
                Ok(Ok(addresses)) => addresses,
                Ok(Err(error)) => return Err(ureq::Error::Io(error)),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err(ureq::Error::Timeout(timeout.reason));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(ureq::Error::HostNotFound);
                }
            }
        };
        let ips: Vec<IpAddr> = resolved.iter().map(SocketAddr::ip).collect();
        validate_resolved_ips(&ips).map_err(|_| ureq::Error::HostNotFound)?;

        let mut addresses = DefaultResolver::default().empty();
        let ip_family = config.ip_family();
        for address in ip_family.keep_wanted(resolved.into_iter()).take(16) {
            addresses.push(address);
        }
        if addresses.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(addresses)
    }
}

fn client() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .build();
    ureq::Agent::with_parts(config, DefaultConnector::default(), PublicResolver)
}

fn fetch(
    agent: &ureq::Agent,
    url: &Url,
    deadline: Instant,
    max: usize,
) -> Result<Vec<u8>, AgentConfigError> {
    validate_public_skill_url(url.as_str()).map_err(invalid_public_url)?;
    let left = deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(|| failure("公开仓库读取已超时，请重新读取预览。"))?;
    let request = ureq::http::Request::builder()
        .uri(url.as_str())
        .header("accept", "application/vnd.github+json")
        .header("accept-encoding", "identity")
        .header("user-agent", "PrismLab-public-skill-import")
        .body(Vec::<u8>::new())
        .map_err(|_| failure("公开仓库地址不合法。"))?;
    let request = agent
        .configure_request(request)
        .timeout_global(Some(left))
        .build();
    let mut response = agent
        .run(request)
        .map_err(|_| failure("公开仓库连接失败，请检查网络后重新读取。"))?;
    match response.status().as_u16() {
        200 => {}
        403 | 429 => {
            return Err(failure(
                "匿名仓库访问被限制，请稍后重新读取；PrismLab不会使用本机账号或令牌。",
            ));
        }
        404 => {
            return Err(failure(
                "找不到公开仓库、版本或目录。请核对输入；私有仓库不能匿名导入。",
            ));
        }
        300..=399 => {
            return Err(failure(
                "仓库地址已重定向，请填写它的新公开地址后重新读取。",
            ));
        }
        _ => return Err(failure("公开仓库没有返回可读取内容，请稍后重新读取。")),
    }
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| failure("公开仓库响应没有读完，请重新读取预览。"))?;
    if bytes.len() > max {
        return Err(failure(
            "所选目录的仓库响应超过读取上限。请选择较小的完整技能目录。",
        ));
    }
    Ok(bytes)
}

fn api_url(owner: &str, repo: &str, tail: &[&str]) -> Result<Url, AgentConfigError> {
    if [owner, repo]
        .into_iter()
        .chain(tail.iter().copied())
        .any(|segment| {
            segment.is_empty()
                || segment == "."
                || segment == ".."
                || segment
                    .chars()
                    .any(|ch| ch.is_whitespace() || ch.is_control() || matches!(ch, '/' | '\\'))
        })
    {
        return Err(failure("公开仓库地址不合法。"));
    }
    let mut url =
        Url::parse("https://api.github.com/").map_err(|_| failure("公开仓库地址不合法。"))?;
    url.path_segments_mut()
        .map_err(|_| failure("公开仓库地址不合法。"))?
        .extend(["repos", owner, repo])
        .extend(tail);
    Ok(url)
}

fn json(agent: &ureq::Agent, url: &Url, deadline: Instant) -> Result<Value, AgentConfigError> {
    serde_json::from_slice(&fetch(agent, url, deadline, MAX_METADATA)?)
        .map_err(|_| failure("公开仓库目录响应不完整或格式不符。"))
}

fn oid(value: Option<&str>) -> Result<String, AgentConfigError> {
    let value = value.ok_or_else(|| failure("仓库没有返回准确提交身份。"))?;
    if value.len() != 40 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(failure("仓库没有返回准确提交身份。"));
    }
    Ok(value.to_owned())
}

fn repository(input: &str) -> Result<(String, String), AgentConfigError> {
    validate_public_skill_url(input).map_err(invalid_public_url)?;
    let url = Url::parse(input).map_err(|_| failure("请填写GitHub公开仓库根地址。"))?;
    if url.scheme() != "https"
        || url.host_str() != Some("github.com")
        || url.port().is_some()
        || !url.username().is_empty()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(failure(
            "请填写https://github.com/所有者/仓库；分支和技能目录在各自字段填写。",
        ));
    }
    let parts = url.path().trim_matches('/').split('/').collect::<Vec<_>>();
    if parts.len() != 2
        || parts.iter().any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        })
    {
        return Err(failure(
            "请填写GitHub仓库根地址，分支和技能目录在各自字段填写。",
        ));
    }
    let repo = parts[1].strip_suffix(".git").unwrap_or(parts[1]);
    if repo.is_empty() {
        return Err(failure("仓库名称不能为空。"));
    }
    Ok((parts[0].into(), repo.into()))
}

fn validate_revision(input: &str) -> Result<&str, AgentConfigError> {
    if input.len() > 240 || input.chars().any(char::is_control) {
        return Err(failure("请核对保存名称、用途说明与仓库版本。"));
    }
    let revision = if input.trim().is_empty() {
        "HEAD"
    } else {
        input.trim()
    };
    if revision == "."
        || revision == ".."
        || revision
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || matches!(ch, '/' | '\\'))
    {
        return Err(failure("请核对保存名称、用途说明与仓库版本。"));
    }
    Ok(revision)
}

fn reserved_windows_name(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) {
        return true;
    }
    for prefix in ["COM", "LPT"] {
        if let Some(suffix) = stem.strip_prefix(prefix)
            && ["1", "2", "3", "4", "5", "6", "7", "8", "9", "¹", "²", "³"].contains(&suffix)
        {
            return true;
        }
    }
    false
}

fn has_safe_segments(path: &str, reject_reserved: bool) -> bool {
    if path.is_empty()
        || path.len() > 512
        || path.contains(['\\', '~'])
        || path
            .chars()
            .any(|ch| ch.is_control() || "<>:\"|?*".contains(ch))
    {
        return false;
    }
    !path.split('/').any(|part| {
        part.is_empty()
            || part.len() > 128
            || part.starts_with('.')
            || part.ends_with(['.', ' '])
            || (reject_reserved && reserved_windows_name(part))
    })
}

fn safe_path(path: &str) -> bool {
    has_safe_segments(path, true)
}

fn supported_text_extension(path: &str) -> bool {
    let Some((stem, extension)) = path
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
    else {
        return false;
    };
    !stem.is_empty()
        && ["md", "txt", "json", "yaml", "yml", "toml", "csv"]
            .contains(&extension.to_ascii_lowercase().as_str())
}

fn directory(input: &str) -> Result<String, AgentConfigError> {
    let input = input.trim_matches('/');
    if !input.is_empty()
        && (input.split('/').count() > MAX_DIRECTORY_DEPTH || !has_safe_segments(input, false))
    {
        return Err(failure(
            "技能目录需填写仓库内的相对路径，不含隐藏项、绝对路径或路径穿越。",
        ));
    }
    Ok(input.into())
}

fn classify_tree_entries(
    entries: &[Value],
    complete: bool,
) -> Result<(Vec<RemoteSkillFile>, Vec<String>), AgentConfigError> {
    let mut files = Vec::new();
    let mut notices = Vec::new();
    if !complete {
        notices.push("仓库目录清单已截断，当前预览不是完整包，不能保存。".into());
    }
    for entry in entries.iter().filter(|entry| entry["type"] != "tree") {
        let path = entry["path"]
            .as_str()
            .ok_or_else(|| failure("仓库文件路径不完整。"))?
            .to_owned();
        let byte_length = entry["size"].as_u64();
        let limitation = if entry["type"] == "commit" {
            Some("子模块不属于当前完整文本包，请选它自己的公开仓库。".into())
        } else if entry["mode"] == "120000" {
            Some("符号链接暂不支持，不能把它当普通文件导入。".into())
        } else if !safe_path(&path) {
            Some("文件路径包含隐藏项、保留名、非法字符或路径跳转段。".into())
        } else if !supported_text_extension(&path) {
            Some("脚本、二进制或此附件格式暂不支持完整保存。".into())
        } else if byte_length.is_none() {
            Some("仓库没有报告此文件的准确字节数。".into())
        } else if byte_length.is_some_and(|length| {
            length
                > if path == "SKILL.md" {
                    64 * 1024
                } else {
                    128 * 1024
                }
        }) {
            Some("文件超过文本包单文件大小上限。".into())
        } else {
            None
        };
        files.push(RemoteSkillFile {
            path,
            byte_length,
            limitation,
            text: None,
        });
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    if files.is_empty() || files.len() > 64 {
        notices.push("完整包须含1–64个文件。请选较小的技能目录；文件不会被筛掉后保存。".into());
    }
    if !files.iter().any(|file| file.path == "SKILL.md") {
        notices.push("所选目录根部没有SKILL.md。".into());
    }
    if files.iter().fold(0_u64, |total, file| {
        total.saturating_add(file.byte_length.unwrap_or(0))
    }) > 512 * 1024
    {
        notices.push("完整包超过512KiB总正文上限。".into());
    }
    if files.len() <= 64 && files.iter().all(|file| file.limitation.is_none()) {
        let shape = SkillBundle {
            files: files
                .iter()
                .map(|file| SkillFile {
                    path: file.path.clone(),
                    text: "preview".into(),
                })
                .collect(),
        };
        if shape.validate().is_err() {
            notices.push("完整包的路径、入口或大小写冲突不符合保存要求。".into());
        }
    }
    Ok((files, notices))
}

fn should_fetch_raw_files(complete: bool, notices: &[String], files: &[RemoteSkillFile]) -> bool {
    complete && notices.is_empty() && files.iter().all(|file| file.limitation.is_none())
}

fn raw_file_url(
    owner: &str,
    repo: &str,
    commit_id: &str,
    directory: &str,
    file_path: &str,
) -> Result<Url, AgentConfigError> {
    if [owner, repo, commit_id]
        .into_iter()
        .any(|part| part.is_empty() || part == "." || part == "..")
        || !safe_path(file_path)
    {
        return Err(failure("公开仓库文件路径不合法。"));
    }
    let file_segments = file_path.split('/').collect::<Vec<_>>();
    if file_segments
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return Err(failure("公开仓库文件路径不合法。"));
    }
    let dir_segments = directory
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    if dir_segments
        .iter()
        .any(|part| *part == "." || *part == "..")
    {
        return Err(failure("公开仓库目录路径不合法。"));
    }
    let mut url = Url::parse("https://raw.githubusercontent.com/")
        .map_err(|_| failure("公开仓库地址不合法。"))?;
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| failure("公开仓库地址不合法。"))?;
        segments.extend([owner, repo, commit_id]);
        segments.extend(dir_segments);
        segments.extend(file_segments);
    }
    Ok(url)
}

fn tree(
    agent: &ureq::Agent,
    owner: &str,
    repo: &str,
    sha: &str,
    recursive: bool,
    deadline: Instant,
) -> Result<Value, AgentConfigError> {
    let mut url = api_url(owner, repo, &["git", "trees", sha])?;
    if recursive {
        url.query_pairs_mut().append_pair("recursive", "1");
    }
    json(agent, &url, deadline)
}

impl AgentConfigService {
    /// Explicit user action; it performs anonymous requests outside the file
    /// lock. The saved preview, not a mutable branch, is later imported.
    pub fn preview_remote_skill(
        &self,
        mut request: RemoteSkillRequest,
    ) -> Result<RemoteSkillPreview, AgentConfigError> {
        validation::identifier(&request.resource_id)?;
        if request.name.trim().is_empty()
            || request.name.trim() != request.name
            || request.name.len() > 240
            || request.name.chars().any(char::is_control)
            || request.description.len() > 2048
        {
            return Err(failure("请核对保存名称、用途说明与仓库版本。"));
        }
        let (owner, repo) = repository(&request.repository)?;
        request.repository = format!("https://github.com/{owner}/{repo}");
        request.directory = directory(&request.directory)?;
        let revision = validate_revision(&request.revision)?;
        let agent = client();
        let deadline = Instant::now() + DEADLINE;
        let commit = json(
            &agent,
            &api_url(&owner, &repo, &["commits", revision])?,
            deadline,
        )?;
        let commit_id = oid(commit["sha"].as_str())?;
        let mut tree_id = oid(commit["commit"]["tree"]["sha"].as_str())?;
        for component in request.directory.split('/').filter(|part| !part.is_empty()) {
            let listing = tree(&agent, &owner, &repo, &tree_id, false, deadline)?;
            if listing["truncated"] == true {
                return Err(failure("仓库没有返回完整目录。请选择较小的完整技能目录。"));
            }
            let item = listing["tree"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|item| item["path"].as_str() == Some(component) && item["type"] == "tree")
                .ok_or_else(|| failure("找不到所选技能目录，请核对仓库内相对路径。"))?;
            tree_id = oid(item["sha"].as_str())?;
        }
        let listing = tree(&agent, &owner, &repo, &tree_id, true, deadline)?;
        let complete = listing["truncated"] == false;
        let entries = listing["tree"]
            .as_array()
            .ok_or_else(|| failure("仓库没有返回技能目录清单。"))?;
        let (mut files, mut notices) = classify_tree_entries(entries, complete)?;
        // Read complete contents only when the complete manifest fits the
        // existing package contract. Every unsupported attachment is visible.
        if should_fetch_raw_files(complete, &notices, &files) {
            for file in files.iter_mut().filter(|file| file.limitation.is_none()) {
                let url = raw_file_url(&owner, &repo, &commit_id, &request.directory, &file.path)?;
                let bytes = fetch(&agent, &url, deadline, 128 * 1024)?;
                if Some(bytes.len() as u64) != file.byte_length {
                    return Err(failure(
                        "文件内容与完整目录的字节数不一致，请重新读取预览。",
                    ));
                }
                match String::from_utf8(bytes) {
                    Ok(text) => file.text = Some(text),
                    Err(_) => {
                        file.limitation = Some("文件不是UTF-8文本，不能完整导入当前文本包。".into())
                    }
                }
            }
        }
        let bundle = SkillBundle {
            files: files
                .iter()
                .filter_map(|file| {
                    file.text.as_ref().map(|text| SkillFile {
                        path: file.path.clone(),
                        text: text.clone(),
                    })
                })
                .collect(),
        };
        let all_read = files
            .iter()
            .all(|file| file.limitation.is_none() && file.text.is_some());
        let valid = all_read && bundle.validate().is_ok();
        if all_read && !valid {
            notices.push("完整文本包的路径、控制字符或入口内容不符合保存要求。".into());
        }
        let importable = complete && notices.is_empty() && valid;
        let findings = super::skill_review::inspect_skill(&bundle);
        let origin = RemoteSkillOrigin {
            repository: request.repository.clone(),
            requested_ref: revision.into(),
            commit: commit_id,
            directory: request.directory.clone(),
        };
        let preview_id = io::random_id()?;
        if importable {
            let mut previews = self
                .remote_skill_previews
                .0
                .lock()
                .map_err(|_| AgentConfigError::StorageUnavailable)?;
            let now = Instant::now();
            previews.retain(|_, value| value.expires > now);
            if previews.len() >= 16 {
                return Err(AgentConfigError::Busy);
            }
            previews.insert(
                preview_id.clone(),
                Prepared {
                    expires: now + Duration::from_secs(600),
                    request: request.clone(),
                    bundle,
                    origin: origin.clone(),
                },
            );
        }
        Ok(RemoteSkillPreview {
            preview_id,
            resource_id: request.resource_id,
            name: request.name,
            description: request.description,
            origin,
            files,
            complete,
            importable,
            notices,
            held_on_import: !findings.is_empty(),
            findings,
        })
    }

    pub fn import_remote_skill(
        &self,
        request: RemoteSkillImport,
    ) -> Result<ResourceReceipt, AgentConfigError> {
        if !request.confirmed {
            return Err(AgentConfigError::ConfirmationRequired);
        }
        validation::identifier(&request.command_id)?;
        validation::identifier(&request.resource_id)?;
        match self.resource_operation(&request.command_id) {
            Ok(receipt)
                if receipt.resource.as_ref().is_some_and(|resource| {
                    resource.resource_id == request.resource_id && resource.kind == "skill"
                }) =>
            {
                return Ok(receipt);
            }
            Ok(_) => return Err(AgentConfigError::CommandConflict),
            Err(AgentConfigError::NotFound) => {}
            Err(error) => return Err(error),
        }
        let previews = self
            .remote_skill_previews
            .0
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        let prepared = previews
            .get(&request.preview_id)
            .filter(|value| value.expires > Instant::now())
            .ok_or(AgentConfigError::PreviewExpired)?;
        if prepared.request.resource_id != request.resource_id {
            return Err(AgentConfigError::PreviewStale);
        }
        self.put_resource_with_origin(
            &request.command_id,
            &request.resource_id,
            0,
            ResourceInput::Skill {
                name: prepared.request.name.clone(),
                description: prepared.request.description.clone(),
                bundle: prepared.bundle.clone(),
            },
            Some(prepared.origin.clone()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_validation_rejects_ssrf_urls_before_fetch() {
        for (url, reason) in [
            ("http://github.com/owner/repo", SkillUrlError::HttpsRequired),
            (
                "https://user:sensitive-test-value@github.com/owner/repo",
                SkillUrlError::EmbeddedCredentials,
            ),
            (
                "https://github.com/owner/repo?token=secret",
                SkillUrlError::CredentialQueryParameter,
            ),
            (
                "https://169.254.169.254/owner/repo",
                SkillUrlError::NonPublicIp,
            ),
            (
                "https://[::ffff:127.0.0.1]/owner/repo",
                SkillUrlError::NonPublicIp,
            ),
        ] {
            assert_eq!(
                repository(url).unwrap_err(),
                invalid_public_url(reason),
                "{url}"
            );
        }
    }

    #[test]
    fn revision_rejects_dot_segments_slashes_and_whitespace() {
        assert_eq!(validate_revision("").unwrap(), "HEAD");
        assert_eq!(validate_revision("   ").unwrap(), "HEAD");
        assert_eq!(validate_revision("main").unwrap(), "main");
        assert_eq!(validate_revision("v1.2.3").unwrap(), "v1.2.3");
        for bad in [
            ".",
            "..",
            " . ",
            " .. ",
            "feature/branch",
            "feature\\branch",
            "main branch",
            "main\tbranch",
            "main\n",
            "main\0",
        ] {
            assert!(validate_revision(bad).is_err(), "{bad:?}");
        }
        for segment in ["", ".", "..", "a/b", "a\\b", "a b", "a\nb"] {
            assert!(api_url("owner", "repo", &["commits", segment]).is_err());
        }
    }

    #[test]
    fn directory_caps_segment_depth_at_sixteen() {
        assert_eq!(directory("").unwrap(), "");
        let at_limit = (0..MAX_DIRECTORY_DEPTH)
            .map(|index| format!("d{index}"))
            .collect::<Vec<_>>()
            .join("/");
        assert_eq!(directory(&at_limit).unwrap(), at_limit);

        let too_deep = (0..=MAX_DIRECTORY_DEPTH)
            .map(|index| format!("d{index}"))
            .collect::<Vec<_>>()
            .join("/");
        assert!(directory(&too_deep).is_err());
    }

    #[test]
    fn tree_classification_rejects_unsafe_file_paths_even_when_other_entries_have_limitations() {
        let entries = vec![
            serde_json::json!({ "path": "SKILL.md", "type": "blob", "mode": "100644", "size": 32 }),
            serde_json::json!({ "path": "helper.sh", "type": "blob", "mode": "100644", "size": 16 }),
            serde_json::json!({ "path": "../secret.md", "type": "blob", "mode": "100644", "size": 16 }),
            serde_json::json!({ "path": "refs/./leak.md", "type": "blob", "mode": "100644", "size": 16 }),
            serde_json::json!({ "path": "refs//leak.md", "type": "blob", "mode": "100644", "size": 16 }),
            serde_json::json!({ "path": ".git/config.toml", "type": "blob", "mode": "100644", "size": 16 }),
            serde_json::json!({ "path": "CON.md", "type": "blob", "mode": "100644", "size": 16 }),
        ];
        let (files, notices) = classify_tree_entries(&entries, true).unwrap();
        assert!(notices.is_empty());
        assert!(!should_fetch_raw_files(true, &notices, &files));
        for unsafe_path in [
            "../secret.md",
            "refs/./leak.md",
            "refs//leak.md",
            ".git/config.toml",
            "CON.md",
        ] {
            let entry = files
                .iter()
                .find(|file| file.path == unsafe_path)
                .expect("unsafe entry present");
            assert!(entry.limitation.is_some(), "{unsafe_path}");
        }

        let clean_entries = vec![
            serde_json::json!({ "path": "SKILL.md", "type": "blob", "mode": "100644", "size": 32 }),
            serde_json::json!({ "path": "refs/guide.md", "type": "blob", "mode": "100644", "size": 64 }),
        ];
        let (clean_files, clean_notices) = classify_tree_entries(&clean_entries, true).unwrap();
        assert!(clean_notices.is_empty());
        assert!(should_fetch_raw_files(true, &clean_notices, &clean_files));
    }

    #[test]
    fn raw_file_url_rejects_dot_and_empty_segments_before_assembly() {
        let commit_id = "a".repeat(40);
        for bad_path in [
            "",
            ".",
            "..",
            "../secret.md",
            "a/../../secret.md",
            "a/./b.md",
            "a//b.md",
            "/SKILL.md",
            "SKILL.md/",
        ] {
            assert!(
                raw_file_url("owner", "repo", &commit_id, "skills/demo", bad_path).is_err(),
                "{bad_path:?}"
            );
        }
        let url =
            raw_file_url("owner", "repo", &commit_id, "skills/demo", "refs/guide.md").unwrap();
        assert_eq!(
            url.as_str(),
            format!(
                "https://raw.githubusercontent.com/owner/repo/{commit_id}/skills/demo/refs/guide.md"
            )
        );
    }

    #[test]
    fn public_resolver_rejects_non_https_and_non_443_ports() {
        let resolver = PublicResolver;
        let config = ureq::Agent::config_builder().build();
        let timeout = NextTimeout {
            after: ureq::unversioned::transport::time::Duration::NotHappening,
            reason: ureq::Timeout::Resolve,
        };

        let http_uri = "http://github.com/owner/repo"
            .parse::<ureq::http::Uri>()
            .unwrap();
        assert!(matches!(
            resolver.resolve(&http_uri, &config, timeout),
            Err(ureq::Error::BadUri(_))
        ));

        for raw in [
            "https://github.com:8443/owner/repo",
            "https://github.com:80/owner/repo",
            "https://127.0.0.1:8080/SKILL.md",
        ] {
            let uri = raw.parse::<ureq::http::Uri>().unwrap();
            let err = resolver.resolve(&uri, &config, timeout).unwrap_err();
            assert!(
                matches!(err, ureq::Error::BadUri(ref message) if message == "port not allowed"),
                "{raw}: {err:?}"
            );
        }

        let loopback_uri = "https://127.0.0.1/SKILL.md"
            .parse::<ureq::http::Uri>()
            .unwrap();
        assert!(matches!(
            resolver.resolve(&loopback_uri, &config, timeout),
            Err(ureq::Error::HostNotFound)
        ));

        let public_uri = "https://8.8.8.8/SKILL.md"
            .parse::<ureq::http::Uri>()
            .unwrap();
        let addrs = resolver.resolve(&public_uri, &config, timeout).unwrap();
        assert_eq!(addrs.len(), 1);
        assert_eq!(addrs[0].port(), 443);
    }
}
