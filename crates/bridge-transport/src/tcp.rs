//! TCP link: used for USB tethering and Wi-Fi in M1.
//!
//! M1 has no authentication (see docs/SECURITY.md), so binding to an
//! unspecified address (0.0.0.0 / ::) is refused unless explicitly allowed.

use crate::{FrameReader, FrameWriter, TransportError, TransportInfo};
use std::net::SocketAddr;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};

pub type TcpReader = FrameReader<OwnedReadHalf>;
pub type TcpWriter = FrameWriter<OwnedWriteHalf>;

pub struct Listener {
    inner: TcpListener,
}

impl Listener {
    pub async fn bind(addr: SocketAddr, allow_unspecified: bool) -> Result<Self, TransportError> {
        if addr.ip().is_unspecified() && !allow_unspecified {
            return Err(TransportError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "refusing to listen on all interfaces without authentication; \
                 pass a specific address (e.g. the USB-tethering IP)",
            )));
        }
        Ok(Listener {
            inner: TcpListener::bind(addr).await?,
        })
    }

    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    pub async fn accept(&self) -> Result<(TcpReader, TcpWriter, TransportInfo), TransportError> {
        let (stream, peer) = self.inner.accept().await?;
        Ok(split(stream, peer)?)
    }
}

pub async fn connect(
    addr: SocketAddr,
) -> Result<(TcpReader, TcpWriter, TransportInfo), TransportError> {
    let stream = TcpStream::connect(addr).await?;
    Ok(split(stream, addr)?)
}

fn split(
    stream: TcpStream,
    peer: SocketAddr,
) -> std::io::Result<(TcpReader, TcpWriter, TransportInfo)> {
    // Latency over throughput: never wait to coalesce small control frames.
    stream.set_nodelay(true)?;
    let (r, w) = stream.into_split();
    Ok((
        FrameReader::new(r),
        FrameWriter::new(w),
        TransportInfo {
            kind: "tcp",
            peer: peer.to_string(),
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bridge_protocol::{Channel, Frame};

    #[tokio::test]
    async fn refuses_unspecified_without_opt_in() {
        assert!(
            Listener::bind("0.0.0.0:0".parse().unwrap(), false)
                .await
                .is_err()
        );
        assert!(
            Listener::bind("0.0.0.0:0".parse().unwrap(), true)
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn loopback_round_trip() {
        let l = Listener::bind("127.0.0.1:0".parse().unwrap(), false)
            .await
            .unwrap();
        let addr = l.local_addr().unwrap();
        let client = tokio::spawn(async move {
            let (mut r, mut w, _) = connect(addr).await.unwrap();
            let f = r.read_frame().await.unwrap();
            w.write_frame(&f).await.unwrap(); // echo
        });
        let (mut r, mut w, info) = l.accept().await.unwrap();
        assert_eq!(info.kind, "tcp");
        let f = Frame::new(Channel::Video, 0, 9, 9, vec![1, 2, 3]);
        w.write_frame(&f).await.unwrap();
        assert_eq!(r.read_frame().await.unwrap(), f);
        client.await.unwrap();
    }
}
