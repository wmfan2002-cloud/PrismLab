//! User-initiated MCP OAuth. Discovery and token requests use the existing
//! bounded, no-proxy/no-redirect HTTP client. OAuth2-rs owns PKCE, state and
//! token encoding; grants live only in AgentConfig's private store.

use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use oauth2::{
    AuthType, AuthUrl, AuthorizationCode, ClientId, CsrfToken, HttpRequest, HttpResponse,
    PkceCodeChallenge, RedirectUrl, RefreshToken, Scope, TokenResponse, TokenUrl,
    basic::{BasicClient, BasicTokenResponse, BasicTokenType},
    url::Url,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{McpTransport, StoredDefinition, load, preserve_import_baseline, save};
use crate::agent_config::{AgentConfigError, AgentConfigService, io, validation};

const STORE: &str = "resource-oauth.json";
const HTTP_LIMIT: Duration = Duration::from_secs(30);
const LOGIN_LIMIT: Duration = Duration::from_secs(300);
const MAX_JSON: usize = 1024 * 1024;
const PRIVATE_ANSWER_ERROR: &str = "工具服务或授权地址解析到了本机、局域网或非公网地址，已拒绝连接以防 DNS 重绑定。如需连接内网或代理虚拟网段服务，请先在资源库为该服务开启“允许访问内网/私有网络”。";

fn failure(reason: &'static str) -> AgentConfigError {
    AgentConfigError::InvalidInput(reason)
}
fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}

fn client_for(url: &str, allow_private_network: bool, public_only: bool) -> ureq::Agent {
    crate::mcp_client::no_proxy_agent_with_policy(url, allow_private_network, public_only)
}

fn public_oauth_only(resource: &Url, allow_private_network: bool) -> bool {
    let host = resource
        .host_str()
        .unwrap_or_default()
        .trim_matches(['[', ']'])
        .trim_end_matches('.');
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host.to_ascii_lowercase().ends_with(".localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    !allow_private_network && !loopback
}

fn oauth_endpoint(text: &str, public_only: bool) -> Result<Url, AgentConfigError> {
    let url = secure_url(text)?;
    if public_only {
        let host = url
            .host_str()
            .unwrap_or_default()
            .trim_matches(['[', ']'])
            .trim_end_matches('.');
        if url.scheme() != "https"
            || host.eq_ignore_ascii_case("localhost")
            || host.to_ascii_lowercase().ends_with(".localhost")
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| prismlab_domain::validate_resolved_ips(&[ip]).is_err())
        {
            return Err(failure(PRIVATE_ANSWER_ERROR));
        }
    }
    Ok(url)
}

fn resource_metadata_url(
    resource: &Url,
    hinted: &str,
    public_only: bool,
) -> Result<Url, AgentConfigError> {
    let metadata = oauth_endpoint(hinted, public_only)?;
    if metadata.origin() != resource.origin() {
        return Err(failure("OAuth资源元数据地址必须与当前MCP服务同源。"));
    }
    Ok(metadata)
}

/// HTTPS everywhere except an explicitly addressed loopback service.
fn secure_url(text: &str) -> Result<Url, AgentConfigError> {
    let url = Url::parse(text).map_err(|_| failure("OAuth服务返回了不合法的地址。"))?;
    let loopback = matches!(
        url.host_str(),
        Some("localhost" | "127.0.0.1" | "[::1]" | "::1")
    );
    if (url.scheme() != "https" && !(url.scheme() == "http" && loopback))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.host_str().is_none()
    {
        return Err(failure(
            "OAuth地址需使用HTTPS，或本机回环HTTP；不能包含账号、密码或片段。",
        ));
    }
    Ok(url)
}

fn execute(agent: &ureq::Agent, request: HttpRequest) -> Result<HttpResponse, std::io::Error> {
    execute_with_limit(agent, request, HTTP_LIMIT)
}

fn execute_with_limit(
    agent: &ureq::Agent,
    mut request: HttpRequest,
    limit: Duration,
) -> Result<HttpResponse, std::io::Error> {
    request.headers_mut().insert(
        ureq::http::header::ACCEPT_ENCODING,
        ureq::http::HeaderValue::from_static("identity"),
    );
    let request = agent
        .configure_request(request)
        .timeout_global(Some(limit))
        .build();
    let mut response = agent.run(request).map_err(|error| {
        if crate::mcp_client::is_private_answer(&error) {
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, PRIVATE_ANSWER_ERROR)
        } else {
            std::io::Error::other("OAuth网络请求未完成")
        }
    })?;
    let status = response.status();
    let headers = response.headers().clone();
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(MAX_JSON as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| std::io::Error::other("OAuth响应未读完"))?;
    if bytes.len() > MAX_JSON {
        return Err(std::io::Error::other("OAuth响应超限"));
    }
    let mut result = ureq::http::Response::<()>::builder()
        .status(status)
        .body(bytes)
        .map_err(|_| std::io::Error::other("OAuth响应无法读取"))?;
    *result.headers_mut() = headers;
    Ok(result)
}

fn get_json(
    url: &Url,
    allow_private_network: bool,
    public_only: bool,
    deadline: Instant,
) -> Result<Value, AgentConfigError> {
    oauth_endpoint(url.as_str(), public_only)?;
    let agent = client_for(url.as_str(), allow_private_network, public_only);
    let request = ureq::http::Request::<()>::builder()
        .uri(url.as_str())
        .header("accept", "application/json")
        .header("accept-encoding", "identity")
        .body(Vec::new())
        .map_err(|_| failure("OAuth地址不合法。"))?;
    let left = deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(|| failure("OAuth元数据读取已超时。"))?;
    let response = execute_with_limit(&agent, request, left.min(HTTP_LIMIT)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::PermissionDenied {
            failure(PRIVATE_ANSWER_ERROR)
        } else {
            failure("OAuth元数据未读完，请重新读取授权摘要。")
        }
    })?;
    if response.status().as_u16() != 200 {
        return Err(failure(
            "没有取得OAuth元数据；请核对服务地址或使用固定密钥配置。",
        ));
    }
    serde_json::from_slice(response.body()).map_err(|_| failure("OAuth服务的元数据格式不符。"))
}

