//! One explicitly authorized, bounded provider check. No protocol fallback,
//! authentication retry, redirect, environment proxy lookup or raw response
//! persistence. A saved explicit proxy never falls back to a direct request.

use std::{
    collections::BTreeSet,
    io::{self, Read},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use ureq::{Agent, http::Request, tls::RootCerts};

use super::{CheckConnection, CheckFailure, CheckKind, HttpCheckResult, HttpLimits};
use crate::agent_config::{ApiAuthentication, ApiProtocol, ChannelModel, ModelOrigin};

pub(super) fn request_url(base: &str, protocol: ApiProtocol, kind: CheckKind) -> String {
    let base = base.trim_end_matches('/');
    let base = if protocol == ApiProtocol::AnthropicMessages && !base.ends_with("/v1") {
        format!("{base}/v1")
    } else {
        base.to_owned()
    };
    let suffix = match kind {
        CheckKind::Models => "models",
        CheckKind::MinimalRequest => match protocol {
            ApiProtocol::AnthropicMessages => "messages",
            ApiProtocol::OpenaiResponses => "responses",
            ApiProtocol::OpenaiChat => "chat/completions",
        },
        CheckKind::LocalConditions => "",
    };
    format!("{base}/{suffix}")
}

pub(super) fn run_http(
    connection: &CheckConnection,
    kind: CheckKind,
    model: Option<&str>,
    limits: HttpLimits,
) -> Result<HttpCheckResult, CheckFailure> {
    let deadline = Instant::now()
        .checked_add(limits.total)
        .ok_or(CheckFailure::Timeout)?;
    let agent = match &connection.http_proxy {
        None => configured_agent(limits),
        Some(origin) => {
            let proxy = ureq::Proxy::new(origin).map_err(|_| CheckFailure::ProxyConnectFailed)?;
            configured_agent_with_proxy(limits, Some(proxy))
        }
    };
    let url = request_url(&connection.base_url, connection.protocol, kind);
    match kind {
        CheckKind::Models => list_models(&agent, connection, &url, deadline, limits),
        CheckKind::MinimalRequest => {
            let model = model.ok_or(CheckFailure::InvalidResponse)?;
            safe_text(Some(&Value::String(model.to_owned())), connection)?;
            let body = minimal_body(connection.protocol, model);
            let value = request_json(&agent, connection, &url, Some(body), deadline, limits)?;
            validate_completion(&value, connection)?;
            remaining(deadline)?;
            Ok(HttpCheckResult {
                models: Vec::new(),
                model: value
                    .get("model")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            })
        }
        CheckKind::LocalConditions => Err(CheckFailure::InvalidResponse),
    }
}

fn configured_agent(limits: HttpLimits) -> Agent {
    configured_agent_with_proxy(limits, None)
}

fn configured_agent_with_proxy(limits: HttpLimits, proxy: Option<ureq::Proxy>) -> Agent {
    Agent::config_builder()
        .proxy(proxy)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_global(Some(limits.total))
        .timeout_connect(Some(limits.connect))
        .timeout_resolve(Some(limits.resolve))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .root_certs(RootCerts::WebPki)
                .build(),
        )
        .build()
        .into()
}

fn remaining(deadline: Instant) -> Result<Duration, CheckFailure> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or(CheckFailure::Timeout)
}

