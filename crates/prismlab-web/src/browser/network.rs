//! Browser-only connection broker. DNS is checked once and the checked socket
//! address is used for the connection, including redirects and subresources.
use super::policy::{NetworkPolicy, ParsedOrigin, validate_navigation_url};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

const LIMIT: Duration = Duration::from_secs(15);

struct CheckedConnection {
    stream: TcpStream,
    stop: Option<Arc<AtomicBool>>,
}
impl Drop for CheckedConnection {
    fn drop(&mut self) {
        if let Some(stop) = &self.stop {
            stop.store(true, Ordering::Release);
        }
    }
}
impl std::ops::Deref for CheckedConnection {
    type Target = TcpStream;
    fn deref(&self) -> &TcpStream {
        &self.stream
    }
}
impl std::ops::DerefMut for CheckedConnection {
    fn deref_mut(&mut self) -> &mut TcpStream {
        &mut self.stream
    }
}

enum RequestBody {
    Tunnel,
    Upgrade,
    Fixed(u64),
    Chunked,
}

async fn copy_body(
    source: &mut TcpStream,
    target: &mut TcpStream,
    body: RequestBody,
) -> io::Result<()> {
    async fn exactly(source: &mut TcpStream, target: &mut TcpStream, count: u64) -> io::Result<()> {
        let copied = tokio::io::copy(&mut source.take(count), target).await?;
        if copied != count {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "incomplete browser request body",
            ));
        }
        Ok(())
    }
    async fn line(source: &mut TcpStream) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n") {
            if bytes.len() >= 8192 {
                return Err(denied("chunk line too large"));
            }
            bytes.push(source.read_u8().await?);
        }
        Ok(bytes)
    }
    match body {
        RequestBody::Fixed(count) => exactly(source, target, count).await,
        RequestBody::Chunked => loop {
            let bytes = line(source).await?;
            let text = std::str::from_utf8(&bytes).map_err(|_| denied("invalid chunk size"))?;
            let digits = text.trim_end().split(';').next().unwrap_or_default();
            let count =
                u64::from_str_radix(digits, 16).map_err(|_| denied("invalid chunk size"))?;
            target.write_all(&bytes).await?;
            if count == 0 {
                let mut total = 0;
                loop {
                    let trailer = line(source).await?;
                    total += trailer.len();
                    if total > 32 * 1024 {
                        return Err(denied("chunk trailers too large"));
                    }
                    target.write_all(&trailer).await?;
                    if trailer == b"\r\n" {
                        return Ok(());
                    }
                }
            }
            exactly(source, target, count).await?;
            let mut end = [0; 2];
            source.read_exact(&mut end).await?;
            if end != *b"\r\n" {
                return Err(denied("invalid chunk ending"));
            }
            target.write_all(&end).await?;
        },
        RequestBody::Tunnel | RequestBody::Upgrade => unreachable!(),
    }
}

pub(crate) struct NetworkBroker {
    port: u16,
    task: JoinHandle<()>,
}

impl Drop for NetworkBroker {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl NetworkBroker {
    pub(crate) async fn start(policy: Arc<NetworkPolicy>) -> io::Result<Self> {
        let upstream = upstream_proxy()?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let task = tokio::spawn(async move {
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((stream, peer)) = accepted else { break; };
                        if !peer.ip().is_loopback() || connections.len() >= 128 { continue; }
                        let policy = policy.clone(); let upstream = upstream.clone();
                        connections.spawn(async move { let _ = serve(stream, &policy, upstream.as_ref()).await; });
                    }
                    _ = connections.join_next(), if !connections.is_empty() => {}
                }
            }
        });
        Ok(Self { port, task })
    }
    pub(crate) fn port(&self) -> u16 {
        self.port
    }
}

fn denied(reason: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, reason.into())
}

async fn header(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        if bytes.len() >= 32 * 1024 {
            return Err(denied("proxy header is too large"));
        }
        bytes.push(stream.read_u8().await?);
    }
    Ok(bytes)
}