#[derive(Clone, Debug, Serialize)]
pub struct OAuthPreview {
    pub preview_id: String,
    pub resource_id: String,
    pub name: String,
    pub resource: String,
    pub authorization_servers: Vec<String>,
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_available: bool,
    pub scopes_supported: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthPreviewRequest {
    #[serde(default)]
    pub authorization_server: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthStart {
    pub command_id: String,
    pub preview_id: String,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    /// A pre-registered native client may require a known loopback port.
    #[serde(default)]
    pub callback_port: Option<u16>,
    pub confirmed: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct OAuthStatus {
    pub resource_id: String,
    pub state: String,
    pub generation: Option<String>,
    pub command_id: Option<String>,
    pub issuer: Option<String>,
    pub scopes: Vec<String>,
    pub scopes_reported: bool,
    pub expires_at_ms: Option<u64>,
    pub refresh_available: bool,
    pub authorization_url: Option<String>,
    pub redirect_uri: Option<String>,
    pub reason: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Grant {
    access_token: String,
    refresh_token: Option<String>,
    expires_at_ms: Option<u64>,
    scopes: Vec<String>,
    scopes_reported: bool,
    revision: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Authorization {
    url: String,
    resource: String,
    generation: String,
    issuer: String,
    token_endpoint: String,
    client_id: String,
    start: OAuthStart,
    grant: Option<Grant>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Authorizations {
    schema_version: u32,
    #[serde(default)]
    entries: BTreeMap<String, Authorization>,
}

impl Default for Authorizations {
    fn default() -> Self {
        Self {
            schema_version: 1,
            entries: BTreeMap::new(),
        }
    }
}

fn read(root: &Path) -> Result<Authorizations, AgentConfigError> {
    match io::read(&root.join(STORE))? {
        Some(bytes) => {
            let saved: Authorizations =
                serde_json::from_slice(&bytes).map_err(|_| AgentConfigError::StorageUnavailable)?;
            if saved.schema_version != 1 {
                return Err(AgentConfigError::UnsupportedSchema);
            }
            Ok(saved)
        }
        None => Ok(Authorizations::default()),
    }
}

/// Scope evidence for same-machine configuration recovery. Refresh-token and
/// access-token values remain private; a missing/expired non-refreshable grant
/// cannot establish a usable authorization for a recovered MCP definition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OAuthBackupFacts {
    pub resource: String,
    pub url: String,
    pub generation: String,
    pub issuer: String,
    pub token_endpoint: String,
    pub client_id: String,
    pub requested_scopes: Vec<String>,
    pub granted_scopes: Vec<String>,
    pub scopes_reported: bool,
    pub grant_present: bool,
    pub usable_or_refreshable: bool,
}

pub(super) fn backup_facts(
    root: &Path,
    id: &str,
    url: Option<&str>,
) -> Result<Option<OAuthBackupFacts>, AgentConfigError> {
    let saved = read(root)?;
    let Some(authorization) = saved
        .entries
        .get(id)
        .filter(|authorization| Some(authorization.url.as_str()) == url)
    else {
        return Ok(None);
    };
    let grant = authorization.grant.as_ref();
    let mut requested_scopes = authorization.start.scopes.clone();
    requested_scopes.sort();
    requested_scopes.dedup();
    let mut granted_scopes = grant.map_or_else(Vec::new, |grant| grant.scopes.clone());
    granted_scopes.sort();
    granted_scopes.dedup();
    Ok(Some(OAuthBackupFacts {
        resource: authorization.resource.clone(),
        url: authorization.url.clone(),
        generation: authorization.generation.clone(),
        issuer: authorization.issuer.clone(),
        token_endpoint: authorization.token_endpoint.clone(),
        client_id: authorization.client_id.clone(),
        requested_scopes,
        granted_scopes,
        scopes_reported: grant.is_some_and(|grant| grant.scopes_reported),
        grant_present: grant.is_some_and(|grant| !grant.access_token.is_empty()),
        usable_or_refreshable: grant.is_some_and(|grant| {
            !grant.access_token.is_empty()
                && (grant.expires_at_ms.is_none_or(|expires| expires > now_ms())
                    || grant
                        .refresh_token
                        .as_ref()
                        .is_some_and(|token| !token.is_empty()))
        }),
    }))
}

pub(super) fn backup_redactions(root: &Path) -> Result<Vec<String>, AgentConfigError> {
    Ok(read(root)?
        .entries
        .into_values()
        .filter_map(|authorization| authorization.grant)
        .flat_map(|grant| std::iter::once(grant.access_token).chain(grant.refresh_token))
        .collect())
}

fn write(root: &Path, authorizations: &Authorizations) -> Result<(), AgentConfigError> {
    let bytes =
        serde_json::to_vec(authorizations).map_err(|_| AgentConfigError::StorageUnavailable)?;
    io::write_private(&root.join(STORE), &bytes)
}

#[derive(Clone)]
struct Prepared {
    expires: Instant,
    view: OAuthPreview,
    url: String,
    version: u64,
    allow_private_network: bool,
    registration_endpoint: Option<String>,
}

#[derive(Clone)]
struct Session {
    resource_id: String,
    start: OAuthStart,
    generation: String,
    state: String,
    authorization_url: Option<String>,
    redirect_uri: String,
    reason: Option<String>,
}

#[derive(Default)]
pub(crate) struct OAuthRuntime {
    previews: Mutex<BTreeMap<String, Prepared>>,
    sessions: Mutex<BTreeMap<String, Session>>,
    gates: Mutex<BTreeMap<String, Arc<Mutex<()>>>>,
}

impl std::fmt::Debug for OAuthRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OAuthRuntime([REDACTED])")
    }
}

/// Carries storage provenance, never a token. MCP requests read/refresh the
/// current grant outside the collaboration scheduler and resource file lock.
#[derive(Clone)]
pub struct OAuthTokenSource {
    root: PathBuf,
    resource_id: String,
    url: String,
    allow_private_network: bool,
    gate: Arc<Mutex<()>>,
}

pub(crate) struct OAuthAccessToken {
    pub(crate) token: String,
    pub(crate) redactions: Vec<String>,
    generation: String,
    revision: u64,
}

fn access_lease(generation: &str, grant: &Grant) -> OAuthAccessToken {
    OAuthAccessToken {
        token: grant.access_token.clone(),
        redactions: std::iter::once(grant.access_token.clone())
            .chain(grant.refresh_token.clone())
            .collect(),
        generation: generation.into(),
        revision: grant.revision,
    }
}

impl std::fmt::Debug for OAuthTokenSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OAuthTokenSource([REDACTED])")
    }
}

pub(super) fn token_source(
    service: &AgentConfigService,
    id: &str,
    url: &str,
    allow_private_network: bool,
) -> Result<Option<OAuthTokenSource>, AgentConfigError> {
    // Called only for a resource's explicit OAuth marker. Unmarked HTTP
    // resources do not acquire a prerequisite on the new credential store.
    let mut gates = service
        .resource_oauth
        .gates
        .lock()
        .map_err(|_| AgentConfigError::StorageUnavailable)?;
    let gate = gates
        .entry(id.into())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone();
    Ok(Some(OAuthTokenSource {
        root: service.check_root().into(),
        resource_id: id.into(),
        url: url.into(),
        allow_private_network,
        gate,
    }))
}

pub(super) fn remove_resource_locked(
    service: &AgentConfigService,
    id: &str,
) -> Result<(), AgentConfigError> {
    let mut saved = read(service.check_root())?;
    if saved.entries.remove(id).is_some() {
        write(service.check_root(), &saved)?;
    }
    if let Ok(mut sessions) = service.resource_oauth.sessions.lock() {
        sessions.remove(id);
    }
    Ok(())
}

fn token_grant(
    response: BasicTokenResponse,
    previous: Option<&Grant>,
    scopes: &[String],
) -> Result<Grant, AgentConfigError> {
    if !matches!(response.token_type(), BasicTokenType::Bearer)
        || response.access_token().secret().is_empty()
        || response.access_token().secret().len() > 32 * 1024
        || response
            .access_token()
            .secret()
            .chars()
            .any(char::is_control)
        || response
            .refresh_token()
            .is_some_and(|value| value.secret().len() > 32 * 1024)
    {
        return Err(failure("OAuth服务没有返回可用于MCP的Bearer授权。"));
    }
    Ok(Grant {
        access_token: response.access_token().secret().clone(),
        refresh_token: response
            .refresh_token()
            .map(|value| value.secret().clone())
            .or_else(|| previous.and_then(|grant| grant.refresh_token.clone())),
        expires_at_ms: response.expires_in().map(|duration| {
            now_ms().saturating_add(u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        }),
        scopes: response
            .scopes()
            .map(|values| {
                values
                    .iter()
                    .map(|value| value.as_str().to_owned())
                    .collect()
            })
            .unwrap_or_else(|| scopes.to_vec()),
        scopes_reported: response.scopes().is_some()
            || previous.is_some_and(|grant| grant.scopes_reported),
        revision: previous.map_or(1, |grant| grant.revision.saturating_add(1)),
    })
}

impl OAuthTokenSource {
    pub(crate) fn access_token(
        &self,
        deadline: Instant,
    ) -> Result<OAuthAccessToken, AgentConfigError> {
        let _gate = self
            .gate
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        let original = {
            let _lock = io::lock(&self.root)?;
            let saved = read(&self.root)?;
            let authorization = saved
                .entries
                .get(&self.resource_id)
                .ok_or_else(|| failure("MCP网页登录已注销，请在资源库重新授权。"))?;
            if authorization.url != self.url {
                return Err(failure("MCP地址已改变，请为当前服务重新授权。"));
            }
            authorization.clone()
        };
        let grant = original
            .grant
            .as_ref()
            .ok_or_else(|| failure("MCP网页登录尚未完成，请在资源库完成授权。"))?;
        if grant.expires_at_ms.is_none_or(|expires| expires > now_ms()) {
            return Ok(access_lease(&original.generation, grant));
        }
        let refresh = grant
            .refresh_token
            .as_ref()
            .ok_or_else(|| failure("MCP授权已到期且没有刷新令牌，请在资源库重新授权。"))?;
        let public_only = public_oauth_only(&secure_url(&self.url)?, self.allow_private_network);
        let token_endpoint = oauth_endpoint(&original.token_endpoint, public_only)?;
        let token_endpoint_url = token_endpoint.as_str().to_owned();
        let client = BasicClient::new(ClientId::new(original.client_id.clone()))
            .set_auth_type(AuthType::RequestBody)
            .set_token_uri(
                TokenUrl::new(token_endpoint.into()).map_err(|_| failure("MCP刷新地址不合法。"))?,
            );
        let left = deadline
            .checked_duration_since(Instant::now())
            .ok_or_else(|| failure("本次MCP调用的授权刷新时间已用完，请重新连接。"))?;
        let agent = client_http_limit(
            &token_endpoint_url,
            self.allow_private_network,
            public_only,
            left.min(HTTP_LIMIT),
        );
        let response = client.exchange_refresh_token(&RefreshToken::new(refresh.clone()))
            .add_extra_param("resource", original.resource.clone())
            .request(&agent).map_err(|error| {
                if matches!(&error, oauth2::RequestTokenError::Request(io_error) if io_error.kind() == std::io::ErrorKind::PermissionDenied) {
                    failure(PRIVATE_ANSWER_ERROR)
                } else {
                    failure("MCP授权刷新未完成，请重新连接或在资源库重新授权。")
                }
            });
        let _lock = io::lock(&self.root)?;
        let mut saved = read(&self.root)?;
        let current = saved
            .entries
            .get_mut(&self.resource_id)
            .ok_or_else(|| failure("MCP网页登录已注销。"))?;
        if current.generation != original.generation || current.url != original.url {
            return Err(failure("MCP授权已改变，请重新连接当前服务。"));
        }
        // Another private-store reader may have completed a refresh while our
        // request was in flight; its newer token wins even if ours failed.
        if current
            .grant
            .as_ref()
            .is_some_and(|value| value.revision != grant.revision)
        {
            return current
                .grant
                .as_ref()
                .map(|grant| access_lease(&current.generation, grant))
                .ok_or_else(|| failure("MCP授权已改变。"));
        }
        let next = token_grant(response?, Some(grant), &grant.scopes)?;
        let lease = access_lease(&original.generation, &next);
        current.grant = Some(next);
        write(&self.root, &saved)?;
        Ok(lease)
    }

    /// A 401 explicitly rejected this token. Mark it for refresh on the next
    /// request; the client does not silently repeat an MCP tool call.
    pub(crate) fn rejected(&self, token: &OAuthAccessToken) -> Result<(), AgentConfigError> {
        let _lock = io::lock(&self.root)?;
        let mut saved = read(&self.root)?;
        if let Some(authorization) = saved.entries.get_mut(&self.resource_id)
            && authorization.url == self.url
            && authorization.generation == token.generation
            && let Some(grant) = &mut authorization.grant
            && grant.revision == token.revision
            && grant.access_token == token.token
        {
            grant.expires_at_ms = Some(0);
            write(&self.root, &saved)?;
        }
        Ok(())
    }
}

fn client_http(
    url: &str,
    allow_private_network: bool,
    public_only: bool,
) -> impl Fn(HttpRequest) -> Result<HttpResponse, std::io::Error> {
    client_http_limit(url, allow_private_network, public_only, HTTP_LIMIT)
}

fn client_http_limit(
    url: &str,
    allow_private_network: bool,
    public_only: bool,
    limit: Duration,
) -> impl Fn(HttpRequest) -> Result<HttpResponse, std::io::Error> {
    let agent = client_for(url, allow_private_network, public_only);
    move |request| execute_with_limit(&agent, request, limit)
}

fn definition(
    service: &AgentConfigService,
    id: &str,
) -> Result<(String, String, u64, bool), AgentConfigError> {
    validation::identifier(id)?;
    let _lock = io::lock(service.check_root())?;
    let library = load(service)?;
    let resource = library.items.get(id).ok_or(AgentConfigError::NotFound)?;
    let StoredDefinition::Mcp {
        name,
        transport: McpTransport::Http,
        url: Some(url),
        headers,
        allow_private_network,
        ..
    } = &resource.definition
    else {
        return Err(failure("浏览器授权用于HTTP MCP服务。"));
    };
    if headers
        .keys()
        .any(|name| name.eq_ignore_ascii_case("authorization"))
    {
        return Err(failure(
            "此定义已有固定Authorization请求头。使用网页登录前请先在编辑器明确移除它。",
        ));
    }
    secure_url(url)?;
    Ok((
        name.clone(),
        url.clone(),
        resource.version,
        *allow_private_network,
    ))
}

fn challenge_uri(value: &str) -> Option<&str> {
    let lower = value.to_ascii_lowercase();
    let at = lower.find("resource_metadata=")? + "resource_metadata=".len();
    let rest = value[at..].trim_start();
    if let Some(rest) = rest.strip_prefix('"') {
        Some(&rest[..rest.find('"')?])
    } else {
        Some(rest.split([',', ' ']).next()?)
    }
}

fn metadata_urls(issuer: &Url) -> Vec<Url> {
    let path = issuer.path().trim_end_matches('/');
    let mut oauth = issuer.clone();
    oauth.set_path(&format!("/.well-known/oauth-authorization-server{path}"));
    let mut oidc = issuer.clone();
    oidc.set_path(&format!("/.well-known/openid-configuration{path}"));
    let mut append = issuer.clone();
    append.set_path(&format!("{path}/.well-known/openid-configuration"));
    [oauth, oidc, append].into_iter().collect()
}

fn string_list(value: &Value) -> Vec<String> {
    let mut result = Vec::new();
    for entry in value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|value| {
            !value.is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
        })
    {
        if !result.iter().any(|value| value == entry) {
            result.push(entry.to_owned());
        }
    }
    result
}

fn discover(
    url: &str,
    selected: Option<&str>,
    allow_private_network: bool,
) -> Result<(Value, Value, Vec<String>), AgentConfigError> {
    let resource_url = secure_url(url)?;
    let public_only = public_oauth_only(&resource_url, allow_private_network);
    let agent = client_for(url, allow_private_network, public_only);
    let deadline = Instant::now() + Duration::from_secs(90);
    let request = ureq::http::Request::<()>::builder().method("POST").uri(url)
        .header("content-type", "application/json").header("accept", "application/json, text/event-stream")
        .body(serde_json::to_vec(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"prismlab","version":env!("CARGO_PKG_VERSION")}}}))
            .map_err(|_| failure("OAuth发现请求无法编码。"))?).map_err(|_| failure("OAuth发现地址不合法。"))?;
    // Only the challenge is needed; do not read an authenticated SSE stream.
    let response = agent
        .run(
            agent
                .configure_request(request)
                .timeout_global(Some(HTTP_LIMIT))
                .build(),
        )
        .map_err(|error| {
            if crate::mcp_client::is_private_answer(&error) {
                failure(PRIVATE_ANSWER_ERROR)
            } else {
                failure("没有取得MCP授权入口，请核对服务地址后重新读取。")
            }
        })?;
    let hinted = response
        .headers()
        .get_all("www-authenticate")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(challenge_uri);
    let mut candidates = Vec::new();
    if let Some(hinted) = hinted {
        let metadata = resource_metadata_url(&resource_url, hinted, public_only)?;
        candidates.push(metadata);
    }
    let mut path = resource_url.clone();
    path.set_query(None);
    path.set_path(&format!(
        "/.well-known/oauth-protected-resource{}",
        resource_url.path().trim_end_matches('/')
    ));
    candidates.push(path);
    let mut root = resource_url.clone();
    root.set_query(None);
    root.set_path("/.well-known/oauth-protected-resource");
    candidates.push(root);
    let mut private_refused = false;
    let protected = candidates
        .iter()
        .find_map(|candidate| {
            match get_json(candidate, allow_private_network, public_only, deadline) {
                Ok(value) => Some(value),
                Err(error) if error == failure(PRIVATE_ANSWER_ERROR) => {
                    private_refused = true;
                    None
                }
                Err(_) => None,
            }
        })
        .ok_or_else(|| {
            if private_refused {
                failure(PRIVATE_ANSWER_ERROR)
            } else {
                failure("此服务没有可读取的OAuth受保护资源元数据。固定密钥入口仍可使用。")
            }
        })?;
    let resource = secure_url(
        protected["resource"]
            .as_str()
            .ok_or_else(|| failure("OAuth元数据缺少准确资源身份。"))?,
    )?;
    let base = resource.path().trim_end_matches('/');
    if resource.origin() != resource_url.origin()
        || resource.query().is_some()
        || !(resource_url.path() == resource.path()
            || base.is_empty()
            || resource_url.path().starts_with(&format!("{base}/")))
    {
        return Err(failure("OAuth元数据的资源身份不属于当前MCP服务。"));
    }
    let servers = string_list(&protected["authorization_servers"]);
    if servers.is_empty() || servers.len() > 16 {
        return Err(failure("OAuth元数据没有可选择的授权服务器。"));
    }
    let selected = selected.unwrap_or(&servers[0]);
    if !servers.iter().any(|server| server == selected) {
        return Err(failure("所选授权服务器不在当前服务的元数据中。"));
    }
    for server in &servers {
        oauth_endpoint(server, public_only)?;
    }
    let issuer = oauth_endpoint(selected, public_only)?;
    if issuer.query().is_some() {
        return Err(failure("授权服务器身份不能包含查询参数。"));
    }
    let mut issuer_private_refused = false;
    let metadata = metadata_urls(&issuer)
        .iter()
        .find_map(|candidate| {
            match get_json(candidate, allow_private_network, public_only, deadline) {
                Ok(value) => Some(value),
                Err(error) if error == failure(PRIVATE_ANSWER_ERROR) => {
                    issuer_private_refused = true;
                    None
                }
                Err(_) => None,
            }
        })
        .ok_or_else(|| {
            if issuer_private_refused {
                failure(PRIVATE_ANSWER_ERROR)
            } else {
                failure("授权服务器元数据未读到，请重新读取或填写已登记的客户端配置。")
            }
        })?;
    if metadata["issuer"].as_str() != Some(selected) {
        return Err(failure("授权服务器返回的issuer与所选身份不一致。"));
    }
    if !string_list(&metadata["code_challenge_methods_supported"])
        .iter()
        .any(|method| method == "S256")
    {
        return Err(failure(
            "授权服务器没有声明PKCE S256，当前浏览器登录不能继续；固定密钥入口仍可用。",
        ));
    }
    if !string_list(&metadata["response_types_supported"])
        .iter()
        .any(|kind| kind == "code")
    {
        return Err(failure("授权服务器没有声明授权码登录方式。"));
    }
    for key in ["authorization_endpoint", "token_endpoint"] {
        oauth_endpoint(
            metadata[key]
                .as_str()
                .ok_or_else(|| failure("授权服务器缺少登录或令牌地址。"))?,
            public_only,
        )?;
    }
    if let Some(endpoint) = metadata["registration_endpoint"].as_str() {
        oauth_endpoint(endpoint, public_only)?;
    }
    Ok((protected, metadata, servers))
}