fn request_json(
    agent: &Agent,
    connection: &CheckConnection,
    url: &str,
    body: Option<Value>,
    deadline: Instant,
    limits: HttpLimits,
) -> Result<Value, CheckFailure> {
    if connection.auth != ApiAuthentication::None && connection.key.is_none() {
        return Err(CheckFailure::InvalidResponse);
    }
    let mut request = Request::builder()
        .method(if body.is_some() { "POST" } else { "GET" })
        .uri(url)
        .header("accept", "application/json")
        .header("accept-encoding", "identity");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    if connection.protocol == ApiProtocol::AnthropicMessages {
        request = request.header("anthropic-version", "2023-06-01");
    }
    let body = body
        .map(|value| serde_json::to_vec(&value).map_err(|_| CheckFailure::InvalidResponse))
        .transpose()?
        .unwrap_or_default();
    let mut request = request
        .body(body)
        .map_err(|_| CheckFailure::InvalidResponse)?;
    if let Some(key) = &connection.key {
        let (name, value) = match connection.auth {
            ApiAuthentication::XApiKey => ("x-api-key", key.clone()),
            ApiAuthentication::Bearer => ("authorization", format!("Bearer {key}")),
            ApiAuthentication::None => return Err(CheckFailure::InvalidResponse),
        };
        let mut header =
            ureq::http::HeaderValue::from_str(&value).map_err(|_| CheckFailure::InvalidResponse)?;
        header.set_sensitive(true);
        request.headers_mut().insert(name, header);
    }
    for (name, value) in &connection.headers {
        let name = ureq::http::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| CheckFailure::InvalidResponse)?;
        let mut value =
            ureq::http::HeaderValue::from_str(value).map_err(|_| CheckFailure::InvalidResponse)?;
        value.set_sensitive(true);
        request.headers_mut().insert(name, value);
    }
    let budget = remaining(deadline)?;
    let request = agent
        .configure_request(request)
        .timeout_global(Some(budget))
        .timeout_connect(Some(limits.connect.min(budget)))
        .timeout_resolve(Some(limits.resolve.min(budget)))
        .build();
    let mut response = agent.run(request).map_err(map_transport_error)?;
    match response.status().as_u16() {
        200..=299 => {}
        300..=399 => return Err(CheckFailure::RedirectBlocked),
        401 => return Err(CheckFailure::Unauthorized),
        403 => return Err(CheckFailure::Forbidden),
        429 => return Err(CheckFailure::RateLimited),
        _ => return Err(CheckFailure::HttpStatus),
    }
    for value in response.headers().get_all("content-encoding") {
        if value
            .to_str()
            .ok()
            .is_none_or(|value| !value.eq_ignore_ascii_case("identity"))
        {
            return Err(CheckFailure::UnsupportedEncoding);
        }
    }
    if let Some(content_type) = response.headers().get("content-type") {
        let content_type = content_type
            .to_str()
            .map_err(|_| CheckFailure::InvalidResponse)?;
        let mime = content_type.split(';').next().unwrap_or("").trim();
        if !(mime.eq_ignore_ascii_case("application/json")
            || mime.to_ascii_lowercase().starts_with("application/")
                && mime.to_ascii_lowercase().ends_with("+json"))
        {
            return Err(CheckFailure::InvalidResponse);
        }
    }
    let length = response
        .headers()
        .get("content-length")
        .map(|value| {
            value
                .to_str()
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .ok_or(CheckFailure::InvalidResponse)
        })
        .transpose()?;
    if length.is_some_and(|length| length > limits.max_bytes as u64) {
        return Err(CheckFailure::ResponseTooLarge);
    }
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(limits.max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(map_body_error)?;
    if bytes.len() > limits.max_bytes {
        return Err(CheckFailure::ResponseTooLarge);
    }
    if length.is_some_and(|length| length != bytes.len() as u64) {
        return Err(CheckFailure::InvalidResponse);
    }
    remaining(deadline)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| CheckFailure::InvalidResponse)?;
    if !value.is_object() || value.get("error").is_some_and(|error| !error.is_null()) {
        return Err(CheckFailure::InvalidResponse);
    }
    Ok(value)
}

fn map_transport_error(error: ureq::Error) -> CheckFailure {
    classify_transport_error(&error)
}

fn classify_transport_error(error: &ureq::Error) -> CheckFailure {
    match error {
        ureq::Error::Timeout(_) => CheckFailure::Timeout,
        ureq::Error::Io(error) => classify_body_error(error),
        ureq::Error::Rustls(error) => classify_tls_error(error),
        ureq::Error::ConnectProxyFailed(reason) => {
            // ureq constructs this fixed prefix from the parsed CONNECT status.
            // Never persist its raw transport text or an upstream response.
            let status = reason
                .strip_prefix("proxy server responded ")
                .and_then(|status| status.split_once('/'))
                .and_then(|(status, _)| status.parse::<u16>().ok());
            match status {
                Some(407) => CheckFailure::ProxyAuthenticationRequired,
                Some(403) => CheckFailure::ProxyForbidden,
                _ => CheckFailure::ProxyConnectFailed,
            }
        }
        ureq::Error::RedirectFailed | ureq::Error::TooManyRedirects => {
            CheckFailure::RedirectBlocked
        }
        ureq::Error::Protocol(_) => CheckFailure::InvalidResponse,
        _ => CheckFailure::Transport,
    }
}

fn map_body_error(error: io::Error) -> CheckFailure {
    classify_body_error(&error)
}

