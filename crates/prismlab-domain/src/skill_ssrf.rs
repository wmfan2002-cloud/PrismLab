//! Pure guards for anonymous public Skill imports.
//!
//! Before each request (including redirects), validate the URL, resolve its host,
//! and validate the complete address set. The caller must connect only to those
//! checked addresses, without a second DNS lookup, and send no authentication or
//! cookies. These functions perform no DNS, network, or configuration I/O.

use std::{
    error::Error,
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

/// An HTTPS URL whose syntax, literal address and tokenless-import rules passed.
/// DNS names still require [`validate_resolved_ips`] before connecting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedSkillUrl {
    url: String,
    host: String,
    ip_literal: Option<IpAddr>,
}

impl ValidatedSkillUrl {
    /// The validated input, preserving its path, query and fragment exactly.
    pub fn as_str(&self) -> &str {
        &self.url
    }

    /// Lower-case DNS name without a trailing dot, or an unbracketed IP address.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// A checked literal address, when the URL needs no DNS resolution.
    pub fn ip_literal(&self) -> Option<IpAddr> {
        self.ip_literal
    }
}

/// Errors contain no submitted URL, query value or credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillUrlError {
    HttpsRequired,
    InvalidCharacter,
    InvalidEncoding,
    EmptyHost,
    InvalidHost,
    EmbeddedCredentials,
    PortNotAllowed,
    LocalHostname,
    CredentialQueryParameter,
    NonPublicIp,
    NoResolvedAddresses,
}

impl fmt::Display for SkillUrlError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::HttpsRequired => "public Skill imports require an https:// URL",
            Self::InvalidCharacter => {
                "Skill URL contains whitespace, control characters or a backslash"
            }
            Self::InvalidEncoding => "Skill URL contains invalid percent encoding",
            Self::EmptyHost => "Skill URL must contain a host",
            Self::InvalidHost => "Skill URL must use an ASCII DNS name or a canonical IP literal",
            Self::EmbeddedCredentials => "anonymous Skill imports cannot use embedded credentials",
            Self::PortNotAllowed => {
                "public Skill imports allow only the default HTTPS port or :443"
            }
            Self::LocalHostname => "public Skill imports cannot use local or internal hostnames",
            Self::CredentialQueryParameter => {
                "anonymous Skill imports cannot use credential query parameters"
            }
            Self::NonPublicIp => "public Skill imports require a public IP address",
            Self::NoResolvedAddresses => "Skill host resolved to no IP addresses",
        })
    }
}

impl Error for SkillUrlError {}

/// Validate before DNS resolution. Only HTTPS on port 443 is accepted.
///
/// Hosts use ASCII DNS syntax (international names must already be Punycode).
/// Ambiguous numeric hosts, escaped authorities, zone IDs and backslashes are
/// rejected so an HTTP client's URL parser cannot reinterpret the destination.
pub fn validate_public_skill_url(raw: &str) -> Result<ValidatedSkillUrl, SkillUrlError> {
    if raw
        .chars()
        .any(|character| character.is_whitespace() || character.is_control() || character == '\\')
    {
        return Err(SkillUrlError::InvalidCharacter);
    }
    let remainder = raw
        .strip_prefix("https://")
        .ok_or(SkillUrlError::HttpsRequired)?;
    let authority_end = remainder.find(['/', '?', '#']).unwrap_or(remainder.len());
    let authority = &remainder[..authority_end];
    if authority.contains('@') {
        return Err(SkillUrlError::EmbeddedCredentials);
    }
    let (host, ip_literal) = validate_authority(authority)?;
    let tail = &remainder[authority_end..];
    validate_escapes(tail)?;
    validate_query(tail)?;
    Ok(ValidatedSkillUrl {
        url: raw.to_owned(),
        host,
        ip_literal,
    })
}