impl AgentConfigService {
    pub fn preview_mcp_oauth(
        &self,
        id: &str,
        request: OAuthPreviewRequest,
    ) -> Result<OAuthPreview, AgentConfigError> {
        let (name, url, version, allow_private_network) = definition(self, id)?;
        let (protected, metadata, servers) = discover(
            &url,
            request.authorization_server.as_deref(),
            allow_private_network,
        )?;
        let public_only = public_oauth_only(&secure_url(&url)?, allow_private_network);
        let registration_endpoint = metadata["registration_endpoint"]
            .as_str()
            .map(|url| oauth_endpoint(url, public_only))
            .transpose()?
            .map(String::from);
        let view = OAuthPreview {
            preview_id: io::random_id()?,
            resource_id: id.into(),
            name,
            resource: protected["resource"].as_str().unwrap_or_default().into(),
            authorization_servers: servers,
            issuer: metadata["issuer"].as_str().unwrap_or_default().into(),
            authorization_endpoint: metadata["authorization_endpoint"]
                .as_str()
                .unwrap_or_default()
                .into(),
            token_endpoint: metadata["token_endpoint"]
                .as_str()
                .unwrap_or_default()
                .into(),
            registration_available: registration_endpoint.is_some(),
            scopes_supported: string_list(&metadata["scopes_supported"]),
        };
        let mut previews = self
            .resource_oauth
            .previews
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        let now = Instant::now();
        previews.retain(|_, value| value.expires > now);
        if previews.len() >= 16 {
            return Err(AgentConfigError::Busy);
        }
        previews.insert(
            view.preview_id.clone(),
            Prepared {
                expires: now + LOGIN_LIMIT,
                view: view.clone(),
                url,
                version,
                allow_private_network,
                registration_endpoint,
            },
        );
        Ok(view)
    }