fn classify_body_error(error: &io::Error) -> CheckFailure {
    if matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    ) {
        return CheckFailure::Timeout;
    }
    if let Some(error) = error
        .get_ref()
        .and_then(|source| source.downcast_ref::<ureq::Error>())
    {
        return classify_transport_error(error);
    }
    if let Some(error) = error
        .get_ref()
        .and_then(|source| source.downcast_ref::<rustls::Error>())
    {
        return classify_tls_error(error);
    }
    if error.kind() == io::ErrorKind::UnexpectedEof {
        return CheckFailure::InvalidResponse;
    }
    CheckFailure::Transport
}

fn classify_tls_error(error: &rustls::Error) -> CheckFailure {
    match error {
        rustls::Error::InvalidCertificate(_) | rustls::Error::NoCertificatesPresented => {
            CheckFailure::CertificateUntrusted
        }
        _ => CheckFailure::Transport,
    }
}

fn list_models(
    agent: &Agent,
    connection: &CheckConnection,
    first_url: &str,
    deadline: Instant,
    limits: HttpLimits,
) -> Result<HttpCheckResult, CheckFailure> {
    let mut url = first_url.to_owned();
    let mut seen_pages = BTreeSet::new();
    let mut seen_models = BTreeSet::new();
    let mut models = Vec::new();
    let mut examined = 0_usize;
    for _ in 0..limits.max_pages {
        if !seen_pages.insert(url.clone()) {
            return Err(CheckFailure::InvalidPagination);
        }
        let value = request_json(agent, connection, &url, None, deadline, limits)?;
        let rows = value
            .get("data")
            .and_then(Value::as_array)
            .ok_or(CheckFailure::InvalidResponse)?;
        examined = examined
            .checked_add(rows.len())
            .ok_or(CheckFailure::PaginationLimit)?;
        if examined > limits.max_models {
            return Err(CheckFailure::PaginationLimit);
        }
        let observed_at = crate::agent_config::model::now_rfc3339();
        let mut valid_in_page = 0_usize;
        for row in rows {
            if let Some(raw_id) = row.get("id").and_then(Value::as_str)
                && contains_secret(raw_id, connection)
            {
                return Err(CheckFailure::InvalidResponse);
            }
            if let Some(raw_label) = row
                .get("display_name")
                .or_else(|| row.get("name"))
                .and_then(Value::as_str)
                && contains_secret(raw_label, connection)
            {
                return Err(CheckFailure::InvalidResponse);
            }
            let Some(id) = row
                .get("id")
                .and_then(Value::as_str)
                .filter(|raw| !raw.chars().any(char::is_control))
                .map(str::trim)
                .filter(|id| !id.is_empty() && id.len() <= 256)
                .map(str::to_owned)
            else {
                continue;
            };
            valid_in_page += 1;
            let label = row
                .get("display_name")
                .or_else(|| row.get("name"))
                .and_then(Value::as_str)
                .filter(|raw| !raw.chars().any(char::is_control))
                .map(str::trim)
                .filter(|label| !label.is_empty() && label.len() <= 256)
                .map(str::to_owned);
            if seen_models.insert(id.clone()) {
                let mut model = ChannelModel {
                    id,
                    label,
                    origin: ModelOrigin::Remote,
                    observed_at: Some(observed_at.clone()),
                    ..Default::default()
                };
                crate::agent_config::model::populate_remote_model_metadata(
                    &mut model,
                    row,
                    |text| !contains_secret(text, connection),
                );
                models.push(model);
            }
        }
        if !rows.is_empty() && valid_in_page == 0 {
            return Err(CheckFailure::InvalidResponse);
        }
        let Some(next) = next_page(&value, first_url, connection)? else {
            remaining(deadline)?;
            return Ok(HttpCheckResult {
                models,
                model: None,
            });
        };
        url = next;
    }
    Err(CheckFailure::PaginationLimit)
}