async fn serve(
    mut source: TcpStream,
    policy: &NetworkPolicy,
    upstream: Option<&Upstream>,
) -> io::Result<()> {
    let result = timeout(LIMIT, prepare(&mut source, policy, upstream)).await;
    let (mut target, body) = match result {
        Ok(Ok(value)) => value,
        _ => {
            let _ = source
                .write_all(
                    b"HTTP/1.1 403 Forbidden\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                )
                .await;
            return Err(denied("browser network policy denied connection"));
        }
    };
    if matches!(body, RequestBody::Tunnel) {
        source
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        tokio::io::copy_bidirectional(&mut source, &mut target.stream).await?;
    } else if matches!(body, RequestBody::Upgrade) {
        let response = header(&mut target.stream).await?;
        let switching = std::str::from_utf8(&response)
            .ok()
            .and_then(|value| value.lines().next())
            .is_some_and(|line| line.split_whitespace().nth(1) == Some("101"));
        source.write_all(&response).await?;
        if switching {
            tokio::io::copy_bidirectional(&mut source, &mut target.stream).await?;
        } else {
            tokio::io::copy(&mut target.stream, &mut source).await?;
        }
    } else {
        copy_body(&mut source, &mut target.stream, body).await?;
        // Forward one parsed request only. Any pipelined bytes stay on the
        // client socket, so they cannot name a second unchecked authority.
        tokio::io::copy(&mut target.stream, &mut source).await?;
        drop(target);
        // RFC 7230 §6.6 graceful teardown: send FIN and briefly discard unread
        // pipelined bytes so Windows Winsock does not emit TCP RST before the
        // client finishes reading the response.
        let _ = source.shutdown().await;
        let mut discard = [0u8; 4096];
        let deadline = tokio::time::Instant::now() + Duration::from_millis(250);
        while let Ok(Ok(read)) = tokio::time::timeout_at(deadline, source.read(&mut discard)).await
        {
            if read == 0 {
                break;
            }
        }
    }
    Ok(())
}

async fn prepare(
    source: &mut TcpStream,
    policy: &NetworkPolicy,
    upstream: Option<&Upstream>,
) -> io::Result<(CheckedConnection, RequestBody)> {
    let bytes = header(source).await?;
    let request = std::str::from_utf8(&bytes).map_err(|_| denied("invalid proxy request"))?;
    let mut lines = request.split("\r\n");
    let line = lines.next().ok_or_else(|| denied("missing request"))?;
    let fields = line.split_whitespace().collect::<Vec<_>>();
    if fields.len() != 3 || fields[2] != "HTTP/1.1" {
        return Err(denied("invalid proxy request line"));
    }
    let tunnel = fields[0] == "CONNECT";
    let url = if tunnel {
        format!("https://{}/", fields[1])
    } else {
        fields[1].to_owned()
    };
    let validated = validate_navigation_url(&url).map_err(|error| denied(error.to_string()))?;
    let origin = validated
        .origin
        .ok_or_else(|| denied("non-network proxy request"))?;
    if !tunnel && origin.scheme != "http" {
        return Err(denied("HTTPS requires CONNECT"));
    }
    policy.check_origin(&origin).map_err(denied)?;
    let host = origin.host.trim_matches(['[', ']']);
    let addresses = if let Ok(ip) = host.parse::<IpAddr>() {
        vec![SocketAddr::new(ip, origin.port)]
    } else {
        tokio::net::lookup_host((host, origin.port))
            .await?
            .collect::<Vec<_>>()
    };
    policy
        .check_addresses(&origin, &addresses)
        .map_err(denied)?;
    let mut body = RequestBody::Tunnel;
    let mut target = connect_checked(&addresses, upstream).await?;
    if !tunnel {
        let after_origin = url
            .split_once("://")
            .ok_or_else(|| denied("missing origin"))?
            .1;
        let offset = after_origin.find(['/', '?', '#']);
        let path = offset.map_or("/".to_owned(), |offset| {
            let tail = after_origin[offset..].split('#').next().unwrap_or("/");
            if tail.starts_with('?') {
                format!("/{tail}")
            } else {
                tail.to_owned()
            }
        });
        let mut outgoing = format!("{} {} HTTP/1.1\r\n", fields[0], path);
        let mut length = None;
        let mut chunked = false;
        let mut expect_continue = false;
        let mut websocket = false;
        for line in lines.filter(|line| !line.is_empty()) {
            let (name, value) = line
                .split_once(':')
                .ok_or_else(|| denied("invalid proxy header"))?;
            if name.eq_ignore_ascii_case("content-length") {
                if length.is_some() {
                    return Err(denied("duplicate content length"));
                }
                length = Some(
                    value
                        .trim()
                        .parse::<u64>()
                        .map_err(|_| denied("invalid content length"))?,
                );
            }
            if name.eq_ignore_ascii_case("transfer-encoding") {
                if chunked || !value.trim().eq_ignore_ascii_case("chunked") {
                    return Err(denied("unsupported transfer encoding"));
                }
                chunked = true;
            }
            if name.eq_ignore_ascii_case("expect") {
                expect_continue = value.trim().eq_ignore_ascii_case("100-continue");
                continue;
            }
            if name.eq_ignore_ascii_case("upgrade") {
                if !value.trim().eq_ignore_ascii_case("websocket") {
                    return Err(denied("unsupported HTTP upgrade"));
                }
                websocket = true;
            }
            if name.eq_ignore_ascii_case("host") {
                continue;
            }
            if name.eq_ignore_ascii_case("proxy-authorization")
                || name.eq_ignore_ascii_case("proxy-connection")
                || name.eq_ignore_ascii_case("connection")
            {
                continue;
            }
            outgoing.push_str(line);
            outgoing.push_str("\r\n");
        }
        if chunked && length.is_some() {
            return Err(denied("ambiguous body framing"));
        }
        if websocket && (fields[0] != "GET" || chunked || length.is_some_and(|length| length != 0))
        {
            return Err(denied("invalid WebSocket upgrade body"));
        }
        body = if websocket {
            RequestBody::Upgrade
        } else if chunked {
            RequestBody::Chunked
        } else {
            RequestBody::Fixed(length.unwrap_or(0))
        };
        outgoing.push_str(&format!(
            "Host: {}:{}\r\nConnection: {}\r\n\r\n",
            origin.host,
            origin.port,
            if websocket { "Upgrade" } else { "close" }
        ));
        target.write_all(outgoing.as_bytes()).await?;
        if expect_continue {
            source.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await?;
        }
    }
    Ok((target, body))
}

#[derive(Clone)]
struct Upstream {
    scheme: String,
    origin: ParsedOrigin,
    credentials: Option<(String, String)>,
}

fn upstream_proxy() -> io::Result<Option<Upstream>> {
    let Some(raw) = std::env::var("ALL_PROXY")
        .ok()
        .or_else(|| std::env::var("all_proxy").ok())
        .filter(|value| !value.trim().is_empty())
    else {
        return Ok(None);
    };
    parse_upstream(&raw).map(Some)
}

fn parse_upstream(raw: &str) -> io::Result<Upstream> {
    let (scheme, address) = raw
        .trim()
        .trim_end_matches('/')
        .split_once("://")
        .ok_or_else(|| denied("configured browser proxy URL is invalid"))?;
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(
        scheme.as_str(),
        "http" | "https" | "socks5" | "socks5h" | "socks4" | "socks4a"
    ) {
        return Err(denied(
            "browser policy broker supports HTTP and SOCKS proxies; the configured proxy was not bypassed",
        ));
    }
    let (credentials, address) = match address.rsplit_once('@') {
        Some((credentials, address)) => {
            let (user, password) = credentials.split_once(':').unwrap_or((credentials, ""));
            let decode = |value: &str| {
                percent_encoding::percent_decode_str(value)
                    .decode_utf8()
                    .map(|value| value.into_owned())
                    .map_err(|_| denied("invalid proxy credentials"))
            };
            let (user, password) = (decode(user)?, decode(password)?);
            if user.chars().chain(password.chars()).any(char::is_control) {
                return Err(denied("invalid proxy credentials"));
            }
            (Some((user, password)), address)
        }
        None => (None, address),
    };
    let origin = validate_navigation_url(&format!(
        "{}://{address}",
        if scheme == "https" { "https" } else { "http" }
    ))
    .map_err(|error| denied(error.to_string()))?
    .origin
    .ok_or_else(|| denied("invalid proxy origin"))?;
    Ok(Upstream {
        scheme,
        origin,
        credentials,
    })
}

async fn connect_checked(
    addresses: &[SocketAddr],
    upstream: Option<&Upstream>,
) -> io::Result<CheckedConnection> {
    let mut last = denied("no permitted target address");
    for address in addresses {
        let result = match upstream {
            None => TcpStream::connect(*address)
                .await
                .map(|stream| CheckedConnection { stream, stop: None }),
            Some(proxy) => connect_proxy(proxy, *address).await,
        };
        match result {
            Ok(stream) => return Ok(stream),
            Err(error) => last = error,
        }
    }
    Err(last)
}

async fn connect_proxy(proxy: &Upstream, target: SocketAddr) -> io::Result<CheckedConnection> {
    let authorization = proxy
        .credentials
        .as_ref()
        .map(|(user, password)| format!("Basic {}", BASE64.encode(format!("{user}:{password}"))));
    if proxy.scheme == "https" {
        let addresses = tokio::net::lookup_host((
            proxy.origin.host.trim_matches(['[', ']']),
            proxy.origin.port,
        ))
        .await?
        .collect::<Vec<_>>();
        let origin = proxy.origin.to_string();
        let tunnel = tokio::task::spawn_blocking(move || {
            prismlab_host::proxy_tunnel::HttpsProxyTunnel::connect(
                &origin,
                &addresses,
                target,
                authorization.as_deref(),
                LIMIT,
            )
        })
        .await
        .map_err(|_| io::Error::other("HTTPS proxy connector stopped"))??;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let stream = TcpStream::connect(listener.local_addr()?).await?;
        let expected_peer = stream.local_addr()?;
        let peer = loop {
            let (peer, address) = listener.accept().await?;
            if address == expected_peer {
                break peer;
            }
        };
        let peer = peer.into_std()?;
        peer.set_nonblocking(false)?;
        let stop = Arc::new(AtomicBool::new(false));
        let relay_stop = stop.clone();
        tokio::task::spawn_blocking(move || {
            let _ = tunnel.relay(peer, relay_stop);
        });
        return Ok(CheckedConnection {
            stream,
            stop: Some(stop),
        });
    }
    let mut stream = TcpStream::connect((
        proxy.origin.host.trim_matches(['[', ']']),
        proxy.origin.port,
    ))
    .await?;
    match proxy.scheme.as_str() {
        "http" => {
            stream
                .write_all(
                    format!(
                        "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n{}\r\n",
                        authorization.map_or(String::new(), |value| format!(
                            "Proxy-Authorization: {value}\r\n"
                        ))
                    )
                    .as_bytes(),
                )
                .await?;
            let response = header(&mut stream).await?;
            if std::str::from_utf8(&response)
                .ok()
                .and_then(|value| value.lines().next())
                .is_none_or(|line| line.split_whitespace().nth(1) != Some("200"))
            {
                return Err(denied("upstream proxy refused connection"));
            }
        }
        "socks5" | "socks5h" => {
            stream
                .write_all(if proxy.credentials.is_some() {
                    &[5, 2, 0, 2]
                } else {
                    &[5, 1, 0]
                })
                .await?;
            let mut response = [0; 2];
            stream.read_exact(&mut response).await?;
            if response == [5, 2]
                && let Some((user, password)) = &proxy.credentials
            {
                if user.len() > 255 || password.len() > 255 {
                    return Err(denied("SOCKS credentials too long"));
                }
                let mut auth = vec![1, user.len() as u8];
                auth.extend(user.as_bytes());
                auth.push(password.len() as u8);
                auth.extend(password.as_bytes());
                stream.write_all(&auth).await?;
                stream.read_exact(&mut response).await?;
                if response != [1, 0] {
                    return Err(denied("SOCKS authentication failed"));
                }
            } else if response != [5, 0] {
                return Err(denied("SOCKS proxy requires unsupported authentication"));
            }
            let mut request = vec![5, 1, 0];
            match target.ip() {
                IpAddr::V4(ip) => {
                    request.push(1);
                    request.extend(ip.octets());
                }
                IpAddr::V6(ip) => {
                    request.push(4);
                    request.extend(ip.octets());
                }
            }
            request.extend(target.port().to_be_bytes());
            stream.write_all(&request).await?;
            let mut response = [0; 4];
            stream.read_exact(&mut response).await?;
            if response[..3] != [5, 0, 0] {
                return Err(denied("SOCKS proxy refused connection"));
            }
            let count = match response[3] {
                1 => 4,
                4 => 16,
                3 => usize::from(stream.read_u8().await?),
                _ => return Err(denied("invalid SOCKS response")),
            };
            let mut rest = vec![0; count + 2];
            stream.read_exact(&mut rest).await?;
        }
        "socks4" | "socks4a" => {
            let IpAddr::V4(ip) = target.ip() else {
                return Err(denied("SOCKS4 requires an IPv4 destination"));
            };
            let mut request = vec![4, 1];
            request.extend(target.port().to_be_bytes());
            request.extend(ip.octets());
            if let Some((user, _)) = &proxy.credentials {
                request.extend(user.as_bytes());
            }
            request.push(0);
            stream.write_all(&request).await?;
            let mut response = [0; 8];
            stream.read_exact(&mut response).await?;
            if response[1] != 90 {
                return Err(denied("SOCKS4 proxy refused connection"));
            }
        }
        _ => return Err(denied("unsupported configured proxy")),
    }
    Ok(CheckedConnection { stream, stop: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn https_proxy_and_percent_encoded_credentials_are_preserved() {
        let encoded = ["pa", "%3A", "ss"].concat();
        let proxy = parse_upstream(&format!("https://user:{encoded}@proxy.example:8443")).unwrap();
        assert_eq!(proxy.scheme, "https");
        assert_eq!(proxy.origin.port, 8443);
        assert_eq!(proxy.credentials, Some(("user".into(), "pa:ss".into())));
        let default = parse_upstream("https://proxy.example").unwrap();
        assert_eq!(default.origin.port, 443);
    }

    #[tokio::test]
    async fn refused_private_subresource_never_opens_a_target_socket() {
        let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = target.local_addr().unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let worker =
            tokio::spawn(async move { serve(server, &NetworkPolicy::default(), None).await });
        client
            .write_all(
                format!("GET http://{address}/metadata HTTP/1.1\r\nHost: {address}\r\n\r\n")
                    .as_bytes(),
            )
            .await
            .unwrap();
        let response = header(&mut client).await.unwrap();
        assert!(response.starts_with(b"HTTP/1.1 403"));
        assert!(
            timeout(Duration::from_millis(50), target.accept())
                .await
                .is_err()
        );
        assert!(worker.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn exact_allowed_origin_connects_to_checked_socket_and_closes_http_connection() {
        let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let address = target.local_addr().unwrap();
        let policy = NetworkPolicy::default();
        policy
            .set_private_origins(&[format!("http://{address}")])
            .unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (server, _) = listener.accept().await.unwrap();
        let worker = tokio::spawn(async move { serve(server, &policy, None).await });
        client.write_all(format!("GET http://{address}/ok HTTP/1.1\r\nHost: {address}\r\nProxy-Connection: keep-alive\r\n\r\n").as_bytes()).await.unwrap();
        client
            .write_all(
                b"GET http://169.254.169.254/latest HTTP/1.1\r\nHost: 169.254.169.254\r\n\r\n",
            )
            .await
            .unwrap();
        let (mut connection, _) = timeout(Duration::from_secs(2), target.accept())
            .await
            .unwrap()
            .unwrap();
        let forwarded = String::from_utf8(header(&mut connection).await.unwrap()).unwrap();
        assert!(forwarded.starts_with("GET /ok HTTP/1.1\r\n"));
        assert!(forwarded.contains("Connection: close\r\n"));
        assert!(!forwarded.contains("Proxy-Connection"));
        let mut next = [0; 1];
        assert!(
            timeout(Duration::from_millis(50), connection.read(&mut next))
                .await
                .is_err(),
            "a second pipelined request reached the first target"
        );
        connection
            .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        drop(connection);
        assert!(
            header(&mut client)
                .await
                .unwrap()
                .starts_with(b"HTTP/1.1 204")
        );
        drop(client);
        worker.await.unwrap().unwrap();
    }
}