    pub fn mcp_oauth_status(&self, id: &str) -> Result<OAuthStatus, AgentConfigError> {
        validation::identifier(id)?;
        let _lock = io::lock(self.check_root())?;
        let library = load(self)?;
        let resource = library.items.get(id).ok_or(AgentConfigError::NotFound)?;
        let (current_url, fixed_header) = match &resource.definition {
            StoredDefinition::Mcp {
                transport: McpTransport::Http,
                url,
                headers,
                ..
            } => (
                url.as_deref(),
                headers
                    .keys()
                    .any(|name| name.eq_ignore_ascii_case("authorization")),
            ),
            _ => (None, false),
        };
        let saved = read(self.check_root())?;
        let authorization = saved.entries.get(id);
        let sessions = self
            .resource_oauth
            .sessions
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        let session = sessions.get(id).filter(|session| {
            authorization.is_some_and(|value| value.generation == session.generation)
        });
        let state = if let Some(authorization) = authorization {
            if fixed_header {
                "fixed_header"
            } else if !resource.oauth_enabled || current_url.is_none() {
                "disabled"
            } else if Some(authorization.url.as_str()) != current_url {
                "definition_changed"
            } else if let Some(grant) = &authorization.grant {
                if grant
                    .expires_at_ms
                    .is_some_and(|expires| expires <= now_ms())
                {
                    "expired"
                } else {
                    "authorized"
                }
            } else {
                session.map_or("not_completed", |session| session.state.as_str())
            }
        } else if resource.owns_oauth() {
            "needs_cleanup"
        } else {
            "not_authorized"
        };
        Ok(OAuthStatus {
            resource_id: id.into(),
            state: state.into(),
            generation: authorization.map(|value| value.generation.clone()),
            command_id: authorization.map(|value| value.start.command_id.clone()),
            issuer: authorization.map(|value| value.issuer.clone()),
            scopes: authorization
                .and_then(|value| value.grant.as_ref())
                .map_or_else(Vec::new, |grant| grant.scopes.clone()),
            scopes_reported: authorization
                .and_then(|value| value.grant.as_ref())
                .is_some_and(|grant| grant.scopes_reported),
            expires_at_ms: authorization
                .and_then(|value| value.grant.as_ref())
                .and_then(|grant| grant.expires_at_ms),
            refresh_available: authorization
                .and_then(|value| value.grant.as_ref())
                .is_some_and(|grant| grant.refresh_token.is_some()),
            authorization_url: session.and_then(|value| value.authorization_url.clone()),
            redirect_uri: session.map(|value| value.redirect_uri.clone()),
            reason: session.and_then(|value| value.reason.clone()),
        })
    }