fn next_page(
    value: &Value,
    first_url: &str,
    connection: &CheckConnection,
) -> Result<Option<String>, CheckFailure> {
    let has_more = match value.get("has_more") {
        Some(value) => value.as_bool().ok_or(CheckFailure::InvalidPagination)?,
        None => false,
    };
    if let Some(next) = value
        .get("next")
        .or_else(|| value.get("links").and_then(|links| links.get("next")))
        .filter(|value| !value.is_null())
    {
        let next = next
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or(CheckFailure::InvalidPagination)?;
        return controlled_next_url(first_url, next, connection).map(Some);
    }
    let cursor = value.get("next_cursor").filter(|value| !value.is_null());
    if !has_more && cursor.is_none() {
        return Ok(None);
    }
    let (name, cursor) = if let Some(cursor) = cursor {
        ("cursor", cursor)
    } else {
        (
            if connection.protocol == ApiProtocol::AnthropicMessages {
                "after_id"
            } else {
                "after"
            },
            value
                .get("last_id")
                .ok_or(CheckFailure::InvalidPagination)?,
        )
    };
    let cursor =
        safe_text(Some(cursor), connection).map_err(|_| CheckFailure::InvalidPagination)?;
    Ok(Some(format!(
        "{first_url}?{name}={}",
        encode_cursor(&cursor)
    )))
}

fn controlled_next_url(
    first_url: &str,
    next: &str,
    connection: &CheckConnection,
) -> Result<String, CheckFailure> {
    let base: ureq::http::Uri = first_url
        .parse()
        .map_err(|_| CheckFailure::InvalidPagination)?;
    let next: ureq::http::Uri = next.parse().map_err(|_| CheckFailure::InvalidPagination)?;
    if (next.scheme().is_some() || next.authority().is_some())
        && (next.scheme() != base.scheme() || next.authority() != base.authority())
    {
        return Err(CheckFailure::InvalidPagination);
    }
    if next.path() != base.path() {
        return Err(CheckFailure::InvalidPagination);
    }
    let query = next.query().ok_or(CheckFailure::InvalidPagination)?;
    let (name, cursor) = query
        .split_once('=')
        .ok_or(CheckFailure::InvalidPagination)?;
    if !matches!(name, "after" | "after_id" | "cursor")
        || cursor.is_empty()
        || cursor.len() > 768
        || cursor.contains('&')
        || !cursor
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~%".contains(&byte))
    {
        return Err(CheckFailure::InvalidPagination);
    }
    let cursor = decode_cursor(cursor)?;
    safe_text(Some(&Value::String(cursor.clone())), connection)
        .map_err(|_| CheckFailure::InvalidPagination)?;
    // Do not follow a returned URL: keep the confirmed origin and path, and
    // admit only the validated cursor query onto it.
    Ok(format!("{first_url}?{name}={}", encode_cursor(&cursor)))
}

fn decode_cursor(value: &str) -> Result<String, CheckFailure> {
    let mut decoded = Vec::new();
    let mut bytes = value.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let high = bytes
                .next()
                .and_then(|value| char::from(value).to_digit(16));
            let low = bytes
                .next()
                .and_then(|value| char::from(value).to_digit(16));
            match (high, low) {
                (Some(high), Some(low)) => decoded.push((high * 16 + low) as u8),
                _ => return Err(CheckFailure::InvalidPagination),
            }
        } else {
            decoded.push(byte);
        }
    }
    String::from_utf8(decoded).map_err(|_| CheckFailure::InvalidPagination)
}

fn encode_cursor(value: &str) -> String {
    let mut result = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            result.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(result, "%{byte:02X}");
        }
    }
    result
}

fn contains_secret(text: &str, connection: &CheckConnection) -> bool {
    connection
        .key
        .as_ref()
        .is_some_and(|key| !key.is_empty() && text.contains(key))
        || connection
            .headers
            .values()
            .any(|value| !value.is_empty() && text.contains(value))
}

fn safe_text(value: Option<&Value>, connection: &CheckConnection) -> Result<String, CheckFailure> {
    value
        .and_then(Value::as_str)
        .filter(|text| {
            !text.is_empty()
                && text.len() <= 256
                && text.trim() == *text
                && !text.chars().any(char::is_control)
                && !contains_secret(text, connection)
        })
        .map(str::to_owned)
        .ok_or(CheckFailure::InvalidResponse)
}

fn minimal_body(protocol: ApiProtocol, model: &str) -> Value {
    match protocol {
        ApiProtocol::AnthropicMessages => json!({
            "model": model, "max_tokens": 128, "stream": false,
            "messages": [{"role": "user", "content": "hi"}]
        }),
        ApiProtocol::OpenaiResponses => json!({
            "model": model, "max_output_tokens": 128, "stream": false,
            "input": "hi"
        }),
        ApiProtocol::OpenaiChat => json!({
            "model": model, "max_tokens": 128, "stream": false,
            "messages": [{"role": "user", "content": "hi"}]
        }),
    }
}