fn validate_authority(authority: &str) -> Result<(String, Option<IpAddr>), SkillUrlError> {
    if let Some(bracketed) = authority.strip_prefix('[') {
        let (literal, suffix) = bracketed
            .split_once(']')
            .ok_or(SkillUrlError::InvalidHost)?;
        validate_port_suffix(suffix)?;
        let ip = literal
            .parse::<Ipv6Addr>()
            .map_err(|_| SkillUrlError::InvalidHost)?;
        validate_resolved_ip(IpAddr::V6(ip))?;
        return Ok((ip.to_string(), Some(IpAddr::V6(ip))));
    }

    let (host, suffix) = authority
        .find(':')
        .map_or((authority, ""), |index| authority.split_at(index));
    if host.is_empty() {
        return Err(SkillUrlError::EmptyHost);
    }
    validate_port_suffix(suffix)?;
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        validate_resolved_ip(IpAddr::V4(ip))?;
        return Ok((host, Some(IpAddr::V4(ip))));
    }
    if host.len() > 253
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
    {
        return Err(SkillUrlError::InvalidHost);
    }
    if !host.contains('.')
        || ["localhost", "local", "internal", "lan", "home.arpa"]
            .iter()
            .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
    {
        return Err(SkillUrlError::LocalHostname);
    }
    // WHATWG clients accept shortened, octal, hexadecimal and integer IPv4.
    // Only std's canonical dotted-decimal parser above may accept an IPv4 host.
    let last_label = host.rsplit('.').next().unwrap_or_default();
    if last_label.bytes().all(|byte| byte.is_ascii_digit())
        || last_label
            .strip_prefix("0x")
            .is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(SkillUrlError::InvalidHost);
    }
    Ok((host, None))
}

fn validate_port_suffix(suffix: &str) -> Result<(), SkillUrlError> {
    if matches!(suffix, "" | ":443") {
        Ok(())
    } else {
        Err(SkillUrlError::PortNotAllowed)
    }
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn escaped_byte(bytes: &[u8]) -> Result<u8, SkillUrlError> {
    let high = bytes.get(1).copied().and_then(hex_digit);
    let low = bytes.get(2).copied().and_then(hex_digit);
    match (high, low) {
        (Some(high), Some(low)) => Ok((high << 4) | low),
        _ => Err(SkillUrlError::InvalidEncoding),
    }
}

fn validate_escapes(tail: &str) -> Result<(), SkillUrlError> {
    let mut bytes = tail.as_bytes();
    while let Some(first) = bytes.first() {
        if *first == b'%' {
            if escaped_byte(bytes)?.is_ascii_control() {
                return Err(SkillUrlError::InvalidCharacter);
            }
            bytes = &bytes[3..];
        } else {
            bytes = &bytes[1..];
        }
    }
    Ok(())
}

fn decoded_query_name(name: &str) -> Result<String, SkillUrlError> {
    let mut decoded = Vec::with_capacity(name.len());
    let mut bytes = name.as_bytes();
    while let Some(first) = bytes.first() {
        match first {
            b'%' => {
                decoded.push(escaped_byte(bytes)?);
                bytes = &bytes[3..];
            }
            byte => {
                decoded.push(if *byte == b'+' { b' ' } else { *byte });
                bytes = &bytes[1..];
            }
        }
    }
    String::from_utf8(decoded)
        .map(|name| name.trim().to_ascii_lowercase())
        .map_err(|_| SkillUrlError::InvalidEncoding)
}

fn validate_query(tail: &str) -> Result<(), SkillUrlError> {
    let without_fragment = tail.split('#').next().unwrap_or_default();
    let Some((_, query)) = without_fragment.split_once('?') else {
        return Ok(());
    };
    for parameter in query.split(['&', ';']) {
        let name = parameter.split('=').next().unwrap_or_default();
        if matches!(
            decoded_query_name(name)?.as_str(),
            "token"
                | "access_token"
                | "auth"
                | "key"
                | "apikey"
                | "api_key"
                | "secret"
                | "password"
                | "sig"
                | "signature"
                | "x-amz-signature"
                | "x-amz-security-token"
                | "x-amz-credential"
                | "x-goog-signature"
                | "x-goog-credential"
                | "private_token"
                | "refresh_token"
                | "id_token"
                | "client_secret"
        ) {
            return Err(SkillUrlError::CredentialQueryParameter);
        }
    }
    Ok(())
}

/// Check a resolved or literal address against the public-import address policy.
/// IPv4-embedded addresses use the same IPv4 checks as native IPv4 addresses.
pub fn validate_resolved_ip(ip: IpAddr) -> Result<(), SkillUrlError> {
    let public = match ip {
        IpAddr::V4(ip) => public_ipv4(ip),
        IpAddr::V6(ip) => public_ipv6(ip),
    };
    if public {
        Ok(())
    } else {
        Err(SkillUrlError::NonPublicIp)
    }
}

/// Require at least one address and reject a mixed public/private DNS answer.
pub fn validate_resolved_ips(ips: &[IpAddr]) -> Result<(), SkillUrlError> {
    if ips.is_empty() {
        return Err(SkillUrlError::NoResolvedAddresses);
    }
    ips.iter().try_for_each(|ip| validate_resolved_ip(*ip))
}

fn public_ipv4(ip: Ipv4Addr) -> bool {
    !matches!(
        ip.octets(),
        [0 | 10 | 127, ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 0, 0 | 2, _]
            | [192, 88, 99, _] // Retired 6to4 relay anycast.
            | [192, 168, ..]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _]
            | [224..=255, ..]
    )
}