    pub fn start_mcp_oauth(
        self: &Arc<Self>,
        id: &str,
        request: OAuthStart,
    ) -> Result<OAuthStatus, AgentConfigError> {
        if !request.confirmed {
            return Err(AgentConfigError::ConfirmationRequired);
        }
        validation::identifier(&request.command_id)?;
        validation::identifier(id)?;
        let gate = {
            let mut gates = self
                .resource_oauth
                .gates
                .lock()
                .map_err(|_| AgentConfigError::StorageUnavailable)?;
            gates
                .entry(id.into())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _gate = gate
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        {
            let _lock = io::lock(self.check_root())?;
            let saved = read(self.check_root())?;
            if let Some((other_id, authorization)) = saved
                .entries
                .iter()
                .find(|(_, value)| value.start.command_id == request.command_id)
            {
                if other_id != id || authorization.start != request {
                    return Err(AgentConfigError::CommandConflict);
                }
                drop(_lock);
                return self.mcp_oauth_status(id);
            }
        }
        {
            let sessions = self
                .resource_oauth
                .sessions
                .lock()
                .map_err(|_| AgentConfigError::StorageUnavailable)?;
            if let Some(session) = sessions
                .values()
                .find(|session| session.start.command_id == request.command_id)
            {
                if session.resource_id != id || session.start != request {
                    return Err(AgentConfigError::CommandConflict);
                }
                drop(sessions);
                return self.mcp_oauth_status(id);
            }
            if sessions
                .get(id)
                .is_some_and(|session| session.state == "waiting")
            {
                return Err(AgentConfigError::Busy);
            }
        }
        let prepared = self
            .resource_oauth
            .previews
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?
            .get(&request.preview_id)
            .filter(|value| value.expires > Instant::now())
            .cloned()
            .ok_or(AgentConfigError::PreviewExpired)?;
        if prepared.view.resource_id != id {
            return Err(AgentConfigError::PreviewStale);
        }
        let (_, current_url, version, allow_private_network) = definition(self, id)?;
        if current_url != prepared.url
            || version != prepared.version
            || allow_private_network != prepared.allow_private_network
        {
            return Err(AgentConfigError::PreviewStale);
        }
        if request.scopes.len() > 64
            || request.scopes.iter().any(|scope| {
                scope.is_empty()
                    || scope.len() > 512
                    || scope.chars().any(|ch| {
                        !ch.is_ascii()
                            || ch.is_control()
                            || ch.is_whitespace()
                            || matches!(ch, '"' | '\\')
                    })
            })
        {
            return Err(failure("授权scope需逐项填写，最多64项，每项不能包含空白。"));
        }
        let listener = TcpListener::bind(("127.0.0.1", request.callback_port.unwrap_or(0)))
            .map_err(|_| failure("本机OAuth回调端口不可用，请换一个端口或关闭占用它的服务。"))?;
        listener
            .set_nonblocking(true)
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        let port = listener
            .local_addr()
            .map_err(|_| AgentConfigError::StorageUnavailable)?
            .port();
        let redirect = format!("http://127.0.0.1:{port}/callback");
        let original_request = request.clone();
        let client_id = if let Some(id) = request.client_id.filter(|id| !id.trim().is_empty()) {
            if id.len() > 8192 || id.chars().any(char::is_control) {
                return Err(failure("OAuth客户端标识不合法。"));
            }
            id
        } else {
            let endpoint = prepared.registration_endpoint.as_deref().ok_or_else(|| {
                failure("此授权服务器没有匿名客户端登记入口，请填写已登记的客户端ID。")
            })?;
            let public_only = public_oauth_only(&secure_url(&prepared.url)?, allow_private_network);
            oauth_endpoint(endpoint, public_only)?;
            let agent = client_for(endpoint, allow_private_network, public_only);
            let registration = json!({"client_name":"PrismLab","redirect_uris":[redirect],"grant_types":["authorization_code","refresh_token"],"response_types":["code"],"token_endpoint_auth_method":"none"});
            let request = ureq::http::Request::<()>::builder()
                .method("POST")
                .uri(endpoint)
                .header("content-type", "application/json")
                .header("accept", "application/json")
                .body(
                    serde_json::to_vec(&registration)
                        .map_err(|_| AgentConfigError::StorageUnavailable)?,
                )
                .map_err(|_| failure("OAuth客户端登记地址不合法。"))?;
            let response = execute(&agent, request).map_err(|error| {
                if error.kind() == std::io::ErrorKind::PermissionDenied {
                    failure(PRIVATE_ANSWER_ERROR)
                } else {
                    failure("OAuth客户端登记未完成，请重新读取摘要或填写已登记的客户端ID。")
                }
            })?;
            if !matches!(response.status().as_u16(), 200 | 201) {
                return Err(failure(
                    "授权服务器没有接受匿名客户端登记，请填写已登记的客户端ID。",
                ));
            }
            let value: Value = serde_json::from_slice(response.body())
                .map_err(|_| failure("OAuth客户端登记响应无法读取。"))?;
            if value["token_endpoint_auth_method"]
                .as_str()
                .is_some_and(|method| method != "none")
                || value["client_secret"]
                    .as_str()
                    .is_some_and(|value| !value.is_empty())
            {
                return Err(failure(
                    "此服务器登记了需要客户端秘密的类型，请使用原服务支持的公开客户端或固定密钥。",
                ));
            }
            value["client_id"]
                .as_str()
                .filter(|id| {
                    !id.is_empty() && id.len() <= 8192 && !id.chars().any(char::is_control)
                })
                .ok_or_else(|| failure("OAuth客户端登记没有返回准确客户端ID。"))?
                .to_owned()
        };
        let client = BasicClient::new(ClientId::new(client_id.clone()))
            .set_auth_type(AuthType::RequestBody)
            .set_auth_uri(
                AuthUrl::new(prepared.view.authorization_endpoint.clone())
                    .map_err(|_| failure("OAuth登录地址不合法。"))?,
            )
            .set_token_uri(
                TokenUrl::new(prepared.view.token_endpoint.clone())
                    .map_err(|_| failure("OAuth令牌地址不合法。"))?,
            )
            .set_redirect_uri(
                RedirectUrl::new(redirect.clone()).map_err(|_| failure("OAuth回调地址不合法。"))?,
            );
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let mut auth = client
            .authorize_url(CsrfToken::new_random)
            .set_pkce_challenge(challenge)
            .add_extra_param("resource", prepared.view.resource.clone());
        for scope in &request.scopes {
            auth = auth.add_scope(Scope::new(scope.clone()));
        }
        let (authorization_url, csrf) = auth.url();
        let generation = io::random_id()?;
        let authorization = Authorization {
            url: prepared.url.clone(),
            resource: prepared.view.resource.clone(),
            generation: generation.clone(),
            issuer: prepared.view.issuer.clone(),
            token_endpoint: prepared.view.token_endpoint.clone(),
            client_id,
            start: original_request.clone(),
            grant: None,
        };
        {
            let _lock = io::lock(self.check_root())?;
            let mut library = load(self)?;
            if library
                .items
                .get(id)
                .is_none_or(|value| value.version != version)
            {
                return Err(AgentConfigError::PreviewStale);
            }
            if library.schema_version < 3 {
                preserve_import_baseline(self)?;
            }
            if let Some(resource) = library.items.get_mut(id) {
                resource.oauth_enabled = true;
                resource.oauth_owned = true;
            }
            library.schema_version = library.schema_version.max(3);
            // Persist ownership before storing a new authorization. If the
            // private write then fails, status/logout/delete can still clean
            // the marker, even after a later switch to stdio.
            save(self, &library)?;
            let mut saved = read(self.check_root())?;
            saved.entries.insert(id.into(), authorization.clone());
            write(self.check_root(), &saved)?;
        }
        let session = Session {
            start: original_request,
            resource_id: id.into(),
            generation: generation.clone(),
            state: "waiting".into(),
            authorization_url: Some(authorization_url.into()),
            redirect_uri: redirect.clone(),
            reason: None,
        };
        self.resource_oauth
            .sessions
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?
            .insert(id.into(), session);
        let status_id = id.to_owned();
        let service = self.clone();
        let id = id.to_owned();
        let spawned = std::thread::Builder::new().name("prismlab-mcp-oauth".into()).spawn(move || {
            let deadline = Instant::now() + LOGIN_LIMIT;
            let callback = loop {
                let active = service.resource_oauth.sessions.lock().ok().and_then(|sessions| sessions.get(&id).cloned())
                    .is_some_and(|value| value.generation == generation && value.state == "waiting");
                if !active { return; }
                if Instant::now() >= deadline { break Err(failure("授权等待已到期，请重新发起网页登录。")); }
                match listener.accept() {
                    Ok((mut stream, peer)) if peer.ip().is_loopback() => match callback_code(&mut stream, csrf.secret()) {
                        Ok(Some(code)) => break Ok(code),
                        Ok(None) => continue,
                        Err(error) => break Err(error),
                    },
                    Ok(_) => {},
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(200)),
                    Err(_) => break Err(failure("本机OAuth回调连接中断，请重新授权。")),
                }
            };
            let result = callback.and_then(|code| {
                let response = client.exchange_code(AuthorizationCode::new(code)).set_pkce_verifier(verifier)
                    .add_extra_param("resource", authorization.resource.clone())
                    .request(&client_http(&prepared.view.token_endpoint, allow_private_network, public_oauth_only(&secure_url(&prepared.url)?, allow_private_network)))
                    .map_err(|error| {
                        if matches!(&error, oauth2::RequestTokenError::Request(io_error) if io_error.kind() == std::io::ErrorKind::PermissionDenied) {
                            failure(PRIVATE_ANSWER_ERROR)
                        } else {
                            failure("OAuth授权码交换未完成，请重新发起网页登录。")
                        }
                    })?;
                let grant = token_grant(response, None, &request.scopes)?;
                let _lock = io::lock(service.check_root())?;
                let library = load(&service)?;
                if library.items.get(&id).is_none_or(|value| value.version != version) { return Err(AgentConfigError::PreviewStale); }
                let mut saved = read(service.check_root())?;
                let current = saved.entries.get_mut(&id).ok_or(AgentConfigError::PreviewStale)?;
                if current.generation != generation || current.url != prepared.url { return Err(AgentConfigError::PreviewStale); }
                current.grant = Some(grant); write(service.check_root(), &saved)
            });
            if let Ok(mut sessions) = service.resource_oauth.sessions.lock()
                && let Some(session) = sessions.get_mut(&id).filter(|session| session.generation == generation)
            {
                session.authorization_url = None;
                match result {
                    Ok(()) => { session.state = "authorized".into(); session.reason = None; },
                    Err(error) => { session.state = "failed".into(); session.reason = Some(error.to_string()); },
                }
            }
        });
        if spawned.is_err()
            && let Ok(mut sessions) = self.resource_oauth.sessions.lock()
            && let Some(session) = sessions.get_mut(&status_id)
        {
            session.state = "failed".into();
            session.authorization_url = None;
            session.reason = Some("无法启动本机OAuth回调，请重新发起授权。".into());
        }
        self.mcp_oauth_status(&status_id)
    }