fn validate_completion(value: &Value, connection: &CheckConnection) -> Result<(), CheckFailure> {
    safe_text(value.get("model"), connection)?;
    let text = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .is_some_and(|value| !value.trim().is_empty())
    };
    let valid = match connection.protocol {
        ApiProtocol::AnthropicMessages => {
            value.get("type").and_then(Value::as_str) == Some("message")
                && value.get("role").and_then(Value::as_str) == Some("assistant")
                && matches!(
                    value.get("stop_reason").and_then(Value::as_str),
                    Some("end_turn" | "stop_sequence" | "max_tokens")
                )
                && value
                    .get("content")
                    .and_then(Value::as_array)
                    .is_some_and(|rows| {
                        rows.iter().all(|row| {
                            matches!(
                                row.get("type").and_then(Value::as_str),
                                Some("text" | "thinking" | "redacted_thinking")
                            )
                        }) && rows
                            .iter()
                            .any(|row| match row.get("type").and_then(Value::as_str) {
                                Some("text") => text(row.get("text")),
                                Some("thinking") => {
                                    text(row.get("thinking")) || text(row.get("text"))
                                }
                                Some("redacted_thinking") => text(row.get("data")),
                                _ => false,
                            })
                    })
        }
        ApiProtocol::OpenaiResponses => {
            let status = value.get("status").and_then(Value::as_str);
            let status_ok = match status {
                Some("completed") => value.get("incomplete_details").is_none_or(Value::is_null),
                Some("incomplete") => {
                    value
                        .pointer("/incomplete_details/reason")
                        .and_then(Value::as_str)
                        == Some("max_output_tokens")
                }
                _ => false,
            };
            let item_status_ok = |item_status: Option<&str>| {
                item_status == Some("completed")
                    || (status == Some("incomplete") && item_status == Some("incomplete"))
            };
            value.get("object").and_then(Value::as_str) == Some("response")
                && status_ok
                && value
                    .get("output")
                    .and_then(Value::as_array)
                    .is_some_and(|rows| {
                        rows.iter()
                            .all(|row| match row.get("type").and_then(Value::as_str) {
                                Some("reasoning") => row
                                    .get("status")
                                    .is_none_or(|st| item_status_ok(st.as_str())),
                                Some("message") => {
                                    item_status_ok(row.get("status").and_then(Value::as_str))
                                }
                                _ => false,
                            })
                            && rows.iter().any(|row| {
                                match row.get("type").and_then(Value::as_str) {
                                    Some("message") => {
                                        row.get("role").and_then(Value::as_str) == Some("assistant")
                                            && row
                                                .get("content")
                                                .and_then(Value::as_array)
                                                .is_some_and(|content| {
                                                    content.iter().any(|item| {
                                                        item.get("type").and_then(Value::as_str)
                                                            == Some("output_text")
                                                            && text(item.get("text"))
                                                    })
                                                })
                                    }
                                    Some("reasoning") => {
                                        text(row.get("encrypted_content"))
                                            || row
                                                .get("summary")
                                                .and_then(Value::as_array)
                                                .is_some_and(|summary| {
                                                    summary
                                                        .iter()
                                                        .any(|item| text(item.get("text")))
                                                })
                                            || row
                                                .get("content")
                                                .and_then(Value::as_array)
                                                .is_some_and(|content| {
                                                    content
                                                        .iter()
                                                        .any(|item| text(item.get("text")))
                                                })
                                    }
                                    _ => false,
                                }
                            })
                    })
        }
        ApiProtocol::OpenaiChat => {
            value.get("object").and_then(Value::as_str) == Some("chat.completion")
                && value
                    .get("choices")
                    .and_then(Value::as_array)
                    .is_some_and(|rows| {
                        !rows.is_empty()
                            && rows.iter().all(|row| {
                                matches!(
                                    row.get("finish_reason").and_then(Value::as_str),
                                    Some("stop" | "length")
                                ) && row.get("message").is_some_and(|message| {
                                    message.get("role").and_then(Value::as_str) == Some("assistant")
                                        && message.get("tool_calls").is_none_or(Value::is_null)
                                        && message.get("function_call").is_none_or(Value::is_null)
                                        && (text(message.get("content"))
                                            || text(message.get("reasoning_content"))
                                            || text(message.get("reasoning")))
                                })
                            })
                    })
        }
    };
    if valid {
        Ok(())
    } else {
        Err(CheckFailure::InvalidResponse)
    }
}

#[cfg(test)]
#[path = "../../tests/agent_config_checks_http.rs"]
mod tests;
