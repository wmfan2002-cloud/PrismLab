//! URL/origin safety validation, private/loopback classification, and log redaction.

use std::{
    collections::HashSet,
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    str::FromStr,
    sync::{
        RwLock,
        atomic::{AtomicU16, Ordering},
    },
};

use serde::{Deserialize, Serialize};

const MAX_URL_BYTES: usize = 8192;
const MAX_LOG_URL_CHARS: usize = 512;
const MAX_ACTIVITY_TEXT_CHARS: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PolicyError {
    EmptyUrl,
    TooLong,
    InvalidCharacters,
    DisallowedScheme(String),
    InvalidAuthority(&'static str),
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyUrl => f.write_str("URL must not be empty."),
            Self::TooLong => f.write_str("URL exceeds maximum allowed length (8192 bytes)."),
            Self::InvalidCharacters => {
                f.write_str("URL contains forbidden whitespace or control characters.")
            }
            Self::DisallowedScheme(scheme) => write!(
                f,
                "URL scheme '{scheme}' is not allowed; only http://, https://, and about:blank are permitted."
            ),
            Self::InvalidAuthority(reason) => write!(f, "Invalid URL authority: {reason}."),
        }
    }
}

impl std::error::Error for PolicyError {}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct ParsedOrigin {
    pub scheme: String,
    pub host: String,
    pub port: u16,
}

impl fmt::Display for ParsedOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let is_default = (self.scheme == "http" && self.port == 80)
            || (self.scheme == "https" && self.port == 443);
        if is_default {
            write!(f, "{}://{}", self.scheme, self.host)
        } else {
            write!(f, "{}://{}:{}", self.scheme, self.host, self.port)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ValidatedUrl {
    pub raw: String,
    pub origin: Option<ParsedOrigin>,
    pub is_about_blank: bool,
    pub is_private_or_loopback: bool,
}

/// Operator-owned exact-origin exceptions, shared by navigation and the
/// connection broker. Agents cannot enlarge this list through a page or tool.
#[derive(Default)]
pub(crate) struct NetworkPolicy {
    service_port: AtomicU16,
    private_origins: RwLock<HashSet<ParsedOrigin>>,
}

impl NetworkPolicy {
    pub(crate) fn set_service_port(&self, port: u16) {
        self.service_port.store(port, Ordering::Release);
    }

    pub(crate) fn set_private_origins(&self, origins: &[String]) -> Result<(), PolicyError> {
        let mut checked = HashSet::new();
        for value in origins {
            let url = validate_navigation_url(value)?;
            let origin = url.origin.ok_or(PolicyError::InvalidAuthority(
                "a private origin must be HTTP or HTTPS",
            ))?;
            if value.trim_end_matches('/') != origin.to_string() {
                return Err(PolicyError::InvalidAuthority(
                    "allowlist entries must be exact origins without paths",
                ));
            }
            checked.insert(origin);
        }
        *self
            .private_origins
            .write()
            .map_err(|_| PolicyError::InvalidAuthority("network policy is unavailable"))? = checked;
        Ok(())
    }

    pub(crate) fn check_origin(&self, origin: &ParsedOrigin) -> Result<(), String> {
        let host = origin.host.trim_matches(['[', ']']).trim_end_matches('.');
        if host.eq_ignore_ascii_case("metadata.google.internal")
            || host.eq_ignore_ascii_case("instance-data.ec2.internal")
        {
            return Err("浏览器禁止访问云元数据服务。".into());
        }
        if let Ok(ip) = host.parse::<IpAddr>() {
            return self.check_addresses(origin, &[SocketAddr::new(ip, origin.port)]);
        }
        if is_private_or_loopback(host) && !self.allowed(origin) {
            return Err("浏览器默认禁止访问私有网络；请在可信启动配置 PRISMLAB_BROWSER_ALLOWED_ORIGINS 中明确允许该源。".into());
        }
        if (host.eq_ignore_ascii_case("localhost") || host.ends_with(".localhost"))
            && origin.port == self.service_port.load(Ordering::Acquire)
        {
            return Err("浏览器禁止访问 PrismLab 服务自身。".into());
        }
        Ok(())
    }

    fn allowed(&self, origin: &ParsedOrigin) -> bool {
        self.private_origins
            .read()
            .is_ok_and(|origins| origins.contains(origin))
    }

    pub(crate) async fn check_resolved_origin(&self, origin: &ParsedOrigin) -> Result<(), String> {
        self.check_origin(origin)?;
        let host = origin.host.trim_matches(['[', ']']);
        let addresses = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            tokio::net::lookup_host((host, origin.port)),
        )
        .await
        .map_err(|_| "浏览器目标地址解析超时。".to_owned())?
        .map_err(|_| "无法解析浏览器目标地址。".to_owned())?
        .collect::<Vec<_>>();
        self.check_addresses(origin, &addresses)
    }

    pub(crate) fn check_addresses(
        &self,
        origin: &ParsedOrigin,
        addresses: &[SocketAddr],
    ) -> Result<(), String> {
        if addresses.is_empty() {
            return Err("浏览器目标未解析到地址。".into());
        }
        let service_port = self.service_port.load(Ordering::Acquire);
        for address in addresses {
            let ip = address.ip();
            let v4 = match ip {
                IpAddr::V4(ip) => Some(ip),
                IpAddr::V6(ip) => ip.to_ipv4_mapped(),
            };
            if v4.is_some_and(|ip| ip.is_link_local())
                || matches!(ip, IpAddr::V6(ip) if (ip.segments()[0] & 0xffc0) == 0xfe80)
            {
                return Err("浏览器禁止访问云元数据及链路本地地址。".into());
            }
            if service_port != 0 && origin.port == service_port {
                return Err("浏览器禁止访问 PrismLab 服务自身。".into());
            }
        }
        let ips = addresses.iter().map(SocketAddr::ip).collect::<Vec<_>>();
        if !self.allowed(origin) && prismlab_domain::validate_resolved_ips(&ips).is_err() {
            return Err("浏览器目标解析到未经允许的本机、内网或非公网地址。".into());
        }
        Ok(())
    }
}

