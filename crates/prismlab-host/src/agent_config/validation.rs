use std::{collections::BTreeSet, net::IpAddr};

use super::{AgentConfigError, ApiAuthentication, ChannelInput};

pub(super) fn identifier(value: &str) -> Result<(), AgentConfigError> {
    if value.is_empty()
        || value.len() > 96
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(AgentConfigError::InvalidInput("配置编号格式不受支持。"));
    }
    Ok(())
}

fn text(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.len() <= max
        && !value.chars().any(char::is_control)
}

/// A deliberately restricted literal HTTP(S) base, not a URL rewriting tool.
/// No user-info, query, fragment, Unicode host, shell expansion or implicit /v1.
pub(crate) fn endpoint_host(
    value: &str,
    allow_loopback_http: bool,
) -> Result<String, AgentConfigError> {
    let bad =
        || AgentConfigError::InvalidInput("端点必须是无认证信息、查询或片段的 HTTPS 根地址。");
    if !text(value, 2048)
        || value.chars().any(char::is_whitespace)
        || value.chars().any(|c| matches!(c, '@' | '?' | '#' | '\\'))
    {
        return Err(bad());
    }
    let (http, rest) = if let Some(rest) = value.strip_prefix("https://") {
        (false, rest)
    } else if let Some(rest) = value.strip_prefix("http://") {
        (true, rest)
    } else {
        return Err(bad());
    };
    let authority = rest.split('/').next().ok_or_else(bad)?;
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, suffix) = bracketed.split_once(']').ok_or_else(bad)?;
        if !matches!(host.parse::<IpAddr>(), Ok(IpAddr::V6(_))) {
            return Err(bad());
        }
        let port = if suffix.is_empty() {
            None
        } else {
            Some(suffix.strip_prefix(':').ok_or_else(bad)?)
        };
        (host, port)
    } else {
        let (host, port) = match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        };
        if host.is_empty()
            || !host.is_ascii()
            || host.len() > 253
            || host.split('.').any(|label| {
                label.is_empty()
                    || label.len() > 63
                    || label.starts_with('-')
                    || label.ends_with('-')
                    || !label
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
        {
            return Err(bad());
        }
        (host, port)
    };
    if let Some(port) = port
        && (port.is_empty()
            || !port.bytes().all(|c| c.is_ascii_digit())
            || port.parse::<u16>().ok().is_none_or(|p| p == 0))
    {
        return Err(bad());
    }
    if http
        && !(allow_loopback_http
            && (host.eq_ignore_ascii_case("localhost")
                || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())))
    {
        return Err(bad());
    }
    // Percent escapes must be valid and must not smuggle URL controls/delimiters.
    let bytes = value.as_bytes();
    let mut offset = 0;
    while offset < bytes.len() {
        if bytes[offset] == b'%' {
            let Some(pair) = bytes.get(offset + 1..offset + 3) else {
                return Err(bad());
            };
            let pair = std::str::from_utf8(pair).map_err(|_| bad())?;
            let decoded = u8::from_str_radix(pair, 16).map_err(|_| bad())?;
            if decoded.is_ascii_control() || matches!(decoded, b'@' | b'?' | b'#' | b'\\') {
                return Err(bad());
            }
            offset += 2;
        }
        offset += 1;
    }
    Ok(host.to_ascii_lowercase())
}

/// A user-selected CONNECT proxy origin. Keep URL credentials and implicit
/// schemes out of both the saved public view and the check's durable receipt.
pub(super) fn http_proxy(value: &str) -> Result<String, AgentConfigError> {
    let bad = || {
        AgentConfigError::InvalidInput(
            "代理应为 http:// 或 https:// 的主机与端口，不含账号、密码、路径、查询或片段。",
        )
    };
    if !text(value, 2048)
        || value.chars().any(char::is_whitespace)
        || value
            .chars()
            .any(|c| matches!(c, '@' | '?' | '#' | '\\' | '%'))
    {
        return Err(bad());
    }
    let (scheme, rest) = value.split_once("://").ok_or_else(bad)?;
    if !matches!(scheme, "http" | "https") {
        return Err(bad());
    }
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    if authority.is_empty() || authority.contains('/') {
        return Err(bad());
    }
    // Reuse the endpoint authority grammar, allowing HTTP proxies outside
    // loopback without relaxing the provider endpoint's own HTTP rule.
    endpoint_host(&format!("https://{authority}"), false).map_err(|_| bad())?;
    let normalized = format!("{scheme}://{}", authority.to_ascii_lowercase());
    ureq::Proxy::new(&normalized).map_err(|_| bad())?;
    Ok(normalized)
}

pub(super) fn channel(input: &ChannelInput, secret: Option<&str>) -> Result<(), AgentConfigError> {
    if !text(&input.name, 160) || !text(&input.provider_label, 160) {
        return Err(AgentConfigError::InvalidInput(
            "渠道及提供方名称不能为空或含控制字符。",
        ));
    }
    if let Some(preset) = &input.preset_id {
        identifier(preset)?;
    }
    endpoint_host(&input.base_url, input.allow_loopback_http)?;
    if input.auth == ApiAuthentication::None {
        if secret.is_some() {
            return Err(AgentConfigError::InvalidInput("无认证渠道必须清除密钥。"));
        }
    } else if !secret.is_some_and(|secret| text(secret, 16_384)) {
        return Err(AgentConfigError::InvalidInput("此认证方式需要非空密钥。"));
    }
    if input.models.len() > 5000 {
        return Err(AgentConfigError::InvalidInput("模型列表超过上限。"));
    }
    const MAX_TOKEN_COUNT: u64 = 9_007_199_254_740_991;
    let valid_tokens =
        |values: &[String]| values.len() <= 16 && values.iter().all(|value| text(value, 64));
    let mut ids = BTreeSet::new();
    for model in &input.models {
        if !text(&model.id, 256)
            || !ids.insert(&model.id)
            || model.label.as_ref().is_some_and(|label| !text(label, 256))
            || model
                .observed_at
                .as_ref()
                .is_some_and(|date| !text(date, 64))
            || model
                .reasoning_efforts
                .as_deref()
                .is_some_and(|values| !valid_tokens(values))
            || model
                .custom_efforts
                .as_deref()
                .is_some_and(|values| !valid_tokens(values))
            || model
                .default_effort
                .as_deref()
                .is_some_and(|value| !text(value, 64))
            || model
                .service_tiers
                .as_deref()
                .is_some_and(|values| !valid_tokens(values))
            || model
                .context_window
                .is_some_and(|count| !(1..=MAX_TOKEN_COUNT).contains(&count))
            || model
                .max_output_tokens
                .is_some_and(|count| !(1..=MAX_TOKEN_COUNT).contains(&count))
        {
            return Err(AgentConfigError::InvalidInput("模型条目无效或重复。"));
        }
    }
    if input
        .default_model
        .as_ref()
        .is_some_and(|model| !text(model, 256))
    {
        return Err(AgentConfigError::InvalidInput("默认模型编号无效。"));
    }
    Ok(())
}
