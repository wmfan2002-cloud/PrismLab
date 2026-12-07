//! Address checks for remote MCP servers. The server host is resolved once,
//! the answer is checked and exactly that answer is handed to ureq, so a
//! second lookup cannot swap in a private address (DNS rebinding).
//!
//! Mechanism reference: `PublicResolver` in
//! `agent_config/resources/remote_skill.rs`.

use std::{
    fmt, io,
    net::{IpAddr, SocketAddr, ToSocketAddrs},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
};

use prismlab_domain::validate_resolved_ips;
use ureq::{
    Agent,
    config::Config,
    http::Uri,
    unversioned::{
        resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver},
        transport::{DefaultConnector, NextTimeout},
    },
};

use super::McpFailure;

const MAX_DNS_THREADS: usize = 16;

static DNS_LOOKUP_THREADS: AtomicUsize = AtomicUsize::new(0);

/// Host and port to socket addresses; injectable so tests need no network.
type Lookup = Arc<dyn Fn(&str, u16) -> io::Result<Vec<SocketAddr>> + Send + Sync>;

struct DnsThreadPermit;

impl DnsThreadPermit {
    fn try_acquire() -> Option<Self> {
        DNS_LOOKUP_THREADS
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < MAX_DNS_THREADS).then_some(current + 1)
            })
            .ok()
            .map(|_| Self)
    }
}

impl Drop for DnsThreadPermit {
    fn drop(&mut self) {
        DNS_LOOKUP_THREADS.fetch_sub(1, Ordering::Release);
    }
}

/// A DNS name of the server answered with a non-public address while
/// private networks are not allowed for it.
#[derive(Debug)]
struct PrivateAnswer {
    host: String,
}

impl fmt::Display for PrivateAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "工具服务地址 {} 解析到了本机、局域网或非公网地址，已拒绝连接以防 DNS 重绑定。如需连接本机、内网或代理虚拟网段服务，请直接填写 IP 地址或 localhost，或在资源库中为该服务开启“允许访问内网/私有网络”。",
            self.host
        )
    }
}

impl std::error::Error for PrivateAnswer {}

/// The HTTP client for one remote server. Redirects are not followed and
/// the proxy from the environment is kept.
pub(super) fn agent(url: &str, allow_private_network: bool) -> Agent {
    let config = Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .build();
    let resolver = McpResolver::new(url, allow_private_network, system_lookup());
    Agent::with_parts(config, DefaultConnector::default(), resolver)
}

/// The no-proxy HTTP client used by MCP OAuth metadata and token requests.
/// Redirects are not followed and DNS pinning respects the server's own
/// `allow_private_network` setting.
pub(crate) fn no_proxy_agent_with_policy(
    url: &str,
    allow_private_network: bool,
    public_only: bool,
) -> Agent {
    let config = Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .http_status_as_error(false)
        .build();
    let mut resolver = McpResolver::new(url, allow_private_network, system_lookup());
    resolver.public_only = public_only;
    Agent::with_parts(config, DefaultConnector::default(), resolver)
}

pub(crate) fn is_private_answer(error: &ureq::Error) -> bool {
    matches!(
        error,
        ureq::Error::Io(io_error)
            if io_error.get_ref().is_some_and(|inner| inner.is::<PrivateAnswer>())
    )
}

/// What a failed request tells the Agent. A refused DNS answer keeps its
/// own explanation; every other failure stays generic.
pub(super) fn request_failure(error: ureq::Error) -> McpFailure {
    match error {
        ureq::Error::Timeout(_) => McpFailure::Timeout,
        ureq::Error::Io(error)
            if error
                .get_ref()
                .is_some_and(|inner| inner.is::<PrivateAnswer>()) =>
        {
            McpFailure::Unavailable(error.to_string())
        }
        _ => McpFailure::Unavailable("无法连接到工具服务的地址。".into()),
    }
}

