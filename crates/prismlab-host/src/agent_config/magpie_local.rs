//! Local Magpie discovery. References: Magpie internal/appdir/appdir.go,
//! gateway/listening.go, gateway/gateway.go and settings/settings.go.
//! Caller-key contents are reduced to a presence flag in memory; providers.json
//! is stat'ed, never opened. No upstream account credentials are imported.

use std::{collections::BTreeSet, io::Read, path::PathBuf, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    AgentConfigError, ApiProtocol, ChannelModel, ChannelView, DiscoveryEnvironment, ModelOrigin, io,
};

const DEFAULT_PORT: u16 = 3425;
const TIMEOUT: Duration = Duration::from_millis(700);
pub(super) const LOCAL_TOKEN: &str = "magpie-prismlab";
const OFFLINE: &str = "已检测到本机 Magpie 配置，但网关未运行，请先启动 Magpie 后再接入。";

#[derive(Debug, Clone, Serialize)]
pub struct MagpieDetection {
    pub detected: bool,
    pub running: bool,
    pub config_dir: Option<PathBuf>,
    pub gateway_url: String,
    pub anthropic_base_url: String,
    pub openai_base_url: String,
    pub version: Option<String>,
    pub models: Vec<ChannelModel>,
    pub existing_channel_ids: Vec<String>,
    pub existing_protocols: Vec<ApiProtocol>,
    pub caller_key_configured: bool,
    pub gateway_auth_hint: Option<String>,
    pub detail: String,
    #[serde(skip)]
    pub(super) models_available: bool,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MagpieImportRequest {
    pub command_id: String,
    pub protocol: ApiProtocol,
    pub name: Option<String>,
    #[serde(default, skip_serializing)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
}

impl std::fmt::Debug for MagpieImportRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MagpieImportRequest")
            .field("command_id", &self.command_id)
            .field("protocol", &self.protocol)
            .field(
                "has_custom_key",
                &self
                    .api_key
                    .as_ref()
                    .is_some_and(|key| !key.trim().is_empty()),
            )
            .finish_non_exhaustive()
    }
}

impl MagpieImportRequest {
    pub(super) fn custom_key(&self) -> Result<Option<&str>, AgentConfigError> {
        let Some(key) = self.api_key.as_deref() else {
            return Ok(None);
        };
        if key.len() > 4096 || key.chars().any(char::is_control) {
            return Err(AgentConfigError::InvalidInput(
                "Magpie 网关密钥不能含控制字符或超过 4096 字节。",
            ));
        }
        Ok((!key.trim().is_empty()).then_some(key.trim()))
    }

    pub(super) fn origin_override(&self) -> Result<Option<String>, AgentConfigError> {
        self.base_url
            .as_deref()
            .filter(|url| !url.trim().is_empty())
            .map(gateway_origin)
            .transpose()
    }

