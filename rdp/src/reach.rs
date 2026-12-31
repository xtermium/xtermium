//! How the helper gets to a server and signs in to a domain: straight or through an RD Gateway's
//! tunnel (`Wire`), and the requests Kerberos makes to a domain controller on the way (`Kdc`).

use ironrdp_connector::sspi::generator::NetworkRequest;
use ironrdp_connector::sspi::network_client::NetworkProtocol;
use ironrdp_connector::{ConnectorResult, custom_err, general_err};
use ironrdp_tls_gateway::CertificateValidation;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpStream, UdpSocket};

/// The bytes between the helper and the server, before TLS: a TCP connection, or the tunnel an
/// RD Gateway (MS-TSGU, over HTTPS) carries them in.
pub enum Wire {
    Tcp(TcpStream),
    Gateway(Box<ironrdp_mstsgu::GwClient>),
}

impl AsyncRead for Wire {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Wire::Tcp(s) => Pin::new(s).poll_read(cx, buf),
            Wire::Gateway(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Wire {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Wire::Tcp(s) => Pin::new(s).poll_write(cx, buf),
            Wire::Gateway(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Wire::Tcp(s) => Pin::new(s).poll_flush(cx),
            Wire::Gateway(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Wire::Tcp(s) => Pin::new(s).poll_shutdown(cx),
            Wire::Gateway(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

/// TLS with the desktop. Its certificate is usually self-signed, so any is taken here and the person
/// decides by its key (`connect`); the handshake's signature is still checked, or the certificate
/// would say nothing about who has the other end.
pub async fn tls<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    host: &str,
) -> std::io::Result<(ironrdp_tls::TlsStream<S>, x509_cert::Certificate)> {
    // Not `upgrade`: that one checks neither the certificate nor the signature.
    ironrdp_tls::upgrade_with_certificate_validation_callback(stream, host, std::sync::Arc::new(|_, _, _| true)).await
}

/// A certificate this computer doesn't trust: the key in it, and why not.
pub struct Doubt {
    pub key: Vec<u8>,
    pub why: String,
}

/// The tunnel of the RD Gateway `target` names, to its server's `port`. The password goes to the
/// gateway, so its certificate must be one this computer trusts, or hold `known`, the key the person
/// trusted. The `Doubt` of any other: the connection ended there, before anything was sent on it.
pub async fn gateway(
    target: &ironrdp_mstsgu::GwConnectTarget,
    port: u16,
    known: Option<&[u8]>,
) -> (
    Result<(ironrdp_mstsgu::GwClient, std::net::SocketAddr), impl std::error::Error + Send + Sync + use<>>,
    Option<Doubt>,
) {
    let doubt = Arc::new(Mutex::new(None));
    let (said, known) = (doubt.clone(), known.map(<[u8]>::to_vec));
    // Asked only about a certificate the system refuses. (The handshake's signature is checked all the
    // same, so whoever shows the key has it.)
    let judge = Arc::new(move |der: &[u8], _: &str, why: &str| {
        use x509_cert::der::Decode;
        let cert = x509_cert::Certificate::from_der(der).ok();
        let Some(key) = cert.as_ref().and_then(ironrdp_tls::extract_tls_server_public_key) else { return false };
        if known.as_deref() == Some(key) {
            return true;
        }
        *said.lock().unwrap() = Some(Doubt { key: key.to_vec(), why: why.into() });
        false
    });
    // Not `connect_with_port`: that one takes any certificate.
    let made = ironrdp_mstsgu::GwClient::connect_with_port_and_certificate_validation(
        target,
        "xtermium",
        port,
        CertificateValidation::Strict,
        Some(judge),
    )
    .await;
    let doubt = doubt.lock().unwrap().take();
    (made, doubt)
}

/// A domain controller's address as Kerberos is told it: `host` or `host:port` (88 without one).
pub fn kdc_url(kdc: &str) -> String {
    let kdc = kdc.trim();
    // A bare IPv6 address is all colons: none of them starts a port.
    if kdc.parse::<std::net::Ipv6Addr>().is_ok() {
        return format!("tcp://[{kdc}]:88");
    }
    let has_port = kdc.rsplit_once(':').is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok() && !host.ends_with(':'));
    if has_port { format!("tcp://{kdc}") } else { format!("tcp://{kdc}:88") }
}

/// Carries Kerberos's requests to the domain controller, over TCP or UDP as it asks (as
/// IronRDP's own client does, without its HTTP library).
/// ponytail: no KDC proxy (HTTPS); a domain reached only through one needs that added.
pub struct Kdc;

impl ironrdp_tokio::NetworkClient for Kdc {
    async fn send(&mut self, request: &NetworkRequest) -> ConnectorResult<Vec<u8>> {
        let to = format!("{}:{}", request.url.host_str().unwrap_or_default(), request.url.port().unwrap_or(88));
        // A domain controller that doesn't answer mustn't hold the sign-in forever.
        let answer = tokio::time::timeout(std::time::Duration::from_secs(15), async {
            match request.protocol {
                NetworkProtocol::Tcp => {
                    let mut stream = TcpStream::connect(&to).await?;
                    stream.write_all(&request.data).await?;
                    // The answer comes with its length before it, which goes back with it.
                    let len = stream.read_u32().await?;
                    let mut answer = len.to_be_bytes().to_vec();
                    answer.resize(4 + (len as usize).min(1 << 20), 0);
                    stream.read_exact(&mut answer[4..]).await?;
                    Ok(answer)
                }
                NetworkProtocol::Udp => {
                    let socket = UdpSocket::bind("0.0.0.0:0").await?;
                    socket.send_to(&request.data, &to).await?;
                    // 48 000 bytes: the largest token Windows sends.
                    let mut buf = vec![0; 48_000];
                    let n = socket.recv(&mut buf).await?;
                    let mut answer = (n as u32).to_be_bytes().to_vec();
                    answer.extend_from_slice(&buf[..n]);
                    Ok(answer)
                }
                NetworkProtocol::Http | NetworkProtocol::Https => Err(std::io::Error::other("a KDC proxy (HTTPS) isn't supported: name the domain controller itself")),
            }
        })
        .await
        .map_err(|_| general_err!("the domain controller didn't answer within 15 s"))?;
        answer.map_err(|e: std::io::Error| custom_err!("asking the domain controller", e))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio_rustls::rustls::{self, crypto::ring, server, sign::CertifiedKey, version};
    // The provider the helper itself uses.
    #[allow(deprecated)]
    fn provider() -> rustls::crypto::CryptoProvider {
        ring::default_provider()
    }

    /// A certificate that is always shown, whatever key signs.
    #[derive(Debug)]
    struct Shows(Arc<CertifiedKey>);

    impl server::ResolvesServerCert for Shows {
        fn resolve(&self, _: server::ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
            Some(self.0.clone())
        }
    }

    /// A TLS server that shows `cert`'s certificate and signs with `key`.
    fn server(
        cert: &rcgen::CertifiedKey<rcgen::KeyPair>,
        key: &rcgen::KeyPair,
        version: &'static rustls::SupportedProtocolVersion,
    ) -> tokio_rustls::TlsAcceptor {
        let der = rustls::pki_types::PrivateKeyDer::try_from(key.serialize_der()).unwrap();
        let shown = CertifiedKey::new(vec![cert.cert.der().clone()], ring::sign::any_supported_type(&der).unwrap());
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider()))
            .with_protocol_versions(&[version])
            .unwrap()
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(Shows(Arc::new(shown))));
        Arc::new(config).into()
    }

    fn self_signed() -> rcgen::CertifiedKey<rcgen::KeyPair> {
        rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()]).unwrap()
    }