    pub fn logout_mcp_oauth(
        &self,
        id: &str,
        generation: &str,
        confirmed: bool,
    ) -> Result<OAuthStatus, AgentConfigError> {
        if !confirmed {
            return Err(AgentConfigError::ConfirmationRequired);
        }
        validation::identifier(id)?;
        {
            let _lock = io::lock(self.check_root())?;
            let mut saved = read(self.check_root())?;
            if let Some(current) = saved.entries.get(id) {
                if current.generation != generation {
                    return Err(AgentConfigError::VersionConflict);
                }
                saved.entries.remove(id);
                write(self.check_root(), &saved)?;
            }
            if let Ok(mut sessions) = self.resource_oauth.sessions.lock() {
                sessions.remove(id);
            }
            let mut library = load(self)?;
            if let Some(resource) = library.items.get_mut(id)
                && resource.owns_oauth()
            {
                resource.oauth_enabled = false;
                resource.oauth_owned = false;
                save(self, &library)?;
            }
        }
        self.mcp_oauth_status(id)
    }
}

fn reply(stream: &mut TcpStream, status: &str, text: &str) {
    let body = format!(
        "<!doctype html><meta charset=utf-8><meta name=referrer content=no-referrer><title>PrismLab MCP授权</title><p>{text}</p>"
    );
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; base-uri 'none'; frame-ancestors 'none'\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
}