fn public_embedded_ipv4(ip: Ipv6Addr) -> bool {
    let octets = ip.octets();
    public_ipv4(Ipv4Addr::new(
        octets[12], octets[13], octets[14], octets[15],
    ))
}

fn public_ipv6(ip: Ipv6Addr) -> bool {
    let segments = ip.segments();
    if matches!(
        segments,
        [0, 0, 0, 0, 0, 0 | 0xffff, _, _] | [0x64, 0xff9b, 0, 0, 0, 0, _, _]
    ) {
        return public_embedded_ipv4(ip);
    }

    // Admit global unicast, excluding protocol-assignment, documentation and
    // retired tunnel space. This also excludes ULA, link/site-local, multicast,
    // discard-only, local-use NAT64 and other reserved space outside 2000::/3.
    let global_unicast = segments[0] & 0xe000 == 0x2000
        && !(segments[0] == 0x2001 && segments[1] < 0x0200)
        && !(segments[0] == 0x2001 && segments[1] == 0x0db8)
        && segments[0] != 0x2002
        && segments[0] != 0x3ffe
        && !(segments[0] == 0x3fff && segments[1] & 0xf000 == 0);
    if !global_unicast {
        return false;
    }

    // RFC 5214 ISATAP interface identifiers embed an IPv4 address in octets 12..16.
    if (segments[4] & 0xfdff) == 0 && segments[5] == 0x5efe {
        return public_embedded_ipv4(ip);
    }

    true
}

/// Whether the complete core `SKILL.md` was delivered with the Agent input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillInjectionAccounting {
    Injected,
    OnDemand,
}