/// Validates that `raw` uses only `http://`, `https://`, or `about:blank` and
/// parses its exact `(scheme, host, port)` origin in pure Rust.
pub(crate) fn validate_navigation_url(raw: &str) -> Result<ValidatedUrl, PolicyError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PolicyError::EmptyUrl);
    }
    if trimmed.len() > MAX_URL_BYTES {
        return Err(PolicyError::TooLong);
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(PolicyError::InvalidCharacters);
    }

    if trimmed.eq_ignore_ascii_case("about:blank") {
        return Ok(ValidatedUrl {
            raw: "about:blank".to_owned(),
            origin: None,
            is_about_blank: true,
            is_private_or_loopback: false,
        });
    }

    let Some(colon_idx) = trimmed.find(':') else {
        return Err(PolicyError::DisallowedScheme("<missing>".to_owned()));
    };
    let scheme_raw = &trimmed[..colon_idx];
    let rest = &trimmed[colon_idx + 1..];
    let scheme = scheme_raw.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https") {
        return Err(PolicyError::DisallowedScheme(scheme));
    }
    let Some(after_slashes) = rest.strip_prefix("//") else {
        return Err(PolicyError::InvalidAuthority("expected '//' after scheme"));
    };

    let authority_end = after_slashes
        .find(['/', '?', '#'])
        .unwrap_or(after_slashes.len());
    let authority = &after_slashes[..authority_end];
    if authority.is_empty() {
        return Err(PolicyError::InvalidAuthority("host is missing"));
    }
    if authority.contains('@') {
        return Err(PolicyError::InvalidAuthority(
            "embedded credentials (userinfo@) are not permitted",
        ));
    }
    if authority.contains('\\') {
        return Err(PolicyError::InvalidAuthority(
            "backslash is not permitted in authority",
        ));
    }

    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = parse_host_and_port(authority, default_port)?;
    let is_private = is_private_or_loopback(&host);

    Ok(ValidatedUrl {
        raw: trimmed.to_owned(),
        origin: Some(ParsedOrigin { scheme, host, port }),
        is_about_blank: false,
        is_private_or_loopback: is_private,
    })
}