fn callback_code(stream: &mut TcpStream, state: &str) -> Result<Option<String>, AgentConfigError> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut bytes = Vec::new();
    let mut block = [0; 1024];
    let deadline = Instant::now() + Duration::from_secs(2);
    while bytes.len() < 8192 && !bytes.windows(4).any(|part| part == b"\r\n\r\n") {
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return Ok(None);
        };
        let _ = stream.set_read_timeout(Some(left));
        match stream.read(&mut block) {
            Ok(0) => break,
            Ok(read) => bytes.extend_from_slice(&block[..read]),
            Err(_) => return Ok(None),
        }
    }
    let line = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| text.lines().next())
        .unwrap_or_default();
    let mut parts = line.split_whitespace();
    let method = parts.next();
    let target = parts.next().unwrap_or_default();
    let url = Url::parse(&format!("http://127.0.0.1{target}")).ok();
    let valid = method == Some("GET")
        && target.starts_with("/callback?")
        && url.as_ref().is_some_and(|url| url.path() == "/callback");
    let fields = url
        .as_ref()
        .map(|url| url.query_pairs().into_owned().collect::<Vec<_>>())
        .unwrap_or_default();
    let states = fields
        .iter()
        .filter(|(name, _)| name == "state")
        .collect::<Vec<_>>();
    if !valid || states.len() != 1 || states[0].1 != state {
        reply(
            stream,
            "400 Bad Request",
            "此回调与当前授权不匹配，请返回原授权页面。",
        );
        return Ok(None);
    }
    if fields.iter().any(|(name, _)| name == "error") {
        reply(stream, "200 OK", "授权未完成。可返回PrismLab重新选择授权。");
        return Err(failure("用户或授权服务器没有完成这次授权。"));
    }
    let codes = fields
        .iter()
        .filter(|(name, _)| name == "code")
        .collect::<Vec<_>>();
    if codes.len() != 1 || codes[0].1.is_empty() || codes[0].1.len() > 8192 {
        reply(
            stream,
            "400 Bad Request",
            "授权回调缺少准确授权码，请重新授权。",
        );
        return Ok(None);
    }
    let code = codes[0].1.clone();
    reply(
        stream,
        "200 OK",
        "已收到授权回调。请返回PrismLab查看授权保存结果。",
    );
    Ok(Some(code))
}