fn system_lookup() -> Lookup {
    Arc::new(|host, port| (host, port).to_socket_addrs().map(Iterator::collect))
}

struct Target {
    uri: Uri,
    host: String,
    port: u16,
}

/// Resolves the server host under the private-network policy and pins the
/// connection to the checked answer. Any other host ureq asks for is the
/// environment proxy; it resolves without the policy, so a local proxy such
/// as `127.0.0.1:7890` keeps working.
struct McpResolver {
    target: Option<Target>,
    allow_private_network: bool,
    public_only: bool,
    lookup: Lookup,
}

impl fmt::Debug for McpResolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("McpResolver")
            .field("allow_private_network", &self.allow_private_network)
            .finish_non_exhaustive()
    }
}

impl McpResolver {
    fn new(url: &str, allow_private_network: bool, lookup: Lookup) -> Self {
        let target = url.parse::<Uri>().ok().and_then(|uri| {
            let (host, port) = host_port(&uri)?;
            Some(Target { uri, host, port })
        });
        Self {
            target,
            allow_private_network,
            public_only: false,
            lookup,
        }
    }

    /// An IP literal, `localhost` or `*.localhost` names the intended host
    /// explicitly, so its loopback or private answer is allowed.
    fn checks(&self, host: &str) -> bool {
        self.public_only
            || (!self.allow_private_network
                && host.parse::<IpAddr>().is_err()
                && !is_localhost(host))
    }

    /// The server host's answer, checked unless the host is explicit.
    fn target_answer(
        &self,
        target: &Target,
        timeout: NextTimeout,
    ) -> Result<Vec<SocketAddr>, ureq::Error> {
        let resolved = if let Ok(ip) = target.host.parse::<IpAddr>() {
            vec![SocketAddr::new(ip, target.port)]
        } else {
            self.lookup_bounded(&target.host, target.port, timeout)?
        };
        if resolved.is_empty() {
            return Err(ureq::Error::HostNotFound);
        }
        let ips: Vec<IpAddr> = resolved.iter().map(SocketAddr::ip).collect();
        if self.checks(&target.host) && validate_resolved_ips(&ips).is_err() {
            let refusal = PrivateAnswer {
                host: target.host.clone(),
            };
            return Err(ureq::Error::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                refusal,
            )));
        }
        Ok(resolved)
    }

    fn lookup_bounded(
        &self,
        host: &str,
        port: u16,
        timeout: NextTimeout,
    ) -> Result<Vec<SocketAddr>, ureq::Error> {
        if timeout.after.is_not_happening() {
            return (self.lookup)(host, port).map_err(ureq::Error::Io);
        }
        let permit = DnsThreadPermit::try_acquire().ok_or(ureq::Error::Timeout(timeout.reason))?;
        let (sender, receiver) = mpsc::sync_channel(1);
        let (lookup, host) = (Arc::clone(&self.lookup), host.to_owned());
        thread::Builder::new()
            .name("prismlab-mcp-dns".into())
            .spawn(move || {
                let _permit = permit;
                let _ = sender.send(lookup(&host, port));
            })
            .map_err(|_| ureq::Error::HostNotFound)?;
        match receiver.recv_timeout(*timeout.after) {
            Ok(result) => result.map_err(ureq::Error::Io),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(ureq::Error::Timeout(timeout.reason)),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(ureq::Error::HostNotFound),
        }
    }
}