fn parse_host_and_port(authority: &str, default_port: u16) -> Result<(String, u16), PolicyError> {
    if let Some(rest) = authority.strip_prefix('[') {
        let Some(end_bracket) = rest.find(']') else {
            return Err(PolicyError::InvalidAuthority("unclosed IPv6 bracket"));
        };
        let ipv6_str = &rest[..end_bracket];
        if ipv6_str.contains('%') {
            return Err(PolicyError::InvalidAuthority(
                "IPv6 zone identifiers are not permitted",
            ));
        }
        let ipv6 = Ipv6Addr::from_str(ipv6_str)
            .map_err(|_| PolicyError::InvalidAuthority("invalid IPv6 address"))?;
        let after = &rest[end_bracket + 1..];
        let port = parse_optional_port(after, default_port)?;
        return Ok((format!("[{ipv6}]"), port));
    }

    let (host_raw, port_part) = match authority.find(':') {
        Some(idx) => (&authority[..idx], &authority[idx..]),
        None => (authority, ""),
    };
    if host_raw.is_empty() {
        return Err(PolicyError::InvalidAuthority("host is empty"));
    }
    if port_part.len() > 1 && port_part[1..].contains(':') {
        return Err(PolicyError::InvalidAuthority(
            "unbracketed IPv6 or multiple colons in authority",
        ));
    }
    let port = parse_optional_port(port_part, default_port)?;

    let host_lower = host_raw.to_ascii_lowercase();
    validate_hostname_or_ipv4(&host_lower)?;
    Ok((host_lower, port))
}

fn parse_optional_port(after: &str, default_port: u16) -> Result<u16, PolicyError> {
    if after.is_empty() {
        return Ok(default_port);
    }
    let Some(digits) = after.strip_prefix(':') else {
        return Err(PolicyError::InvalidAuthority(
            "unexpected characters after host",
        ));
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(PolicyError::InvalidAuthority("port must be numeric"));
    }
    let port: u16 = digits
        .parse()
        .map_err(|_| PolicyError::InvalidAuthority("port out of range"))?;
    if port == 0 {
        return Err(PolicyError::InvalidAuthority("port 0 is not allowed"));
    }
    Ok(port)
}

fn validate_hostname_or_ipv4(host: &str) -> Result<(), PolicyError> {
    if host.len() > 253 {
        return Err(PolicyError::InvalidAuthority("hostname too long"));
    }
    if host.starts_with('.') || host.contains("..") {
        return Err(PolicyError::InvalidAuthority("invalid empty domain label"));
    }
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
    {
        return Err(PolicyError::InvalidAuthority(
            "hostname contains invalid characters",
        ));
    }
    let trimmed = host.trim_end_matches('.');
    if trimmed.is_empty() {
        return Err(PolicyError::InvalidAuthority("host is empty"));
    }
    if Ipv4Addr::from_str(trimmed).is_ok() {
        return Ok(());
    }
    // Reject ambiguous numeric/hex/octal IPv4 encodings (e.g. `2130706433`, `0x7f.1`).
    if trimmed.bytes().all(|b| b.is_ascii_digit())
        || trimmed.starts_with("0x")
        || trimmed.split('.').all(|part| {
            !part.is_empty() && (part.bytes().all(|b| b.is_ascii_digit()) || part.starts_with("0x"))
        })
    {
        return Err(PolicyError::InvalidAuthority(
            "non-canonical numeric IPv4 notation is not permitted",
        ));
    }
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 || label.starts_with('-') || label.ends_with('-') {
            return Err(PolicyError::InvalidAuthority("malformed hostname label"));
        }
    }
    Ok(())
}

/// Classifies whether a host refers to localhost, loopback, RFC1918 private,
/// link-local, CGNAT, or IPv6 unique-local / link-local ranges.
pub(crate) fn is_private_or_loopback(host: &str) -> bool {
    let bare = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();

    if bare.is_empty() {
        return true;
    }
    if bare == "localhost" || bare.ends_with(".localhost") {
        return true;
    }
    if let Ok(v4) = Ipv4Addr::from_str(&bare) {
        return is_private_ipv4(v4);
    }
    if let Ok(v6) = Ipv6Addr::from_str(&bare) {
        return is_private_ipv6(v6);
    }
    false
}

fn is_private_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_broadcast()
        || octets[0] == 0
        || (octets[0] == 100 && (octets[1] & 0b1100_0000) == 64)
}

fn is_private_ipv6(ip: Ipv6Addr) -> bool {
    if ip.is_loopback() || ip.is_unspecified() {
        return true;
    }
    let segs = ip.segments();
    // Unique local fc00::/7
    if (segs[0] & 0xfe00) == 0xfc00 {
        return true;
    }
    // Link-local fe80::/10
    if (segs[0] & 0xffc0) == 0xfe80 {
        return true;
    }
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_private_ipv4(v4);
    }
    // Deprecated IPv4-compatible ::a.b.c.d
    if segs[0..6] == [0; 6] {
        let octets = ip.octets();
        let v4 = Ipv4Addr::new(octets[12], octets[13], octets[14], octets[15]);
        return is_private_ipv4(v4);
    }
    false
}

