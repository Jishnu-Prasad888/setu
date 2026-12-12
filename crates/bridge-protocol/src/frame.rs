//! Whole frames (header + payload) and an incremental stream decoder.

use crate::control::{ControlMessage, TouchEvent, control_message::Msg};
use crate::{Channel, FrameError, FrameHeader, HEADER_LEN};
use prost::Message;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub header: FrameHeader,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn new(
        channel: Channel,
        flags: u16,
        seq: u32,
        capture_ts_us: u64,
        payload: Vec<u8>,
    ) -> Self {
        Frame {
            header: FrameHeader {
                channel,
                flags,
                seq,
                capture_ts_us,
                payload_len: payload.len() as u32,
            },
            payload,
        }
    }

    /// Build a control-channel frame from a single control message.
    pub fn control(seq: u32, ts_us: u64, msg: Msg) -> Self {
        let payload = ControlMessage { msg: Some(msg) }.encode_to_vec();
        Frame::new(Channel::Control, 0, seq, ts_us, payload)
    }

    /// A touch event on the Input channel.
    pub fn touch(seq: u32, ts_us: u64, ev: &TouchEvent) -> Self {
        Frame::new(Channel::Input, 0, seq, ts_us, ev.encode_to_vec())
    }

    pub fn decode_touch(&self) -> Result<TouchEvent, FrameError> {
        if self.header.channel != Channel::Input {
            return Err(FrameError::WrongChannel(self.header.channel));
        }
        TouchEvent::decode(self.payload.as_slice()).map_err(|_| FrameError::BadControlPayload)
    }

    /// Decode the payload of a control frame.
    pub fn decode_control(&self) -> Result<Msg, FrameError> {
        if self.header.channel != Channel::Control {
            return Err(FrameError::WrongChannel(self.header.channel));
        }
        ControlMessage::decode(self.payload.as_slice())
            .map_err(|_| FrameError::BadControlPayload)?
            .msg
            .ok_or(FrameError::BadControlPayload)
    }

    /// Serialize header and payload into one buffer.
    pub fn to_bytes(&self) -> Result<Vec<u8>, FrameError> {
        if self.payload.len() != self.header.payload_len as usize {
            return Err(FrameError::LengthMismatch);
        }
        let mut out = Vec::with_capacity(HEADER_LEN + self.payload.len());
        out.extend_from_slice(&self.header.encode()?);
        out.extend_from_slice(&self.payload);
        Ok(out)
    }
}

/// Incremental decoder for a byte stream of frames.
///
/// Feed arbitrary chunks with [`FrameDecoder::push`]; pull complete frames with
/// [`FrameDecoder::next_frame`]. Any header error is fatal: the caller must
/// close the session (no resynchronisation is attempted).
#[derive(Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
    pending: Option<FrameHeader>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Bytes buffered but not yet returned as frames.
    pub fn buffered(&self) -> usize {
        self.buf.len()
    }

    pub fn next_frame(&mut self) -> Result<Option<Frame>, FrameError> {
        let header = match self.pending {
            Some(h) => h,
            None => {
                if self.buf.len() < HEADER_LEN {
                    return Ok(None);
                }
                let raw: [u8; HEADER_LEN] = self.buf[..HEADER_LEN].try_into().unwrap();
                let h = FrameHeader::decode(&raw)?;
                self.buf.drain(..HEADER_LEN);
                self.pending = Some(h);
                h
            }
        };
        let len = header.payload_len as usize;
        if self.buf.len() < len {
            return Ok(None);
        }
        let payload: Vec<u8> = self.buf.drain(..len).collect();
        self.pending = None;
        Ok(Some(Frame { header, payload }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::{Hello, Ping, Role, VideoConfig};
    use crate::flags;

    #[test]
    fn control_round_trip() {
        let f = Frame::control(
            7,
            42,
            Msg::Hello(Hello {
                proto_version: 1,
                role: Role::Host as i32,
                device_id: "host-1".into(),
                software: "setu-test".into(),
            }),
        );
        let bytes = f.to_bytes().unwrap();
        let mut d = FrameDecoder::new();
        d.push(&bytes);
        let g = d.next_frame().unwrap().unwrap();
        assert_eq!(g, f);
        match g.decode_control().unwrap() {
            Msg::Hello(h) => assert_eq!(h.device_id, "host-1"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn decodes_byte_by_byte_and_back_to_back() {
        let a = Frame::control(1, 1, Msg::Ping(Ping { t0_us: 99 }));
        let b = Frame::new(
            Channel::Video,
            flags::KEYFRAME,
            2,
            5,
            vec![0, 0, 0, 1, 0x65, 1, 2, 3],
        );
        let c = Frame::control(
            3,
            9,
            Msg::VideoConfig(VideoConfig {
                width: 1920,
                height: 1080,
                fps: 60,
                ..Default::default()
            }),
        );
        let mut stream = a.to_bytes().unwrap();
        stream.extend(b.to_bytes().unwrap());
        stream.extend(c.to_bytes().unwrap());

        let mut d = FrameDecoder::new();
        let mut got = vec![];
        for byte in stream {
            d.push(&[byte]);
            while let Some(f) = d.next_frame().unwrap() {
                got.push(f);
            }
        }
        assert_eq!(got, vec![a, b, c]);
        assert_eq!(d.buffered(), 0);
    }

    #[test]
    fn touch_round_trip() {
        let ev = TouchEvent {
            phase: crate::control::touch_event::Phase::Down as i32,
            slot: 2,
            x: 0.25,
            y: 0.75,
        };
        let f = Frame::touch(1, 2, &ev);
        assert_eq!(f.header.channel, Channel::Input);
        assert_eq!(f.decode_touch(), Ok(ev));
        assert!(f.decode_control().is_err());
        assert!(
            Frame::control(0, 0, Msg::Ping(Ping { t0_us: 1 }))
                .decode_touch()
                .is_err()
        );
    }

    #[test]
    fn header_error_is_fatal() {
        let mut d = FrameDecoder::new();
        d.push(&[0u8; HEADER_LEN]);
        assert!(matches!(d.next_frame(), Err(FrameError::BadMagic(_))));
    }

    #[test]
    fn rejects_garbage_control_payload() {
        let f = Frame::new(Channel::Control, 0, 0, 0, vec![0xFF, 0xFF, 0xFF]);
        assert_eq!(f.decode_control(), Err(FrameError::BadControlPayload));
        let v = Frame::new(Channel::Video, 0, 0, 0, vec![]);
        assert_eq!(
            v.decode_control(),
            Err(FrameError::WrongChannel(Channel::Video))
        );
    }
}