impl Resolver for McpResolver {
    fn resolve(
        &self,
        uri: &Uri,
        config: &Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let target = self
            .target
            .as_ref()
            .ok_or_else(|| ureq::Error::BadUri("invalid MCP server URL".into()))?;
        let requested = host_port(uri);
        if requested.as_ref().is_some_and(|(host, port)| {
            host.eq_ignore_ascii_case(&target.host) && *port == target.port
        }) {
            return pin(self.target_answer(target, timeout)?, config);
        }
        if config.proxy().is_none() {
            return Err(ureq::Error::BadUri(
                "unexpected host for MCP resolver".into(),
            ));
        }
        // Any other host is the environment proxy. A CONNECT proxy resolves
        // the server host itself, so that connection cannot be pinned; the
        // server host's own answer is checked here before anything is sent.
        let proxy_resolves_target = config
            .proxy()
            .is_some_and(|proxy| !proxy.is_no_proxy(&target.uri) && !proxy.resolve_target());
        if proxy_resolves_target && self.checks(&target.host) {
            self.target_answer(target, timeout)?;
        }
        match requested {
            Some((host, port)) => pin(self.lookup_bounded(&host, port, timeout)?, config),
            None => DefaultResolver::default().resolve(uri, config, timeout),
        }
    }
}

/// Hands ureq exactly the checked answer, so it connects to nothing else.
fn pin(resolved: Vec<SocketAddr>, config: &Config) -> Result<ResolvedSocketAddrs, ureq::Error> {
    let mut addresses = DefaultResolver::default().empty();
    for address in config
        .ip_family()
        .keep_wanted(resolved.into_iter())
        .take(16)
    {
        addresses.push(address);
    }
    if addresses.is_empty() {
        return Err(ureq::Error::HostNotFound);
    }
    Ok(addresses)
}

/// Host without IPv6 brackets, and the port or the scheme's default.
fn host_port(uri: &Uri) -> Option<(String, u16)> {
    let authority = uri.authority()?;
    let host = authority
        .host()
        .trim_start_matches('[')
        .trim_end_matches(']');
    let port = match (authority.port_u16(), uri.scheme_str()) {
        (Some(port), _) => port,
        (None, Some("https")) => 443,
        (None, Some("http")) => 80,
        _ => return None,
    };
    Some((host.to_owned(), port))
}