/// Redacts query strings, fragments, and any embedded credentials when recording
/// network diagnostic logs.
pub(crate) fn redact_url_for_log(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("data:") {
        return "data:<redacted>".to_owned();
    }
    if lower == "about:blank" {
        return "about:blank".to_owned();
    }

    let (without_fragment, _) = match trimmed.find('#') {
        Some(idx) => (&trimmed[..idx], true),
        None => (trimmed, false),
    };
    let (base, had_query) = match without_fragment.find('?') {
        Some(idx) => (&without_fragment[..idx], true),
        None => (without_fragment, false),
    };

    let sanitized = if let Some(scheme_sep) = base.find("://") {
        let after = &base[scheme_sep + 3..];
        let auth_end = after.find('/').unwrap_or(after.len());
        let authority = &after[..auth_end];
        let path = &after[auth_end..];
        if let Some(at_pos) = authority.rfind('@') {
            format!(
                "{}://[redacted]@{}",
                &base[..scheme_sep],
                &authority[at_pos + 1..]
            ) + path
        } else {
            base.to_owned()
        }
    } else {
        base.to_owned()
    };

    let mut out = truncate_chars(&sanitized, MAX_LOG_URL_CHARS);
    if had_query {
        out.push_str("?[redacted]");
    }
    out
}

/// Redacts password input values and truncates typed text in activity summaries.
pub(crate) fn redact_text_for_activity(text: &str, is_password: bool) -> String {
    if is_password {
        return "[redacted password]".to_owned();
    }
    let collapsed: String = text
        .chars()
        .map(|c| {
            if c.is_control() || c == '\n' || c == '\r' || c == '\t' {
                ' '
            } else {
                c
            }
        })
        .collect();
    let trimmed = collapsed.trim();
    if trimmed.chars().count() <= MAX_ACTIVITY_TEXT_CHARS {
        trimmed.to_owned()
    } else {
        let mut s = truncate_chars(trimmed, MAX_ACTIVITY_TEXT_CHARS);
        s.push_str("...");
        s
    }
}

pub(crate) fn truncate_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_owned();
    }
    input.chars().take(max_chars).collect()
}

#[cfg(test)]
mod network_tests {
    use super::*;

    fn origin(url: &str) -> ParsedOrigin {
        validate_navigation_url(url).unwrap().origin.unwrap()
    }

    #[test]
    fn private_access_requires_exact_origin_and_metadata_and_lab_remain_forbidden() {
        let policy = NetworkPolicy::default();
        policy.set_service_port(3847);
        for url in [
            "http://127.0.0.1:8000",
            "https://10.0.0.1",
            "http://169.254.169.254",
            "http://[::ffff:169.254.169.254]",
        ] {
            assert!(policy.check_origin(&origin(url)).is_err());
        }
        policy
            .set_private_origins(&[
                "http://127.0.0.1:8000".into(),
                "http://127.0.0.1:3847".into(),
                "http://169.254.169.254".into(),
            ])
            .unwrap();
        assert!(
            policy
                .check_origin(&origin("http://127.0.0.1:8000"))
                .is_ok()
        );
        assert!(
            policy
                .check_origin(&origin("http://127.0.0.1:8001"))
                .is_err()
        );
        assert!(
            policy
                .check_origin(&origin("http://127.0.0.1:3847"))
                .is_err()
        );
        assert!(
            policy
                .check_origin(&origin("http://169.254.169.254"))
                .is_err()
        );
        assert!(
            policy
                .set_private_origins(&["http://127.0.0.1:8000/path".into()])
                .is_err()
        );
    }

    #[test]
    fn every_resolved_address_is_checked_before_connecting() {
        let policy = NetworkPolicy::default();
        let origin = origin("https://public.example");
        assert!(
            policy
                .check_addresses(&origin, &[SocketAddr::from(([93, 184, 216, 34], 443))])
                .is_ok()
        );
        for private in [
            [127, 0, 0, 1],
            [10, 0, 0, 1],
            [169, 254, 169, 254],
            [198, 18, 0, 1],
        ] {
            assert!(
                policy
                    .check_addresses(
                        &origin,
                        &[
                            SocketAddr::from(([93, 184, 216, 34], 443)),
                            SocketAddr::from((private, 443))
                        ]
                    )
                    .is_err()
            );
        }
    }
}
