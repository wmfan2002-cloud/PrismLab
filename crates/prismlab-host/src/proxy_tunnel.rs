//! TLS CONNECT transport for the browser's policy-checked upstream proxy.
//! The destination is already a checked IP; certificate verification applies
//! to the configured HTTPS proxy hostname using ureq's existing trust store.
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use ureq::{
    Agent,
    http::Uri,
    unversioned::{
        resolver::{DefaultResolver, Resolver},
        transport::{
            ConnectionDetails, Connector, NextTimeout, RustlsConnector, TcpConnector, Transport,
            TransportAdapter, time,
        },
    },
};

pub struct HttpsProxyTunnel {
    transport: TransportAdapter,
}

impl std::fmt::Debug for HttpsProxyTunnel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpsProxyTunnel").finish_non_exhaustive()
    }
}

fn timeout(after: Duration) -> NextTimeout {
    NextTimeout {
        after: time::Duration::Exact(after),
        reason: ureq::Timeout::Global,
    }
}

fn elapsed_read(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    ) || error
        .get_ref()
        .and_then(|source| source.downcast_ref::<ureq::Error>())
        .is_some_and(|source| matches!(source, ureq::Error::Timeout(_)))
}

impl HttpsProxyTunnel {
    pub fn connect(
        proxy_origin: &str,
        proxy_addresses: &[SocketAddr],
        target: SocketAddr,
        authorization: Option<&str>,
        limit: Duration,
    ) -> io::Result<Self> {
        Self::connect_with_roots(
            proxy_origin,
            proxy_addresses,
            target,
            authorization,
            limit,
            ureq::tls::RootCerts::WebPki,
        )
    }

    fn connect_with_roots(
        proxy_origin: &str,
        proxy_addresses: &[SocketAddr],
        target: SocketAddr,
        authorization: Option<&str>,
        limit: Duration,
        roots: ureq::tls::RootCerts,
    ) -> io::Result<Self> {
        let uri: Uri = proxy_origin
            .parse()
            .map_err(|_| io::Error::other("invalid HTTPS proxy origin"))?;
        if uri.scheme_str() != Some("https") || uri.authority().is_none() {
            return Err(io::Error::other("HTTPS proxy origin required"));
        }
        let config = Agent::config_builder()
            .proxy(None)
            .tls_config(ureq::tls::TlsConfig::builder().root_certs(roots).build())
            .build();
        let resolver = DefaultResolver::default();
        let mut addrs = resolver.empty();
        for address in proxy_addresses.iter().take(16) {
            addrs.push(*address);
        }
        if addrs.is_empty() {
            return Err(io::Error::other("HTTPS proxy has no resolved addresses"));
        }
        let details = ConnectionDetails {
            uri: &uri,
            addrs,
            config: &config,
            request_level: false,
            resolver: &resolver,
            now: time::Instant::now(),
            timeout: timeout(limit),
            run_connector: Arc::new(|_| {
                Err(ureq::Error::Io(io::Error::other(
                    "nested proxy connector is not used",
                )))
            }),
        };
        let connector = ().chain(TcpConnector::default()).chain(RustlsConnector::default());
        let transport = connector
            .connect(&details, None)
            .map_err(|_| io::Error::other("HTTPS proxy TLS connection failed"))?
            .ok_or_else(|| io::Error::other("HTTPS proxy transport unavailable"))?;
        let mut transport = TransportAdapter::new(transport.boxed());
        transport.set_timeout(timeout(limit));
        write!(transport, "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n")?;
        if let Some(authorization) = authorization {
            if authorization.bytes().any(|byte| byte.is_ascii_control()) {
                return Err(io::Error::other("invalid proxy authorization"));
            }
            write!(transport, "Proxy-Authorization: {authorization}\r\n")?;
        }
        transport.write_all(b"\r\n")?;
        let mut response = Vec::new();
        while !response.ends_with(b"\r\n\r\n") {
            if response.len() >= 32 * 1024 {
                return Err(io::Error::other("HTTPS proxy response too large"));
            }
            let mut byte = [0];
            transport.read_exact(&mut byte)?;
            response.push(byte[0]);
        }
        if std::str::from_utf8(&response)
            .ok()
            .and_then(|text| text.lines().next())
            .is_none_or(|line| line.split_whitespace().nth(1) != Some("200"))
        {
            return Err(io::Error::other("HTTPS proxy refused CONNECT"));
        }
        Ok(Self { transport })
    }