/// `localhost` and `*.localhost` always name this machine (RFC 6761).
fn is_localhost(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "localhost" || host.ends_with(".localhost")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};
    use ureq::{
        Proxy,
        unversioned::transport::{NextTimeout, time::Duration},
    };

    fn lookup_map(entries: Vec<(&'static str, Vec<SocketAddr>)>) -> Lookup {
        Arc::new(move |host, port| {
            entries
                .iter()
                .find(|(name, _)| *name == host)
                .map(|(_, addrs)| {
                    addrs
                        .iter()
                        .map(|addr| SocketAddr::new(addr.ip(), port))
                        .collect()
                })
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not found"))
        })
    }

    fn timeout() -> NextTimeout {
        NextTimeout {
            after: Duration::NotHappening,
            reason: ureq::Timeout::Global,
        }
    }

    #[test]
    fn public_only_checks_explicit_ips_localhost_and_private_dns() {
        let config = Agent::config_builder().proxy(None).build();
        for url in [
            "https://127.0.0.1/token",
            "https://[::1]/token",
            "https://169.254.169.254/token",
            "https://localhost/token",
            "https://auth.localhost/token",
            "https://internal.example/token",
        ] {
            let host = url
                .parse::<Uri>()
                .unwrap()
                .host()
                .unwrap()
                .trim_matches(['[', ']'])
                .to_owned();
            let lookup: Lookup = Arc::new(move |name, port| {
                assert_eq!(name, host);
                Ok(vec![SocketAddr::from(([10, 1, 2, 3], port))])
            });
            let mut resolver = McpResolver::new(url, true, lookup);
            resolver.public_only = true;
            assert!(is_private_answer(
                &resolver
                    .resolve(&url.parse().unwrap(), &config, timeout())
                    .unwrap_err()
            ));
        }
    }

    #[test]
    fn refuses_dns_name_resolving_to_loopback_or_private_address() {
        let public = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443);
        let loopback = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 443);
        let resolver = McpResolver::new(
            "https://rebind.example/mcp",
            false,
            lookup_map(vec![("rebind.example", vec![public, loopback])]),
        );
        let config = Agent::config_builder().build();
        let error = resolver
            .resolve(
                &"https://rebind.example/mcp".parse().unwrap(),
                &config,
                timeout(),
            )
            .unwrap_err();
        let failure = request_failure(error);
        match failure {
            McpFailure::Unavailable(message) => {
                assert!(message.contains("rebind.example"), "{message}");
                assert!(message.contains("DNS 重绑定"), "{message}");
            }
            other => panic!("unexpected failure: {other:?}"),
        }
    }

    #[test]
    fn allows_ip_literals_and_localhost_and_pins_answer() {
        let called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let called_flag = Arc::clone(&called);
        let literal_resolver = McpResolver::new(
            "http://127.0.0.1:8080/mcp",
            false,
            Arc::new(move |_, _| {
                called_flag.store(true, Ordering::SeqCst);
                Ok(vec![])
            }),
        );
        let config = Agent::config_builder().build();
        let resolved = literal_resolver
            .resolve(
                &"http://127.0.0.1:8080/mcp".parse().unwrap(),
                &config,
                timeout(),
            )
            .unwrap();
        assert_eq!(
            &*resolved,
            &[SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080)]
        );
        assert!(!called.load(Ordering::SeqCst));

        let v6_resolver = McpResolver::new("http://[::1]:9090/mcp", false, lookup_map(vec![]));
        let v6_resolved = v6_resolver
            .resolve(
                &"http://[::1]:9090/mcp".parse().unwrap(),
                &config,
                timeout(),
            )
            .unwrap();
        assert_eq!(
            &*v6_resolved,
            &[SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 9090)]
        );

        for host in ["localhost", "tool.localhost"] {
            let url = format!("http://{host}:7000/mcp");
            let resolver = McpResolver::new(
                &url,
                false,
                lookup_map(vec![(
                    host,
                    vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7000)],
                )]),
            );
            let addrs = resolver
                .resolve(&url.parse().unwrap(), &config, timeout())
                .unwrap();
            assert_eq!(
                &*addrs,
                &[SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7000)]
            );
        }
    }

    #[test]
    fn allow_private_network_permits_private_dns_and_pins_exact_ips() {
        let lan = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)), 443);
        let resolver = McpResolver::new(
            "https://mcp.internal/mcp",
            true,
            lookup_map(vec![("mcp.internal", vec![lan])]),
        );
        let config = Agent::config_builder().build();
        let addrs = resolver
            .resolve(
                &"https://mcp.internal/mcp".parse().unwrap(),
                &config,
                timeout(),
            )
            .unwrap();
        assert_eq!(&*addrs, &[lan]);

        let public = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443);
        let public_resolver = McpResolver::new(
            "https://mcp.example/mcp",
            false,
            lookup_map(vec![("mcp.example", vec![public])]),
        );
        let public_addrs = public_resolver
            .resolve(
                &"https://mcp.example/mcp".parse().unwrap(),
                &config,
                timeout(),
            )
            .unwrap();
        assert_eq!(&*public_addrs, &[public]);
    }

    #[test]
    fn proxy_host_resolves_without_policy_while_target_is_prechecked() {
        let public = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443);
        let local_proxy = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7890);
        let proxy = Proxy::new("http://proxy.local:7890").unwrap();
        let config = Agent::config_builder().proxy(Some(proxy)).build();

        let allowed = McpResolver::new(
            "https://public.example/mcp",
            false,
            lookup_map(vec![
                ("public.example", vec![public]),
                ("proxy.local", vec![local_proxy]),
            ]),
        );
        let proxy_addrs = allowed
            .resolve(
                &"http://proxy.local:7890".parse().unwrap(),
                &config,
                timeout(),
            )
            .unwrap();
        assert_eq!(&*proxy_addrs, &[local_proxy]);

        let blocked = McpResolver::new(
            "https://rebind.example/mcp",
            false,
            lookup_map(vec![
                (
                    "rebind.example",
                    vec![SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)), 443)],
                ),
                ("proxy.local", vec![local_proxy]),
            ]),
        );
        let error = blocked
            .resolve(
                &"http://proxy.local:7890".parse().unwrap(),
                &config,
                timeout(),
            )
            .unwrap_err();
        assert!(
            matches!(request_failure(error), McpFailure::Unavailable(msg) if msg.contains("rebind.example"))
        );
    }

    #[test]
    fn clash_fake_ip_and_private_ranges_require_explicit_opt_in() {
        let config = Agent::config_builder().build();
        let non_public_cases: [(&'static str, &'static str, SocketAddr); 6] = [
            (
                "https://fakeip-start.example/mcp",
                "fakeip-start.example",
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1)), 443),
            ),
            (
                "https://fakeip-end.example/mcp",
                "fakeip-end.example",
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 19, 255, 254)), 443),
            ),
            (
                "https://lan10.internal/mcp",
                "lan10.internal",
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)), 443),
            ),
            (
                "https://lan172.internal/mcp",
                "lan172.internal",
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(172, 16, 0, 10)), 443),
            ),
            (
                "https://lan192.internal/mcp",
                "lan192.internal",
                SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20)), 443),
            ),
            (
                "https://ula.internal/mcp",
                "ula.internal",
                SocketAddr::new(IpAddr::V6("fd00::1".parse::<Ipv6Addr>().unwrap()), 443),
            ),
        ];

        for (url, host, addr) in non_public_cases {
            let uri: Uri = url.parse().unwrap();
            let denied = McpResolver::new(url, false, lookup_map(vec![(host, vec![addr])]));
            let error = denied.resolve(&uri, &config, timeout()).unwrap_err();
            assert!(
                is_private_answer(&error),
                "expected private answer error for {url}"
            );
            assert!(matches!(
                request_failure(error),
                McpFailure::Unavailable(message) if message.contains(host) && message.contains("DNS 重绑定")
            ));

            let allowed = McpResolver::new(url, true, lookup_map(vec![(host, vec![addr])]));
            let resolved = allowed.resolve(&uri, &config, timeout()).unwrap();
            assert_eq!(&*resolved, &[addr], "expected pinned address for {url}");
        }
    }

    #[test]
    fn proxy_precheck_blocks_fake_ip_by_default_and_allows_with_opt_in() {
        let fake_ip = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 18, 0, 1)), 443);
        let local_proxy = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 7890);
        let proxy = Proxy::new("http://proxy.local:7890").unwrap();
        let config = Agent::config_builder().proxy(Some(proxy)).build();

        let blocked = McpResolver::new(
            "https://mcp.example/mcp",
            false,
            lookup_map(vec![
                ("mcp.example", vec![fake_ip]),
                ("proxy.local", vec![local_proxy]),
            ]),
        );
        let error = blocked
            .resolve(
                &"http://proxy.local:7890".parse().unwrap(),
                &config,
                timeout(),
            )
            .unwrap_err();
        assert!(is_private_answer(&error));

        let allowed = McpResolver::new(
            "https://mcp.example/mcp",
            true,
            lookup_map(vec![
                ("mcp.example", vec![fake_ip]),
                ("proxy.local", vec![local_proxy]),
            ]),
        );
        let proxy_addrs = allowed
            .resolve(
                &"http://proxy.local:7890".parse().unwrap(),
                &config,
                timeout(),
            )
            .unwrap();
        assert_eq!(&*proxy_addrs, &[local_proxy]);
    }

    #[test]
    fn unproxied_resolver_refuses_foreign_host() {
        let public = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443);
        let resolver = McpResolver::new(
            "https://mcp.example/mcp",
            false,
            lookup_map(vec![("other.example", vec![public])]),
        );
        let config = Agent::config_builder().proxy(None).build();
        let error = resolver
            .resolve(
                &"https://other.example/mcp".parse().unwrap(),
                &config,
                timeout(),
            )
            .unwrap_err();
        assert!(matches!(error, ureq::Error::BadUri(_)));
    }
}
