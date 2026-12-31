//! How the helper gets to a server and signs in to a domain: straight or through an RD Gateway's
//! tunnel (`Wire`), and the requests Kerberos makes to a domain controller on the way (`Kdc`).

use ironrdp_connector::sspi::generator::NetworkRequest;
use ironrdp_connector::sspi::network_client::NetworkProtocol;
use ironrdp_connector::{ConnectorResult, custom_err, general_err};
use std::pin::Pin;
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
    #[test]
    fn a_domain_controller_gets_port_88() {
        assert_eq!(super::kdc_url("dc.corp.example"), "tcp://dc.corp.example:88");
        assert_eq!(super::kdc_url(" dc.corp.example:1088 "), "tcp://dc.corp.example:1088");
        assert_eq!(super::kdc_url("fd00::10"), "tcp://[fd00::10]:88");
        assert_eq!(super::kdc_url("[fd00::10]:1088"), "tcp://[fd00::10]:1088");
    }
}