    /// Probe the user-selected loopback origin with the same bounds as discovery.
    pub fn detect(
        &self,
        environment: &DiscoveryEnvironment,
    ) -> Result<MagpieDetection, AgentConfigError> {
        self.custom_key()?;
        let origin = self.origin_override()?;
        detect_magpie_at(environment, origin.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct MagpieImportResult {
    pub channel: ChannelView,
    pub created: bool,
}

// A supplied discovery snapshot is authoritative, including absent variables.
// Only a caller with no injected environment uses the process environment.
fn ambient(environment: &DiscoveryEnvironment) -> bool {
    environment.home.is_none()
        && environment.appdata.is_none()
        && environment.localappdata.is_none()
        && environment.path.is_empty()
        && environment.variables.is_empty()
}

fn variable(environment: &DiscoveryEnvironment, name: &str) -> Option<PathBuf> {
    environment.variables.get(name).cloned().or_else(|| {
        ambient(environment)
            .then(|| std::env::var_os(name).map(PathBuf::from))
            .flatten()
    })
}

pub fn magpie_config_dir(environment: &DiscoveryEnvironment) -> Option<PathBuf> {
    if let Some(root) = variable(environment, "XDG_CONFIG_HOME").filter(|root| root.is_absolute()) {
        return Some(root.join("magpie"));
    }
    environment
        .home
        .clone()
        .or_else(|| {
            variable(
                environment,
                if environment.platform == super::CatalogPlatform::Windows {
                    "USERPROFILE"
                } else {
                    "HOME"
                },
            )
        })
        .filter(|root| root.is_absolute())
        .map(|root| root.join(".config/magpie"))
}

/// Canonical HTTP origin. Do not let a URL parser normalize alternate numeric
/// IP spellings or DNS names into an allowed host. Loopback and wildcard
/// addresses (`""`, `0.0.0.0`, `[::]`, `[::1]`, `localhost`) are pinned to
/// IPv4 `127.0.0.1` (matching Magpie's `listening.go:loopbackURL`), so proxy
/// settings, DNS changes and redirects cannot leave loopback.
pub(super) fn gateway_origin(address: &str) -> Result<String, AgentConfigError> {
    let bad = || {
        AgentConfigError::InvalidInput(
            "Magpie 网关地址必须是本机 127.0.0.1、[::1] 或 localhost 的 HTTP 地址和有效端口。",
        )
    };
    let authority = address.strip_prefix("http://").unwrap_or(address);
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    let (host, port) = authority.rsplit_once(':').ok_or_else(bad)?;
    if !matches!(host, "" | "127.0.0.1" | "0.0.0.0" | "[::]" | "[::1]")
        && !host.eq_ignore_ascii_case("localhost")
    {
        return Err(bad());
    }
    if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(bad());
    }
    let port = port
        .parse::<u16>()
        .ok()
        .filter(|port| *port > 0)
        .ok_or_else(bad)?;
    Ok(format!("http://127.0.0.1:{port}"))
}

/// Resolves the configured local Magpie gateway origin without network I/O.
/// Returns `None` when neither `MAGPIE_ADDR` nor a local Magpie config file exists.
pub(super) fn configured_gateway_origin(environment: &DiscoveryEnvironment) -> Option<String> {
    let has_env_addr =
        variable(environment, "MAGPIE_ADDR").is_some_and(|value| !value.as_os_str().is_empty());
    let config_dir = magpie_config_dir(environment);
    let configured = config_dir.as_ref().is_some_and(|root| {
        [
            "providers.json",
            "settings.json",
            "gateway.json",
            "caller-keys.json",
        ]
        .iter()
        .any(|name| root.join(name).is_file())
    });
    if !has_env_addr && !configured {
        return None;
    }
    gateway_url(environment, config_dir.as_ref()).ok()
}

/// Checks whether a native runtime base URL points to the local Magpie gateway,
/// tolerating Anthropic bare origins, OpenAI `/v1`, and chat-completions suffixes.
pub(super) fn base_url_matches_magpie(base_url: &str, magpie_origin: &str) -> bool {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return false;
    }
    let candidate = trimmed
        .strip_suffix("/v1/chat/completions")
        .or_else(|| trimmed.strip_suffix("/backend-api/codex"))
        .or_else(|| trimmed.strip_suffix("/v1/messages"))
        .or_else(|| trimmed.strip_suffix("/v1/responses"))
        .or_else(|| trimmed.strip_suffix("/chat/completions"))
        .or_else(|| trimmed.strip_suffix("/v1"))
        .unwrap_or(trimmed);
    gateway_origin(candidate).is_ok_and(|origin| origin == magpie_origin)
}

fn metadata_json(
    directory: Option<&PathBuf>,
    name: &str,
) -> Result<Option<Value>, AgentConfigError> {
    let Some(directory) = directory else {
        return Ok(None);
    };
    // Magpie's ReadListening ignores an incomplete/unparseable record; its
    // settings then supply the port. A parsed non-loopback address still fails.
    let limit = if name == "settings.json" {
        4 * 1024 * 1024
    } else {
        64 * 1024
    };
    Ok(io::read_with_limit(&directory.join(name), limit)?
        .and_then(|bytes| serde_json::from_slice(&bytes).ok()))
}

fn gateway_url(
    environment: &DiscoveryEnvironment,
    directory: Option<&PathBuf>,
) -> Result<String, AgentConfigError> {
    if let Some(address) =
        variable(environment, "MAGPIE_ADDR").filter(|value| !value.as_os_str().is_empty())
    {
        return gateway_origin(
            address
                .to_str()
                .ok_or(AgentConfigError::InvalidNativeConfiguration)?,
        );
    }
    if let Some(listening) = metadata_json(directory, "gateway.json")?
        && let Some(address) = listening
            .get("addr")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
    {
        return gateway_origin(address);
    }
    // settings.GatewayAddr uses the default for 0 or an invalid saved port.
    let port = metadata_json(directory, "settings.json")?
        .as_ref()
        .and_then(|value| value.get("port"))
        .and_then(Value::as_u64)
        .filter(|port| (1024..=65535).contains(port))
        .map(|port| port as u16)
        .unwrap_or(DEFAULT_PORT);
    gateway_origin(&format!("127.0.0.1:{port}"))
}

fn json_get(agent: &ureq::Agent, url: &str, api_key: Option<&str>) -> Option<Value> {
    let mut request = agent.get(url).header("Accept", "application/json");
    if let Some(key) = api_key {
        request = request.header("Authorization", &format!("Bearer {key}"));
    }
    let mut response = request.call().ok()?;
    if !response.status().is_success() {
        return None;
    }
    let limit = if api_key.is_some() {
        2 * 1024 * 1024
    } else {
        64 * 1024
    };
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > limit {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn local_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_global(Some(TIMEOUT))
        .build()
        .into()
}

pub(super) fn fetch_models(origin: &str, api_key: &str) -> Option<Vec<ChannelModel>> {
    let origin = gateway_origin(origin).ok()?;
    json_get(
        &local_agent(),
        &format!("{origin}/v1/models"),
        Some(api_key),
    )
    .and_then(|value| models(&value))
}

pub(super) fn probe_gateway(origin: &str) -> (Option<Value>, Option<Vec<ChannelModel>>) {
    let Ok(origin) = gateway_origin(origin) else {
        return (None, None);
    };
    let agent = local_agent();
    let identity = ["/", "/api/hello"].into_iter().find_map(|path| {
        json_get(&agent, &format!("{origin}{path}"), None)
            .filter(|value| value.get("name").and_then(Value::as_str) == Some("magpie"))
    });
    let found_models = identity.as_ref().and_then(|_| {
        json_get(&agent, &format!("{origin}/v1/models"), Some(LOCAL_TOKEN))
            .and_then(|value| models(&value))
    });
    (identity, found_models)
}

// Magpie internal/access/access.go: []Key, with secret and off. Keep only the
// boolean; neither the parsed document nor any caller key leaves this function.
fn caller_key_configured(directory: Option<&PathBuf>) -> Result<bool, AgentConfigError> {
    let Some(directory) = directory else {
        return Ok(false);
    };
    let Some(bytes) = io::read_with_limit(&directory.join("caller-keys.json"), 4 * 1024 * 1024)?
    else {
        return Ok(false);
    };
    let parsed = serde_json::from_slice::<Value>(&bytes).ok();
    drop(bytes);
    let configured = parsed
        .as_ref()
        .and_then(|value| {
            value
                .as_array()
                .or_else(|| value.get("keys").and_then(Value::as_array))
        })
        .is_some_and(|keys| {
            keys.iter().any(|key| {
                key.get("off").and_then(Value::as_bool) != Some(true)
                    && key.get("enabled").and_then(Value::as_bool) != Some(false)
                    && key
                        .get("secret")
                        .and_then(Value::as_str)
                        .is_some_and(|secret| !secret.trim().is_empty())
            })
        });
    drop(parsed);
    Ok(configured)
}

fn public_text(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.len() <= limit
        && !value.chars().any(char::is_control)
}

fn models(value: &Value) -> Option<Vec<ChannelModel>> {
    let items = value.get("data")?.as_array()?;
    if items.len() > 5000 {
        return None;
    }
    let observed_at = super::model::now_rfc3339();
    let mut ids = BTreeSet::new();
    let mut models = Vec::new();
    for item in items {
        let Some(id) = item
            .get("id")
            .and_then(Value::as_str)
            .filter(|raw| !raw.chars().any(char::is_control))
            .map(str::trim)
            .filter(|id| public_text(id, 256))
        else {
            continue;
        };
        if !ids.insert(id.to_owned()) {
            continue;
        }
        let mut model = ChannelModel {
            id: id.into(),
            label: item
                .get("display_name")
                .or_else(|| item.get("name"))
                .and_then(Value::as_str)
                .filter(|raw| !raw.chars().any(char::is_control))
                .map(str::trim)
                .filter(|name| public_text(name, 256))
                .map(str::to_owned),
            origin: ModelOrigin::Remote,
            observed_at: Some(observed_at.clone()),
            ..Default::default()
        };
        super::model::populate_remote_model_metadata(&mut model, item, |s| !s.is_empty());
        models.push(model);
    }
    Some(models)
}

pub(super) fn channel_matches_origin(channel: &ChannelView, magpie_origin: &str) -> bool {
    base_url_matches_magpie(&channel.base_url, magpie_origin)
}

pub(super) fn channel_matches(channel: &ChannelView, detection: &MagpieDetection) -> bool {
    channel_matches_origin(channel, &detection.gateway_url)
}

/// A read-only, bounded local probe; no native Agent or upstream credentials.
pub fn detect_magpie(
    environment: &DiscoveryEnvironment,
) -> Result<MagpieDetection, AgentConfigError> {
    detect_magpie_at(environment, None)
}

fn detect_magpie_at(
    environment: &DiscoveryEnvironment,
    origin: Option<&str>,
) -> Result<MagpieDetection, AgentConfigError> {
    let config_dir = magpie_config_dir(environment);
    let configured = config_dir.as_ref().is_some_and(|root| {
        [
            "providers.json",
            "settings.json",
            "gateway.json",
            "caller-keys.json",
        ]
        .iter()
        .any(|name| root.join(name).is_file())
    });
    let gateway_url = match origin {
        Some(origin) => gateway_origin(origin)?,
        None => gateway_url(environment, config_dir.as_ref())?,
    };
    let caller_key_configured = caller_key_configured(config_dir.as_ref())?;
    let (identity, found_models) = probe_gateway(&gateway_url);
    let running = identity.is_some();
    let version = identity
        .as_ref()
        .and_then(|value| value.get("version"))
        .and_then(Value::as_str)
        .filter(|version| public_text(version, 64))
        .map(str::to_owned);
    let models_available = found_models.is_some();
    let detail = match (running, configured, models_available) {
        (true, _, true) => "本机 Magpie 网关已就绪。",
        (true, _, false) => "本机 Magpie 网关已运行，模型列表暂不可用。",
        (false, true, _) => OFFLINE,
        _ => "未检测到本机 Magpie 配置或运行中的网关。",
    };
    Ok(MagpieDetection {
        detected: configured || running,
        running,
        config_dir,
        anthropic_base_url: gateway_url.clone(),
        openai_base_url: format!("{gateway_url}/v1"),
        gateway_url,
        version,
        models: found_models.unwrap_or_default(),
        models_available,
        existing_channel_ids: Vec::new(),
        existing_protocols: Vec::new(),
        caller_key_configured,
        gateway_auth_hint: caller_key_configured
            .then(|| "已配置 Magpie 调用密钥；可填写网关密钥，已保存的密钥在同步时保留。".into()),
        detail: detail.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::BTreeMap,
        fs,
        io::Write,
        net::TcpListener,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        thread,
    };

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("prismlab-magpie-{}", io::random_id().unwrap()));
            fs::create_dir_all(root.join(".config/magpie")).unwrap();
            Self(root)
        }
        fn environment(&self) -> DiscoveryEnvironment {
            DiscoveryEnvironment {
                home: Some(self.0.clone()),
                ..Default::default()
            }
        }
        fn write(&self, name: &str, value: Value) {
            fs::write(
                self.0.join(".config/magpie").join(name),
                serde_json::to_vec(&value).unwrap(),
            )
            .unwrap();
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            if self.0.parent() == Some(std::env::temp_dir().as_path())
                && self
                    .0
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("prismlab-magpie-")
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }

    struct Gateway {
        port: u16,
        requests: Arc<Mutex<Vec<String>>>,
        stop: Arc<AtomicBool>,
        thread: Option<thread::JoinHandle<()>>,
    }
    impl Gateway {
        fn new(responses: BTreeMap<&'static str, (u16, Value)>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            listener.set_nonblocking(true).unwrap();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let received = requests.clone();
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            let thread = thread::spawn(move || {
                while !stopped.load(Ordering::Relaxed) {
                    let (mut socket, _) = match listener.accept() {
                        Ok(socket) => socket,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                            continue;
                        }
                        Err(error) => panic!("mock accept: {error}"),
                    };
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut bytes = Vec::new();
                    let mut byte = [0];
                    while !bytes.ends_with(b"\r\n\r\n") && bytes.len() < 8192 {
                        if socket.read(&mut byte).unwrap_or_default() == 0 {
                            break;
                        }
                        bytes.push(byte[0]);
                    }
                    let request = String::from_utf8(bytes).unwrap();
                    let path = request.split_whitespace().nth(1).unwrap_or("/");
                    let (status, body) = responses.get(path).cloned().unwrap_or((404, Value::Null));
                    received.lock().unwrap().push(request);
                    let body = body.to_string();
                    let _ = write!(
                        socket,
                        "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
            Self {
                port,
                requests,
                stop,
                thread: Some(thread),
            }
        }
    }
    impl Drop for Gateway {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            self.thread.take().unwrap().join().unwrap();
        }
    }

    #[test]
    fn directory_resolution_uses_injected_home_and_absolute_xdg_on_windows_too() {
        let fixture = Fixture::new();
        let mut env = fixture.environment();
        env.platform = super::super::CatalogPlatform::Windows;
        assert_eq!(
            magpie_config_dir(&env),
            Some(fixture.0.join(".config/magpie"))
        );
        env.variables
            .insert("XDG_CONFIG_HOME".into(), "relative-config".into());
        assert_eq!(
            magpie_config_dir(&env),
            Some(fixture.0.join(".config/magpie"))
        );
        env.variables
            .insert("XDG_CONFIG_HOME".into(), fixture.0.join("xdg"));
        assert_eq!(magpie_config_dir(&env), Some(fixture.0.join("xdg/magpie")));
    }

    #[test]
    fn wildcard_and_localhost_are_canonicalized_other_addresses_are_rejected() {
        for address in [
            "0.0.0.0:3425",
            ":3425",
            "[::]:3425",
            "[::1]:3425",
            "http://[::1]:3425/",
            "localhost:3425",
            "http://127.0.0.1:3425/",
        ] {
            assert_eq!(gateway_origin(address).unwrap(), "http://127.0.0.1:3425");
        }
        assert_eq!(
            gateway_origin("[::]:3435").unwrap(),
            "http://127.0.0.1:3435"
        );
        assert!(base_url_matches_magpie(
            "http://127.0.0.1:3435",
            "http://127.0.0.1:3435"
        ));
        assert!(base_url_matches_magpie(
            "http://localhost:3435/",
            "http://127.0.0.1:3435"
        ));
        assert!(base_url_matches_magpie(
            "http://[::1]:3435/v1/",
            "http://127.0.0.1:3435"
        ));
        assert!(!base_url_matches_magpie(
            "http://127.0.0.1:3425",
            "http://127.0.0.1:3435"
        ));
        assert!(!base_url_matches_magpie(
            "https://api.anthropic.com",
            "http://127.0.0.1:3435"
        ));
        for address in [
            "192.168.0.1:3425",
            "example.com:3425",
            "127.0.0.2:3425",
            "[fe80::1]:3425",
            "[2001:db8::1]:3425",
            "2130706433:3425",
            "127.1:3425",
            "localhost.evil:3425",
            "https://localhost:3425",
            "localhost:0",
            "localhost:65536",
            "localhost:3425/v1",
            "user@localhost:3425",
            "localhost:3425?token=secret",
            "localhost:3425#fragment",
        ] {
            assert!(gateway_origin(address).is_err(), "{address}");
        }
    }

    #[test]
    fn configured_gateway_origin_resolves_ipv6_wildcard_listening_file() {
        let fixture = Fixture::new();
        assert_eq!(configured_gateway_origin(&fixture.environment()), None);
        fixture.write(
            "gateway.json",
            serde_json::json!({"addr": "[::]:3435", "pid": 42}),
        );
        assert_eq!(
            configured_gateway_origin(&fixture.environment()).as_deref(),
            Some("http://127.0.0.1:3435")
        );
    }

    #[test]
    fn listening_file_wins_over_settings_and_models_carry_local_attribution() {
        let fixture = Fixture::new();
        let gateway = Gateway::new(BTreeMap::from([
            (
                "/",
                (
                    200,
                    serde_json::json!({"name":"magpie", "version":"test-v1"}),
                ),
            ),
            (
                "/v1/models",
                (
                    200,
                    serde_json::json!({"data":[{"id":"model-a"},{"id":"model-a"},{"id":"model-b","name":"Model B"}]}),
                ),
            ),
        ]));
        fixture.write(
            "gateway.json",
            serde_json::json!({"addr":format!("0.0.0.0:{}", gateway.port),"pid":123}),
        );
        fixture.write("settings.json", serde_json::json!({"port":3425}));
        let detection = detect_magpie(&fixture.environment()).unwrap();
        assert!(detection.running && detection.detected);
        assert_eq!(
            detection.gateway_url,
            format!("http://127.0.0.1:{}", gateway.port)
        );
        assert_eq!(detection.version.as_deref(), Some("test-v1"));
        assert_eq!(detection.models.len(), 2);
        let requests = gateway.requests.lock().unwrap();
        assert!(requests[1].to_ascii_lowercase().contains(&format!(
            "authorization: bearer {}",
            LOCAL_TOKEN.to_ascii_lowercase()
        )));
        assert!(!requests[0].to_ascii_lowercase().contains("authorization:"));
    }

    #[test]
    fn injected_addr_wins_and_hello_is_the_identity_fallback() {
        let fixture = Fixture::new();
        let gateway = Gateway::new(BTreeMap::from([
            (
                "/api/hello",
                (
                    200,
                    serde_json::json!({"name":"magpie", "version":"fallback"}),
                ),
            ),
            ("/v1/models", (200, serde_json::json!({"data":[]}))),
        ]));
        fixture.write(
            "gateway.json",
            serde_json::json!({"addr":"192.168.0.1:3425"}),
        );
        let mut env = fixture.environment();
        env.variables.insert(
            "MAGPIE_ADDR".into(),
            format!("localhost:{}", gateway.port).into(),
        );
        let detection = detect_magpie(&env).unwrap();
        assert!(
            detection.running && detection.models_available,
            "{detection:?}; requests={:?}",
            gateway.requests.lock().unwrap()
        );
        assert_eq!(detection.version.as_deref(), Some("fallback"));
        assert_eq!(gateway.requests.lock().unwrap().len(), 3);
    }

    #[test]
    fn offline_configuration_does_not_open_providers_or_leak_its_contents() {
        let fixture = Fixture::new();
        let gateway = Gateway::new(BTreeMap::from([(
            "/",
            (200, serde_json::json!({"name":"another-service"})),
        )]));
        fixture.write("settings.json", serde_json::json!({"port":gateway.port}));
        fs::write(
            fixture.0.join(".config/magpie/providers.json"),
            "not-json upstream-secret-never-read",
        )
        .unwrap();
        let detection = detect_magpie(&fixture.environment()).unwrap();
        assert!(detection.detected && !detection.running);
        assert_eq!(detection.detail, OFFLINE);
        assert!(detection.models.is_empty());
        assert!(
            !serde_json::to_string(&detection)
                .unwrap()
                .contains("upstream-secret")
        );
        assert_eq!(gateway.requests.lock().unwrap().len(), 2);
    }

    #[test]
    fn rejected_listening_address_does_not_fall_back_to_a_different_gateway() {
        let fixture = Fixture::new();
        fixture.write(
            "gateway.json",
            serde_json::json!({"addr":"192.168.0.1:3425"}),
        );
        assert!(matches!(
            detect_magpie(&fixture.environment()),
            Err(AgentConfigError::InvalidInput(_))
        ));
        fixture.write("gateway.json", serde_json::json!({"addr":":4567"}));
        assert_eq!(
            gateway_url(
                &fixture.environment(),
                magpie_config_dir(&fixture.environment()).as_ref()
            )
            .unwrap(),
            "http://127.0.0.1:4567"
        );
    }

    #[test]
    fn invalid_listening_json_uses_settings_and_invalid_saved_ports_use_magpie_default() {
        let fixture = Fixture::new();
        fs::write(fixture.0.join(".config/magpie/gateway.json"), "{").unwrap();
        fixture.write(
            "settings.json",
            serde_json::json!({"port":4567,"other_settings":"x".repeat(70 * 1024)}),
        );
        let env = fixture.environment();
        let directory = magpie_config_dir(&env);
        assert_eq!(
            gateway_url(&env, directory.as_ref()).unwrap(),
            "http://127.0.0.1:4567"
        );
        for port in [0, 80, 65536] {
            fixture.write("settings.json", serde_json::json!({"port":port}));
            assert_eq!(
                gateway_url(&env, directory.as_ref()).unwrap(),
                "http://127.0.0.1:3425"
            );
        }
    }

    struct FakeAcl;
    impl super::super::AclBackend for FakeAcl {
        fn secure_private_directory(&self, _: &std::path::Path) -> Result<(), AgentConfigError> {
            Ok(())
        }
        fn copy_acl(
            &self,
            _: &std::path::Path,
            _: &std::path::Path,
        ) -> Result<(), AgentConfigError> {
            Ok(())
        }
    }

    impl Fixture {
        fn service(&self) -> super::super::AgentConfigService {
            super::super::AgentConfigService::open_with_acl(
                super::super::AgentConfigPaths {
                    private_root: self.0.join("lab-private"),
                    claude_settings: self.0.join(".claude/settings.json"),
                    codex_config: self.0.join(".codex/config.toml"),
                    forbidden_roots: vec![],
                },
                Arc::new(FakeAcl),
            )
            .unwrap()
        }
        fn online(&self) -> Gateway {
            let gateway = Gateway::new(BTreeMap::from([
                (
                    "/",
                    (200, serde_json::json!({"name":"magpie","version":"mock"})),
                ),
                (
                    "/v1/models",
                    (200, serde_json::json!({"data":[{"id":"model-a"}]})),
                ),
            ]));
            self.write(
                "gateway.json",
                serde_json::json!({"addr":format!(":{}", gateway.port)}),
            );
            gateway
        }
    }

    #[test]
    fn imports_are_atomic_idempotent_and_replayable_after_service_reopen() {
        use super::super::{ApiAuthentication, AppliedStatus, ConfigRuntime};
        let fixture = Fixture::new();
        let gateway = fixture.online();
        let service = fixture.service();
        let mut detection = detect_magpie(&fixture.environment()).unwrap();
        let request = MagpieImportRequest {
            command_id: "one".into(),
            protocol: ApiProtocol::OpenaiResponses,
            name: None,
            api_key: None,
            base_url: None,
        };
        let first = service.import_magpie(&request, &detection).unwrap();
        assert!(first.created);
        assert_eq!(first.channel.auth, ApiAuthentication::Bearer);
        assert_eq!(first.channel.base_url, detection.openai_base_url);
        assert_eq!(first.channel.models[0].id, "model-a");
        assert!(first.channel.key_mask.as_ref().unwrap().starts_with('•'));
        let second_request = MagpieImportRequest {
            command_id: "two".into(),
            ..request.clone()
        };
        let second = service.import_magpie(&second_request, &detection).unwrap();
        assert!(!second.created);
        assert_eq!(first.channel, second.channel);
        let updated = service
            .import_magpie(
                &MagpieImportRequest {
                    command_id: "three".into(),
                    name: Some("Named Magpie".into()),
                    ..request.clone()
                },
                &detection,
            )
            .unwrap();
        assert_eq!(updated.channel.id, first.channel.id);
        assert_eq!(updated.channel.version, 2);
        assert_eq!(updated.channel.name, "Named Magpie");
        let different = service
            .import_magpie(
                &MagpieImportRequest {
                    command_id: "four".into(),
                    protocol: ApiProtocol::AnthropicMessages,
                    name: None,
                    api_key: None,
                    base_url: None,
                },
                &detection,
            )
            .unwrap();
        assert!(different.created);
        assert_eq!(different.channel.base_url, detection.anthropic_base_url);
        assert_ne!(different.channel.id, first.channel.id);
        service.attach_magpie_channels(&mut detection).unwrap();
        assert_eq!(detection.existing_channel_ids.len(), 2);
        assert_eq!(
            service.applied(ConfigRuntime::Codex).unwrap().status,
            AppliedStatus::Unmanaged
        );
        assert_eq!(
            service
                .replay_magpie_import(&MagpieImportRequest {
                    protocol: ApiProtocol::OpenaiChat,
                    ..request.clone()
                })
                .unwrap_err(),
            AgentConfigError::CommandConflict
        );
        drop(service);
        drop(gateway);
        assert_eq!(
            fixture.service().replay_magpie_import(&request).unwrap(),
            Some(first)
        );
    }

    #[test]
    fn import_reuses_a_manually_saved_localhost_channel_and_preserves_its_options() {
        use super::super::{ApiAuthentication, ChannelInput, SecretUpdate};
        let fixture = Fixture::new();
        let gateway = fixture.online();
        let service = fixture.service();
        let mut detection = detect_magpie(&fixture.environment()).unwrap();
        service
            .put_channel(
                "manual-save",
                "existing",
                0,
                ChannelInput {
                    name: "Existing Local Channel".into(),
                    preset_id: None,
                    provider_label: "Custom".into(),
                    protocol: ApiProtocol::OpenaiChat,
                    base_url: format!("http://localhost:{}/v1/", gateway.port),
                    auth: ApiAuthentication::Bearer,
                    key: SecretUpdate::Set {
                        value: LOCAL_TOKEN.into(),
                    },
                    headers: BTreeMap::from([(
                        "x-lab-tag".into(),
                        SecretUpdate::Set {
                            value: "local".into(),
                        },
                    )]),
                    http_proxy: None,
                    models: detection.models.clone(),
                    default_model: Some("model-a".into()),
                    allow_loopback_http: true,
                },
            )
            .unwrap();
        // A failed model list must not erase a user's last usable inventory.
        detection.models_available = false;
        detection.models.clear();
        let imported = service
            .import_magpie(
                &MagpieImportRequest {
                    command_id: "import-existing".into(),
                    protocol: ApiProtocol::OpenaiChat,
                    name: None,
                    api_key: None,
                    base_url: None,
                },
                &detection,
            )
            .unwrap();
        assert!(!imported.created);
        assert_eq!(imported.channel.id, "existing");
        assert_eq!(imported.channel.name, "Existing Local Channel");
        assert_eq!(imported.channel.models[0].id, "model-a");
        assert_eq!(imported.channel.default_model.as_deref(), Some("model-a"));
        assert!(imported.channel.header_masks.contains_key("x-lab-tag"));
        assert_eq!(service.channels().unwrap().len(), 1);
    }

    #[test]
    fn account_source_tracks_native_apply_restore_and_preview_staleness() {
        use super::super::{
            AntigravityAuthMode, ConfigRuntime, ModelSourceMode, NativeConfigAction,
            NativePreviewRequest, ProviderAccountStatus, builtin_catalog,
        };
        let fixture = Fixture::new();
        let _gateway = fixture.online();
        let service = fixture.service();
        let env = fixture.environment();
        fs::create_dir_all(fixture.0.join(".claude")).unwrap();
        fs::create_dir_all(fixture.0.join(".codex")).unwrap();
        fs::write(fixture.0.join(".claude/settings.json"), "{}").unwrap();
        fs::write(
            fixture.0.join(".claude/.credentials.json"),
            r#"{"claudeAiOauth":{"accessToken":"synthetic-oauth-token"}}"#,
        )
        .unwrap();
        fs::write(
            fixture.0.join(".codex/auth.json"),
            r#"{"OPENAI_API_KEY":"synthetic-private-key"}"#,
        )
        .unwrap();
        service
            .set_antigravity_auth("google", 0, AntigravityAuthMode::GoogleAccount, &env)
            .unwrap();
        let catalog = builtin_catalog().unwrap();
        let accounts = service.provider_accounts(&env, &catalog).unwrap();
        assert_eq!(accounts.len(), catalog.agents.len());
        assert_eq!(
            accounts
                .iter()
                .find(|account| account.id == "claude")
                .unwrap()
                .status,
            ProviderAccountStatus::SignedIn
        );
        assert_eq!(
            accounts
                .iter()
                .find(|account| account.id == "codex")
                .unwrap()
                .status,
            ProviderAccountStatus::OverriddenByChannel
        );
        assert_eq!(
            accounts
                .iter()
                .find(|account| account.id == "gemini")
                .unwrap()
                .status,
            ProviderAccountStatus::SignedOut
        );
        let serialized_accounts = serde_json::to_string(&accounts).unwrap();
        assert!(!serialized_accounts.contains("synthetic-private-key"));
        assert!(!serialized_accounts.contains("synthetic-oauth-token"));
        let source = service.agent_model_source("claude", &env).unwrap();
        assert_eq!(source.mode, ModelSourceMode::ProviderAccount);
        assert!(source.channel_id.is_none());
        let detection = detect_magpie(&env).unwrap();
        let channel = service
            .import_magpie(
                &MagpieImportRequest {
                    command_id: "import".into(),
                    protocol: ApiProtocol::AnthropicMessages,
                    name: None,
                    api_key: None,
                    base_url: None,
                },
                &detection,
            )
            .unwrap()
            .channel;
        let preview = service
            .preview_with_model(
                NativePreviewRequest {
                    runtime: ConfigRuntime::Claude,
                    expected_version: 0,
                    action: NativeConfigAction::Apply {
                        channel_id: channel.id.clone(),
                        channel_version: channel.version,
                    },
                },
                Some("model-a"),
            )
            .unwrap();
        assert_eq!(preview.valid_for_seconds, 600);
        service
            .confirm("apply", &preview.preview_id, 0, true)
            .unwrap();
        let source = service.agent_model_source("claude", &env).unwrap();
        assert_eq!(source.mode, ModelSourceMode::ApiChannel);
        assert!(source.provider_account_id.is_none());
        assert_eq!(source.channel_id.as_deref(), Some(channel.id.as_str()));
        assert_eq!(source.active_model.as_deref(), Some("model-a"));
        assert_eq!(
            service
                .provider_accounts(&env, &catalog)
                .unwrap()
                .iter()
                .find(|account| account.id == "claude")
                .unwrap()
                .status,
            ProviderAccountStatus::OverriddenByChannel
        );
        let restore = service
            .preview(NativePreviewRequest {
                runtime: ConfigRuntime::Claude,
                expected_version: 1,
                action: NativeConfigAction::Restore,
            })
            .unwrap();
        service
            .confirm("restore", &restore.preview_id, 1, true)
            .unwrap();
        assert_eq!(
            service.agent_model_source("claude", &env).unwrap().mode,
            ModelSourceMode::ProviderAccount
        );
        let stale = service
            .preview_with_model(
                NativePreviewRequest {
                    runtime: ConfigRuntime::Claude,
                    expected_version: 2,
                    action: NativeConfigAction::Apply {
                        channel_id: channel.id,
                        channel_version: channel.version,
                    },
                },
                Some("model-a"),
            )
            .unwrap();
        fs::write(
            fixture.0.join(".claude/settings.json"),
            r#"{"model":"external"}"#,
        )
        .unwrap();
        assert_eq!(
            service
                .confirm("stale", &stale.preview_id, 2, true)
                .unwrap_err(),
            AgentConfigError::PreviewStale
        );
        let google = service.agent_model_source("antigravity", &env).unwrap();
        assert_eq!(google.mode, ModelSourceMode::ProviderAccount);
        assert!(google.channel_id.is_none() && google.active_model.is_none());
        service
            .set_antigravity_auth("local", 1, AntigravityAuthMode::LocalApiKey, &env)
            .unwrap();
        let local = service.agent_model_source("antigravity", &env).unwrap();
        assert_eq!(local.mode, ModelSourceMode::ApiChannel);
        assert!(local.provider_account_id.is_none());
        assert_eq!(
            service
                .provider_accounts(&env, &catalog)
                .unwrap()
                .iter()
                .find(|account| account.id == "antigravity")
                .unwrap()
                .status,
            ProviderAccountStatus::OverriddenByChannel
        );
    }

    #[test]
    fn aggregated_drafts_keep_healthy_runtime_and_expose_only_key_masks() {
        let fixture = Fixture::new();
        fs::create_dir_all(fixture.0.join(".claude")).unwrap();
        fs::create_dir_all(fixture.0.join(".codex")).unwrap();
        fs::write(fixture.0.join(".claude/settings.json"), serde_json::json!({
            "env": {"ANTHROPIC_BASE_URL":"https://native.example", "ANTHROPIC_AUTH_TOKEN":"synthetic-secret-not-public"}
        }).to_string()).unwrap();
        fs::write(fixture.0.join(".codex/config.toml"), "invalid = [").unwrap();
        let service = fixture.service();
        let drafts = service.all_native_channel_drafts().unwrap();
        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts[0].drafts[0].base_url, "https://native.example");
        assert!(
            drafts[0].drafts[0]
                .key_mask
                .as_ref()
                .unwrap()
                .starts_with('•')
        );
        assert_eq!(drafts[1].notices, ["native_configuration_unreadable"]);
        assert!(
            !serde_json::to_string(&drafts)
                .unwrap()
                .contains("synthetic-secret-not-public")
        );
    }
}