#[cfg(test)]
mod network_policy_tests {
    use super::*;

    #[test]
    fn challenge_metadata_requires_exact_resource_origin() {
        let resource = secure_url("https://mcp.example/tool").unwrap();
        assert!(
            resource_metadata_url(&resource, "https://mcp.example/.well-known/resource", true)
                .is_ok()
        );
        for target in [
            "https://other.example/metadata",
            "https://mcp.example:444/metadata",
            "http://127.0.0.1/metadata",
            "https://169.254.169.254/metadata",
        ] {
            assert!(resource_metadata_url(&resource, target, true).is_err());
        }
    }

    #[test]
    fn public_resource_discovery_never_downgrades_to_loopback_endpoints() {
        let resource = secure_url("https://mcp.example/mcp").unwrap();
        assert!(public_oauth_only(&resource, false));
        assert!(!public_oauth_only(&resource, true));
        assert!(!public_oauth_only(
            &secure_url("http://127.0.0.1:4321/mcp").unwrap(),
            false
        ));
        for endpoint in [
            "http://127.0.0.1/token",
            "https://127.0.0.1/token",
            "https://[::1]/register",
            "https://auth.localhost/token",
            "https://169.254.169.254/auth",
            "https://10.0.0.1/register",
        ] {
            assert!(oauth_endpoint(endpoint, true).is_err());
        }
        assert!(oauth_endpoint("https://auth.example/token", true).is_ok());
        assert!(oauth_endpoint("http://127.0.0.1/token", false).is_ok());
    }
}