    async fn upgrade(acceptor: tokio_rustls::TlsAcceptor) -> std::io::Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let to = listener.local_addr()?;
        tokio::spawn(async move {
            let (tcp, _) = listener.accept().await?;
            let mut tls = acceptor.accept(tcp).await?;
            tls.read_u8().await
        });
        super::tls(TcpStream::connect(to).await?, "127.0.0.1").await.map(|_| ())
    }

    /// A self-signed certificate is taken, but only from the holder of its key.
    #[tokio::test]
    async fn the_desktop_proves_it_holds_its_certificates_key() {
        let (cert, other) = (self_signed(), self_signed());
        for version in [&version::TLS12, &version::TLS13] {
            upgrade(server(&cert, &cert.signing_key, version)).await.expect("its own key");
            let refused = upgrade(server(&cert, &other.signing_key, version)).await;
            assert!(refused.is_err(), "{:?}: a certificate with another's key was taken", version.version);
        }
    }

    /// Goes through a gateway that shows `cert`, signs with `key` and asks for a password: what it was
    /// sent, and the doubt about it.
    async fn through(
        cert: &rcgen::CertifiedKey<rcgen::KeyPair>,
        key: &rcgen::KeyPair,
        known: Option<&[u8]>,
    ) -> (String, Option<super::Doubt>) {
        let acceptor = server(cert, key, &version::TLS13);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gw_endpoint = listener.local_addr().unwrap().to_string();
        let got = Arc::new(Mutex::new(Vec::new()));
        let heard = got.clone();
        let reached = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let came = reached.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                came.store(true, std::sync::atomic::Ordering::Relaxed);
                let (acceptor, heard) = (acceptor.clone(), heard.clone());
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else { return };
                    let mut buf = [0; 4096];
                    while let Ok(n @ 1..) = tls.read(&mut buf).await {
                        heard.lock().unwrap().extend_from_slice(&buf[..n]);
                        let ask = b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"gw\"\r\nContent-Length: 0\r\n\r\n";
                        if tls.write_all(ask).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        let target = ironrdp_mstsgu::GwConnectTarget {
            gw_endpoint,
            gw_user: "me".into(),
            gw_pass: "secret".into(),
            smart_card: None,
            sspi_backend: ironrdp_mstsgu::GwSspiBackend::Sspi,
            send_channel_binding: true,
            server: "box".into(),
        };
        let gone = tokio::time::timeout(std::time::Duration::from_secs(20), super::gateway(&target, 3389, known));
        let (made, doubt) = gone.await.expect("an answer in time");
        assert!(made.is_err());
        assert!(reached.load(std::sync::atomic::Ordering::Relaxed), "a proxy took the connection: nothing was tested");
        let got = String::from_utf8_lossy(&got.lock().unwrap()).into_owned();
        (got, doubt)
    }

    /// A gateway the system doesn't trust is told nothing, not even what it asks for, until the person
    /// trusted its key; then it has to be that key, and in its holder's hands.
    #[tokio::test]
    async fn an_untrusted_gateway_gets_no_password() {
        let (cert, other) = (self_signed(), self_signed());
        let (sent, doubt) = through(&cert, &cert.signing_key, None).await;
        let doubt = doubt.expect("the person is asked");
        assert!(sent.is_empty() && !doubt.why.is_empty(), "the gateway was sent:\n{sent}");

        let (sent, again) = through(&cert, &cert.signing_key, Some(&doubt.key)).await;
        assert!(
            again.is_none() && sent.to_lowercase().contains("authorization:"),
            "trusted, it is signed in to:\n{sent}"
        );

        let (sent, changed) = through(&other, &other.signing_key, Some(&doubt.key)).await;
        assert!(sent.is_empty() && changed.is_some_and(|d| d.key != doubt.key), "another key:\n{sent}");

        let (sent, _) = through(&cert, &other.signing_key, Some(&doubt.key)).await;
        assert!(sent.is_empty(), "the trusted certificate without its key:\n{sent}");
    }

    #[test]
    fn a_domain_controller_gets_port_88() {
        assert_eq!(super::kdc_url("dc.corp.example"), "tcp://dc.corp.example:88");
        assert_eq!(super::kdc_url(" dc.corp.example:1088 "), "tcp://dc.corp.example:1088");
        assert_eq!(super::kdc_url("fd00::10"), "tcp://[fd00::10]:88");
        assert_eq!(super::kdc_url("[fd00::10]:1088"), "tcp://[fd00::10]:1088");
    }
}
