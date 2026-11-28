//! Transport layer.
//!
//! The streaming engine only sees [`FrameReader`], [`FrameWriter`] and
//! [`VideoQueue`]; it never learns which physical link carries the bytes.
//! M1 provides TCP ([`tcp`]), which serves both USB tethering and Wi-Fi.
//! AOA (M4) will provide another `AsyncRead + AsyncWrite` link.

pub mod tcp;
mod video_queue;

pub use video_queue::{Offer, VideoQueue, VideoQueueStats};

use bridge_protocol::{Frame, FrameDecoder, FrameError};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("i/o: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol: {0}")]
    Protocol(#[from] FrameError),
    #[error("peer closed the connection")]
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportInfo {
    /// Short kind, e.g. "tcp".
    pub kind: &'static str,
    /// Human-readable endpoint, e.g. "192.168.42.129:7878".
    pub peer: String,
}

/// Reads whole frames from a byte stream.
pub struct FrameReader<R> {
    inner: R,
    decoder: FrameDecoder,
    buf: Box<[u8]>,
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    pub fn new(inner: R) -> Self {
        FrameReader {
            inner,
            decoder: FrameDecoder::new(),
            buf: vec![0u8; 64 * 1024].into_boxed_slice(),
        }
    }

    /// Returns the next frame. A protocol error is fatal for the session.
    pub async fn read_frame(&mut self) -> Result<Frame, TransportError> {
        loop {
            if let Some(f) = self.decoder.next_frame()? {
                return Ok(f);
            }
            let n = self.inner.read(&mut self.buf).await?;
            if n == 0 {
                return Err(TransportError::Closed);
            }
            self.decoder.push(&self.buf[..n]);
        }
    }
}

/// Writes whole frames to a byte stream.
pub struct FrameWriter<W> {
    inner: W,
}

impl<W: AsyncWrite + Unpin> FrameWriter<W> {
    pub fn new(inner: W) -> Self {
        FrameWriter { inner }
    }

    pub async fn write_frame(&mut self, frame: &Frame) -> Result<(), TransportError> {
        let header = frame.header.encode()?;
        if frame.payload.len() != frame.header.payload_len as usize {
            return Err(FrameError::LengthMismatch.into());
        }
        self.inner.write_all(&header).await?;
        self.inner.write_all(&frame.payload).await?;
        self.inner.flush().await?;
        Ok(())
    }

    pub async fn shutdown(&mut self) -> Result<(), TransportError> {
        self.inner.shutdown().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bridge_protocol::Channel;

    #[tokio::test]
    async fn frames_over_duplex() {
        let (a, b) = tokio::io::duplex(1024);
        let mut w = FrameWriter::new(a);
        let mut r = FrameReader::new(b);
        let big = Frame::new(Channel::Video, 0, 1, 2, vec![7u8; 200_000]);
        let small = Frame::new(Channel::Telemetry, 0, 2, 3, b"hi".to_vec());
        let (big2, small2) = (big.clone(), small.clone());
        let writer = tokio::spawn(async move {
            w.write_frame(&big2).await.unwrap();
            w.write_frame(&small2).await.unwrap();
        });
        assert_eq!(r.read_frame().await.unwrap(), big);
        assert_eq!(r.read_frame().await.unwrap(), small);
        writer.await.unwrap();
        assert!(matches!(r.read_frame().await, Err(TransportError::Closed)));
    }
}