    /// A single bounded blocking worker owns both halves of the TLS state.
    /// Cancellation and peer closure close the tunnel without a direct retry.
    pub fn relay(mut self, mut peer: TcpStream, stop: Arc<AtomicBool>) -> io::Result<()> {
        peer.set_read_timeout(Some(Duration::from_millis(10)))?;
        peer.set_write_timeout(Some(Duration::from_secs(15)))?;
        let mut buffer = [0; 32 * 1024];
        let mut last_progress = Instant::now();
        while !stop.load(Ordering::Acquire) && last_progress.elapsed() < Duration::from_secs(300) {
            match peer.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    self.transport.set_timeout(timeout(Duration::from_secs(15)));
                    self.transport.write_all(&buffer[..count])?;
                    last_progress = Instant::now();
                }
                Err(error) if elapsed_read(&error) => {}
                Err(error) => return Err(error),
            }
            self.transport
                .set_timeout(timeout(Duration::from_millis(10)));
            match self.transport.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    peer.write_all(&buffer[..count])?;
                    last_progress = Instant::now();
                }
                Err(error) if elapsed_read(&error) => {}
                Err(error) => return Err(error),
            }
        }
        let _ = peer.shutdown(std::net::Shutdown::Both);
        Ok(())
    }
}

impl Read for HttpsProxyTunnel {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.transport.read(buf)
    }
}
impl Write for HttpsProxyTunnel {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.transport.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.transport.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    const CA_CERT: &[u8] = include_bytes!("../tests/agent_config_checks/proxy-ca-cert.der");
    const LEAF_CERT: &[u8] = include_bytes!("../tests/agent_config_checks/proxy-leaf-cert.der");
    const LEAF_KEY: &[u8] = include_bytes!("../tests/agent_config_checks/proxy-leaf-key.der");

    fn tls_proxy(accept: bool) -> (SocketAddr, std::thread::JoinHandle<()>) {
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(LEAF_CERT.to_vec())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(LEAF_KEY.to_vec())),
        )
        .unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            socket
                .set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let connection = rustls::ServerConnection::new(Arc::new(config)).unwrap();
            let mut stream = rustls::StreamOwned::new(connection, socket);
            if !accept {
                assert!(stream.conn.complete_io(&mut stream.sock).is_err());
                return;
            }
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with("CONNECT 93.184.216.34:443 HTTP/1.1\r\n"));
            assert!(request.contains("Proxy-Authorization: Basic dGVzdDp0ZXN0\r\n"));
            stream
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .unwrap();
            let mut ping = [0; 4];
            stream.read_exact(&mut ping).unwrap();
            assert_eq!(&ping, b"ping");
            stream.write_all(b"pong").unwrap();
            stream.flush().unwrap();
        });
        (address, worker)
    }

    #[test]
    fn trusted_https_proxy_tunnels_checked_ip_and_preserves_proxy_authentication() {
        let (address, server) = tls_proxy(true);
        let roots =
            ureq::tls::RootCerts::new_with_certs(&[ureq::tls::Certificate::from_der(CA_CERT)]);
        let mut tunnel = HttpsProxyTunnel::connect_with_roots(
            &format!("https://localhost:{}", address.port()),
            &[address],
            "93.184.216.34:443".parse().unwrap(),
            Some("Basic dGVzdDp0ZXN0"),
            Duration::from_secs(3),
            roots,
        )
        .unwrap();
        tunnel.write_all(b"ping").unwrap();
        let mut pong = [0; 4];
        tunnel.read_exact(&mut pong).unwrap();
        assert_eq!(&pong, b"pong");
        server.join().unwrap();
    }

    #[test]
    fn https_proxy_untrusted_certificate_is_rejected_without_direct_fallback() {
        let (address, server) = tls_proxy(false);
        assert!(
            HttpsProxyTunnel::connect(
                &format!("https://localhost:{}", address.port()),
                &[address],
                "93.184.216.34:443".parse().unwrap(),
                None,
                Duration::from_secs(3)
            )
            .is_err()
        );
        server.join().unwrap();
    }
}
