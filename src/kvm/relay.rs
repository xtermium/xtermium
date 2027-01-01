//! A local relay for a console's own connection: iDRAC's console talks to its BMC over a WebSocket
//! on another port (`wss://bmc:5900`), with the BMC's self-signed certificate, and a browser view
//! can't be told to trust a certificate for a WebSocket (only for pages: web.rs). The console's page
//! connects here instead (`ws://127.0.0.1:<port>/<token>/<host>/<port>/<path>`), and the relay goes
//! on to the BMC with TLS, trusting only the certificate pinned for that BMC (mod.rs `trust`). The
//! token is the BMC's own: a console's page can't name another host the person trusts.

use crate::config::Known;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::OnceCell;

static RELAY: OnceCell<Option<u16>> = OnceCell::const_new();

/// Each BMC host's token.
static TOKENS: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);

fn token(host: &str) -> String {
    TOKENS
        .lock()
        .unwrap()
        .entry(host.into())
        .or_insert_with(|| crate::vault::hex(&crate::vault::random::<16>()))
        .clone()
}

/// The relay's address for the console of the BMC at `host`, `ws://127.0.0.1:<port>/<token>`,
/// started on first use; None if it can't listen.
pub async fn address(host: &str) -> Option<String> {
    let port = (*RELAY
        .get_or_init(|| async {
            let listener = TcpListener::bind("127.0.0.1:0").await.ok()?;
            let port = listener.local_addr().ok()?.port();
            tauri::async_runtime::spawn(async move {
                while let Ok((s, _)) = listener.accept().await {
                    tauri::async_runtime::spawn(async move {
                        let _ = relay(s).await;
                    });
                }
            });
            Some(port)
        })
        .await)?;
    pins(host);
    // Only the console pages xtermium writes know it: other local programs can't use the relay.
    Some(format!("ws://127.0.0.1:{port}/{}", token(host)))
}

/// The pinned certificate fingerprints of the BMC at `host` (pins are `host:port` of its web interface). While
/// xtermium is sealed they can't be read: those of the consoles used before are kept here for that.
fn pins(host: &str) -> Vec<String> {
    static USED: LazyLock<Mutex<HashMap<String, Vec<String>>>> = LazyLock::new(Default::default);
    let of = |id: &str| id.rsplit_once(':').is_some_and(|(h, _)| h == host);
    let known = Known::with(|k| k.https.iter().filter(|(id, _)| of(id)).map(|(_, fp)| fp.clone()).collect::<Vec<_>>());
    let mut used = USED.lock().unwrap();
    if let Ok(pins) = known {
        used.insert(host.into(), pins);
    }
    used.get(host).cloned().unwrap_or_default()
}

/// One connection: the request's head names the BMC and port; it goes there with its own path and
/// Host, then everything passes through as it is.
async fn relay(mut page: TcpStream) -> anyhow::Result<()> {
    let mut head = Vec::new();
    let mut buf = [0u8; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = page.read(&mut buf).await?;
        anyhow::ensure!(n > 0 && head.len() < 16_384, "no request");
        head.extend_from_slice(&buf[..n]);
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let (head_text, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let (request, headers) = head_text.split_once("\r\n").unwrap_or((head_text, ""));
    let (host, port, request) =
        target(request, &TOKENS.lock().unwrap()).ok_or_else(|| anyhow::anyhow!("not a console connection"))?;
    let pinned = pins(&host);
    anyhow::ensure!(!pinned.is_empty(), "{host} has no trusted certificate");
    let headers: Vec<String> = headers
        .split("\r\n")
        .map(|h| if h.to_ascii_lowercase().starts_with("host:") { format!("Host: {host}:{port}") } else { h.to_string() })
        .collect();
    // Deliberately ring (owner, 2026-12-04: app TLS stays on ring); rustls marks it deprecated for lacking post-quantum kex.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Pinned { pinned, provider }))
        .with_no_client_auth();
    // The console's WebSocket waits on this: 15 s, as for every other connection, not the OS's minutes.
    let bmc = tokio::time::timeout(std::time::Duration::from_secs(15), TcpStream::connect((host.as_str(), port))).await??;
    let mut bmc = tokio_rustls::TlsConnector::from(Arc::new(config)).connect(ServerName::try_from(host.clone())?, bmc).await?;
    bmc.write_all(format!("{request}\r\n{}\r\n\r\n{body}", headers.join("\r\n")).as_bytes()).await?;
    tokio::io::copy_bidirectional(&mut page, &mut bmc).await?;
    Ok(())
}

/// `GET /<token>/<host>/<port>/<path> HTTP/1.1` → the BMC, its port, and the request line for it,
/// when the token is that host's.
fn target(request: &str, tokens: &HashMap<String, String>) -> Option<(String, u16, String)> {
    let mut parts = request.splitn(3, ' ');
    let (method, path, version) = (parts.next()?, parts.next()?, parts.next()?);
    let (token, rest) = path.strip_prefix('/')?.split_once('/')?;
    let (host, rest) = rest.split_once('/')?;
    if !tokens.get(host).is_some_and(|t| crate::automation::same(t.as_bytes(), token.as_bytes())) {
        return None;
    }
    let (port, rest) = rest.split_once('/').unwrap_or((rest, ""));
    Some((host.to_string(), port.parse().ok()?, format!("{method} /{rest} {version}")))
}

/// Trusts exactly the pinned certificates (hex SHA-256 of the DER, as the pins keep them).
#[derive(Debug)]
struct Pinned {
    pinned: Vec<String>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fp = crate::vault::hex(&Sha256::digest(cert.as_ref()));
        if self.pinned.contains(&fp) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("not the BMC's trusted certificate".into()))
        }
    }

    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_name_their_bmc_and_need_its_token() {
        let tokens: HashMap<String, String> =
            [("192.0.2.15", "tok"), ("bmc", "other")].map(|(h, t)| (h.into(), t.into())).into();
        assert_eq!(
            target("GET /tok/192.0.2.15/5900/ws?a=1 HTTP/1.1", &tokens),
            Some(("192.0.2.15".into(), 5900, "GET /ws?a=1 HTTP/1.1".into()))
        );
        assert_eq!(
            target("GET /other/bmc/5900 HTTP/1.1", &tokens),
            Some(("bmc".into(), 5900, "GET / HTTP/1.1".into()))
        );
        // One console's token opens nothing at another host, and an unknown one nothing at all.
        assert_eq!(target("GET /tok/bmc/5900/ HTTP/1.1", &tokens), None);
        assert_eq!(target("GET /nope/bmc/5900/ HTTP/1.1", &tokens), None);
    }
}