impl SkillInjectionAccounting {
    /// Set the flag only after the complete core bytes were delivered. A preview,
    /// truncated body, failed delivery or merely loaded file stays on demand.
    pub const fn from_delivery(full_skill_md_delivered: bool) -> Self {
        if full_skill_md_delivered {
            Self::Injected
        } else {
            Self::OnDemand
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(raw: &str) -> IpAddr {
        raw.parse().unwrap()
    }

    #[test]
    fn accepts_public_https_urls_and_preserves_the_resource_reference() {
        for raw in [
            "https://github.com/team/repo/blob/main/SKILL.md",
            "https://Raw.GitHubUserContent.com.:443/team/repo/main/SKILL.md?ref=main#usage",
            "https://example.com/skill%20name/SKILL.md?branch=feature%2Fdocs",
            "https://xn--bcher-kva.example/SKILL.md",
            "https://example.com/SKILL.md#?token=fragment-only",
            "https://example.com/SKILL.md?tokenizer=words&reference=token",
        ] {
            assert_eq!(validate_public_skill_url(raw).unwrap().as_str(), raw);
        }
        let validated = validate_public_skill_url("https://EXAMPLE.COM.:443/SKILL.md").unwrap();
        assert_eq!(validated.host(), "example.com");
        assert_eq!(validated.ip_literal(), None);
    }

    #[test]
    fn accepts_public_ip_literals() {
        for (raw, address) in [
            ("https://8.8.8.8/SKILL.md", "8.8.8.8"),
            ("https://1.1.1.1.:443/SKILL.md", "1.1.1.1"),
            (
                "https://[2606:4700:4700::1111]:443/SKILL.md",
                "2606:4700:4700::1111",
            ),
            ("https://[::ffff:8.8.8.8]/SKILL.md", "::ffff:8.8.8.8"),
            ("https://[::8.8.8.8]/SKILL.md", "::8.8.8.8"),
            ("https://[64:ff9b::8.8.8.8]/SKILL.md", "64:ff9b::8.8.8.8"),
        ] {
            let validated = validate_public_skill_url(raw).unwrap();
            assert_eq!(validated.ip_literal(), Some(ip(address)), "{raw}");
            assert_eq!(validated.host(), ip(address).to_string());
        }
    }

    #[test]
    fn rejects_non_https_schemes() {
        for raw in [
            "http://example.com/SKILL.md",
            "file:///etc/passwd",
            "ftp://example.com/SKILL.md",
            "data:text/plain,skill",
            "javascript:alert(1)",
            "//example.com/SKILL.md",
            "https:example.com/SKILL.md",
            "",
        ] {
            assert_eq!(
                validate_public_skill_url(raw),
                Err(SkillUrlError::HttpsRequired),
                "{raw}"
            );
        }
    }

    #[test]
    fn rejects_embedded_credentials_without_echoing_them() {
        for raw in [
            "https://user:sensitive-test-value@example.com/SKILL.md",
            "https://sensitive-test-value@example.com/SKILL.md",
            "https://@example.com/SKILL.md",
        ] {
            let error = validate_public_skill_url(raw).unwrap_err();
            assert_eq!(error, SkillUrlError::EmbeddedCredentials);
            assert!(!error.to_string().contains("sensitive-test-value"));
            assert!(!format!("{error:?}").contains("sensitive-test-value"));
        }
    }

    #[test]
    fn rejects_whitespace_controls_and_parser_ambiguities() {
        for raw in [
            " https://example.com/SKILL.md",
            "https://example.com/a b",
            "https://example.com/\tSKILL.md",
            "https://exam\nple.com/SKILL.md",
            "https://example.com/\u{2003}SKILL.md",
            "https://example.com/\0",
            "https://example.com\\@127.0.0.1/SKILL.md",
            "https://example.com/%0d%0a",
            "https://example.com/?value=%00",
        ] {
            assert_eq!(
                validate_public_skill_url(raw),
                Err(SkillUrlError::InvalidCharacter),
                "{raw:?}"
            );
        }
        for raw in [
            "https://example.com/%",
            "https://example.com/%2",
            "https://example.com/%xx",
            "https://example.com/?%ff=value",
        ] {
            assert_eq!(
                validate_public_skill_url(raw),
                Err(SkillUrlError::InvalidEncoding),
                "{raw}"
            );
        }
    }

    #[test]
    fn rejects_empty_hosts_malformed_authorities_and_nonstandard_ports() {
        for raw in [
            "https://",
            "https:///SKILL.md",
            "https://:443/SKILL.md",
            "https://?ref=main",
        ] {
            assert_eq!(
                validate_public_skill_url(raw),
                Err(SkillUrlError::EmptyHost),
                "{raw}"
            );
        }
        for port in [
            "80", "22", "8080", "8443", "0", "0443", "443:80", "+443", "",
        ] {
            let raw = format!("https://example.com:{port}/SKILL.md");
            assert_eq!(
                validate_public_skill_url(&raw),
                Err(SkillUrlError::PortNotAllowed),
                "{raw}"
            );
        }
        for raw in [
            "https://[8.8.8.8]/SKILL.md",
            "https://[2606:4700::1111/SKILL.md",
            "https://[2606:4700::1111%25zone]/SKILL.md",
            "https://exa_mple.com/SKILL.md",
            "https://-example.com/SKILL.md",
            "https://example-.com/SKILL.md",
            "https://example..com/SKILL.md",
            "https://example.com../SKILL.md",
            "https://%31%32%37.0.0.1/SKILL.md",
            "https://example%2ecom/SKILL.md",
            "https://bücher.example/SKILL.md",
        ] {
            assert_eq!(
                validate_public_skill_url(raw),
                Err(SkillUrlError::InvalidHost),
                "{raw}"
            );
        }
    }

    #[test]
    fn rejects_local_hostnames_case_insensitively_and_after_a_trailing_dot() {
        for host in [
            "localhost",
            "LOCALHOST.",
            "app.localhost",
            "printer.local",
            "api.INTERNAL.",
            "host.lan",
            "home.arpa",
            "router.home.arpa.",
            "metadata.google.internal",
            "intranet",
        ] {
            let raw = format!("https://{host}/SKILL.md");
            assert_eq!(
                validate_public_skill_url(&raw),
                Err(SkillUrlError::LocalHostname),
                "{raw}"
            );
        }
        assert!(validate_public_skill_url("https://localhost.example.com/SKILL.md").is_ok());
        assert!(validate_public_skill_url("https://notlocal.example.com/SKILL.md").is_ok());
    }

    #[test]
    fn rejects_noncanonical_numeric_hosts() {
        for host in [
            "127.1",
            "127.0.1",
            "0177.0.0.1",
            "0x7f.0.0.1",
            "127.0.0.01",
            "2130706433",
            "0x7f000001",
            "0x7f.0x0.0x0.0x1",
            "1.2.3.999",
        ] {
            assert!(
                validate_public_skill_url(&format!("https://{host}/SKILL.md")).is_err(),
                "{host}"
            );
        }
    }

    #[test]
    fn rejects_credential_query_names_including_case_and_percent_encoding() {
        for name in [
            "token",
            "access_token",
            "auth",
            "key",
            "apikey",
            "api_key",
            "secret",
            "password",
            "sig",
            "signature",
            "x-amz-signature",
            "x-amz-security-token",
            "x-amz-credential",
            "x-goog-signature",
            "x-goog-credential",
            "private_token",
            "refresh_token",
            "id_token",
            "client_secret",
            "TOKEN",
            "X-Amz-Signature",
            "X-Amz-Security-Token",
            "%74oken",
            "access%5ftoken",
            "%61pi%5Fkey",
            "to%6Ben",
            "%20token",
            "+token",
            "token%20",
            "%20x-amz-security-token%20",
            "+client_secret+",
        ] {
            for separator in ['&', ';'] {
                let raw = format!(
                    "https://example.com/SKILL.md?ref=main{separator}{name}=sensitive-test-value"
                );
                let error = validate_public_skill_url(&raw).unwrap_err();
                assert_eq!(error, SkillUrlError::CredentialQueryParameter, "{name}");
                assert!(!error.to_string().contains("sensitive-test-value"));
            }
        }
        assert_eq!(
            validate_public_skill_url("https://example.com/?token"),
            Err(SkillUrlError::CredentialQueryParameter)
        );
        assert_eq!(
            validate_public_skill_url("https://example.com/?%20token=x"),
            Err(SkillUrlError::CredentialQueryParameter)
        );
        assert_eq!(
            validate_public_skill_url("https://example.com/?+token=x"),
            Err(SkillUrlError::CredentialQueryParameter)
        );
        assert_eq!(
            validate_public_skill_url("https://example.com/?x-amz-security-token=x"),
            Err(SkillUrlError::CredentialQueryParameter)
        );
    }

    #[test]
    fn rejects_every_required_ipv4_range_and_its_boundaries() {
        for (first, last) in [
            ("0.0.0.0", "0.255.255.255"),
            ("10.0.0.0", "10.255.255.255"),
            ("100.64.0.0", "100.127.255.255"),
            ("127.0.0.0", "127.255.255.255"),
            ("169.254.0.0", "169.254.255.255"),
            ("172.16.0.0", "172.31.255.255"),
            ("192.0.0.0", "192.0.0.255"),
            ("192.0.2.0", "192.0.2.255"),
            ("192.88.99.0", "192.88.99.255"),
            ("192.168.0.0", "192.168.255.255"),
            ("198.18.0.0", "198.19.255.255"),
            ("198.51.100.0", "198.51.100.255"),
            ("203.0.113.0", "203.0.113.255"),
            ("224.0.0.0", "239.255.255.255"),
            ("240.0.0.0", "255.255.255.255"),
        ] {
            for address in [first, last] {
                assert_eq!(
                    validate_resolved_ip(ip(address)),
                    Err(SkillUrlError::NonPublicIp),
                    "{address}"
                );
                assert_eq!(
                    validate_public_skill_url(&format!("https://{address}/SKILL.md")),
                    Err(SkillUrlError::NonPublicIp),
                    "{address}"
                );
            }
        }
        assert_eq!(
            validate_public_skill_url("https://169.254.169.254/latest/meta-data"),
            Err(SkillUrlError::NonPublicIp)
        );
    }

    #[test]
    fn accepts_public_ipv4_neighbors_without_widening_the_blocked_ranges() {
        for address in [
            "1.0.0.1",
            "9.255.255.255",
            "11.0.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "126.255.255.255",
            "128.0.0.0",
            "169.253.255.255",
            "169.255.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.0.1.1",
            "192.0.3.1",
            "192.167.255.255",
            "192.169.0.0",
            "198.17.255.255",
            "198.20.0.0",
            "198.51.99.255",
            "198.51.101.0",
            "203.0.112.255",
            "203.0.114.0",
            "223.255.255.255",
        ] {
            assert_eq!(validate_resolved_ip(ip(address)), Ok(()), "{address}");
        }
    }

    #[test]
    fn rejects_nonpublic_ipv6_and_transition_space() {
        for address in [
            "::",
            "::1",
            "fc00::",
            "fdff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "fe80::",
            "febf:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
            "fec0::1",
            "ff00::",
            "ff02::1",
            "2001:db8::1",
            "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff",
            "100::1",
            "2001:2::1",
            "2001::1",
            "2002:7f00:1::1",
            "3fff::1",
            "3ffe::1",
            "64:ff9b:1::a00:1",
        ] {
            assert_eq!(
                validate_resolved_ip(ip(address)),
                Err(SkillUrlError::NonPublicIp),
                "{address}"
            );
            assert_eq!(
                validate_public_skill_url(&format!("https://[{address}]/SKILL.md")),
                Err(SkillUrlError::NonPublicIp),
                "{address}"
            );
        }
    }

    #[test]
    fn checks_embedded_ipv4_in_mapped_compatible_and_nat64_addresses() {
        for prefix in ["::ffff:", "::", "64:ff9b::"] {
            for address in [
                "127.0.0.1",
                "10.0.0.1",
                "100.64.0.1",
                "169.254.169.254",
                "192.0.2.1",
                "224.0.0.1",
                "255.255.255.255",
            ] {
                let literal = format!("{prefix}{address}");
                assert_eq!(
                    validate_resolved_ip(ip(&literal)),
                    Err(SkillUrlError::NonPublicIp),
                    "{literal}"
                );
                assert_eq!(
                    validate_public_skill_url(&format!("https://[{literal}]/SKILL.md")),
                    Err(SkillUrlError::NonPublicIp),
                    "{literal}"
                );
            }
            assert_eq!(
                validate_resolved_ip(ip(&format!("{prefix}8.8.8.8"))),
                Ok(())
            );
        }
        for address in [
            "::ffff:7f00:1",
            "::ffff:a00:1",
            "::7f00:1",
            "64:ff9b::7f00:1",
        ] {
            assert_eq!(
                validate_resolved_ip(ip(address)),
                Err(SkillUrlError::NonPublicIp),
                "{address}"
            );
        }
    }

    #[test]
    fn checks_isatap_embedded_ipv4_addresses() {
        for address in [
            "2001:db8::5efe:10.0.0.1",
            "2001:db8::5efe:8.8.8.8",
            "2001:470::200:5efe:169.254.169.254",
            "2001:470::200:5efe:a9fe:a9fe",
            "2001:470::5efe:10.0.0.1",
            "2001:470::200:5efe:127.0.0.1",
            "2001:470::5efe:192.168.1.1",
        ] {
            assert_eq!(
                validate_resolved_ip(ip(address)),
                Err(SkillUrlError::NonPublicIp),
                "{address}"
            );
            assert_eq!(
                validate_public_skill_url(&format!("https://[{address}]/SKILL.md")),
                Err(SkillUrlError::NonPublicIp),
                "{address}"
            );
        }
        for address in [
            "2001:470::200:5efe:8.8.8.8",
            "2001:470::5efe:8.8.8.8",
        ] {
            assert_eq!(validate_resolved_ip(ip(address)), Ok(()), "{address}");
            assert!(
                validate_public_skill_url(&format!("https://[{address}]/SKILL.md")).is_ok(),
                "{address}"
            );
        }
    }

    #[test]
    fn requires_nonempty_entirely_public_dns_answers() {
        assert_eq!(
            validate_resolved_ips(&[]),
            Err(SkillUrlError::NoResolvedAddresses)
        );
        assert_eq!(
            validate_resolved_ips(&[
                ip("8.8.8.8"),
                ip("2606:4700:4700::1111"),
                ip("2001:4860:4860::8888")
            ]),
            Ok(())
        );
        for addresses in [
            vec![ip("8.8.8.8"), ip("10.0.0.1")],
            vec![ip("::1"), ip("8.8.8.8")],
            vec![ip("8.8.8.8"), ip("64:ff9b::127.0.0.1")],
        ] {
            assert_eq!(
                validate_resolved_ips(&addresses),
                Err(SkillUrlError::NonPublicIp)
            );
        }
        assert!(validate_public_skill_url("https://public-name.example/SKILL.md").is_ok());
        assert_eq!(
            validate_resolved_ips(&[ip("192.168.1.1")]),
            Err(SkillUrlError::NonPublicIp)
        );
    }

    #[test]
    fn counts_only_full_input_delivery_as_injected() {
        assert_eq!(
            SkillInjectionAccounting::from_delivery(true),
            SkillInjectionAccounting::Injected
        );
        assert_eq!(
            SkillInjectionAccounting::from_delivery(false),
            SkillInjectionAccounting::OnDemand
        );
    }
}
