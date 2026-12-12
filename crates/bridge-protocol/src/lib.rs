//! Setu wire framing.
//!
//! Every message on a stream transport is a fixed 24-byte little-endian
//! header followed by `payload_len` bytes. See `docs/PROTOCOL.md`.
//!
//! ```text
//! offset size field
//! 0      4    magic "SETU"
//! 4      1    version
//! 5      1    channel
//! 6      2    flags
//! 8      4    seq
//! 12     8    capture_ts_us
//! 20     4    payload_len
//! ```
//!
//! This crate performs no I/O. Control-channel payloads are protobuf
//! messages generated from `proto/setu/v1/control.proto` ([`control`]).

use thiserror::Error;

/// Generated control-channel messages (`setu.v1`).
pub mod control {
    include!(concat!(env!("OUT_DIR"), "/setu.v1.rs"));
}

mod frame;
pub use frame::{Frame, FrameDecoder};

pub const MAGIC: [u8; 4] = *b"SETU";
pub const PROTOCOL_VERSION: u8 = 1;
pub const HEADER_LEN: usize = 24;
/// Hard cap on a single payload. Anything larger is a protocol violation and
/// the session must be closed (bounds allocations, spec §9.4).
pub const MAX_PAYLOAD_LEN: u32 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Channel {
    Control = 0,
    Video = 1,
    Telemetry = 2,
    Input = 3,
    /// Host → client: raw PCM, 48 kHz, stereo, S16LE.
    Audio = 4,
}

impl TryFrom<u8> for Channel {
    type Error = FrameError;
    fn try_from(v: u8) -> Result<Self, FrameError> {
        Ok(match v {
            0 => Channel::Control,
            1 => Channel::Video,
            2 => Channel::Telemetry,
            3 => Channel::Input,
            4 => Channel::Audio,
            other => return Err(FrameError::UnknownChannel(other)),
        })
    }
}

pub mod flags {
    /// Video: this access unit is an IDR frame.
    pub const KEYFRAME: u16 = 1 << 0;
    /// Video: payload carries codec configuration (SPS/PPS).
    pub const CONFIG: u16 = 1 << 1;
    /// Bits not defined by this protocol version.
    pub const RESERVED_MASK: u16 = !(KEYFRAME | CONFIG);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub channel: Channel,
    pub flags: u16,
    pub seq: u32,
    pub capture_ts_us: u64,
    pub payload_len: u32,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FrameError {
    #[error("bad magic {0:?}")]
    BadMagic([u8; 4]),
    #[error("unsupported protocol version {0} (expected {PROTOCOL_VERSION})")]
    UnsupportedVersion(u8),
    #[error("unknown channel {0}")]
    UnknownChannel(u8),
    #[error("reserved flag bits set: {0:#06x}")]
    ReservedFlags(u16),
    #[error("payload length {0} exceeds maximum {MAX_PAYLOAD_LEN}")]
    PayloadTooLarge(u32),
    #[error("header payload_len does not match payload size")]
    LengthMismatch,
    #[error("expected a control frame, got {0:?}")]
    WrongChannel(Channel),
    #[error("malformed control payload")]
    BadControlPayload,
}

impl FrameHeader {
    pub fn encode(&self) -> Result<[u8; HEADER_LEN], FrameError> {
        self.validate()?;
        let mut b = [0u8; HEADER_LEN];
        b[0..4].copy_from_slice(&MAGIC);
        b[4] = PROTOCOL_VERSION;
        b[5] = self.channel as u8;
        b[6..8].copy_from_slice(&self.flags.to_le_bytes());
        b[8..12].copy_from_slice(&self.seq.to_le_bytes());
        b[12..20].copy_from_slice(&self.capture_ts_us.to_le_bytes());
        b[20..24].copy_from_slice(&self.payload_len.to_le_bytes());
        Ok(b)
    }

    pub fn decode(b: &[u8; HEADER_LEN]) -> Result<Self, FrameError> {
        let magic: [u8; 4] = b[0..4].try_into().unwrap();
        if magic != MAGIC {
            return Err(FrameError::BadMagic(magic));
        }
        if b[4] != PROTOCOL_VERSION {
            return Err(FrameError::UnsupportedVersion(b[4]));
        }
        let h = FrameHeader {
            channel: Channel::try_from(b[5])?,
            flags: u16::from_le_bytes(b[6..8].try_into().unwrap()),
            seq: u32::from_le_bytes(b[8..12].try_into().unwrap()),
            capture_ts_us: u64::from_le_bytes(b[12..20].try_into().unwrap()),
            payload_len: u32::from_le_bytes(b[20..24].try_into().unwrap()),
        };
        h.validate()?;
        Ok(h)
    }

    fn validate(&self) -> Result<(), FrameError> {
        if self.flags & flags::RESERVED_MASK != 0 {
            return Err(FrameError::ReservedFlags(self.flags));
        }
        if self.payload_len > MAX_PAYLOAD_LEN {
            return Err(FrameError::PayloadTooLarge(self.payload_len));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> FrameHeader {
        FrameHeader {
            channel: Channel::Video,
            flags: flags::KEYFRAME | flags::CONFIG,
            seq: 0xDEAD_BEEF,
            capture_ts_us: 0x0102_0304_0506_0708,
            payload_len: 1234,
        }
    }

    #[test]
    fn round_trip() {
        let h = sample();
        assert_eq!(FrameHeader::decode(&h.encode().unwrap()).unwrap(), h);
    }

    /// Golden vector shared with the Kotlin parser (tests/protocol/vectors/).
    #[test]
    fn golden_vector() {
        let expected: [u8; HEADER_LEN] = [
            b'S', b'E', b'T', b'U', 1, 1, 0x03, 0x00, 0xEF, 0xBE, 0xAD, 0xDE, 0x08, 0x07, 0x06,
            0x05, 0x04, 0x03, 0x02, 0x01, 0xD2, 0x04, 0x00, 0x00,
        ];
        assert_eq!(sample().encode().unwrap(), expected);
    }

    #[test]
    fn rejects_bad_magic() {
        let mut b = sample().encode().unwrap();
        b[0] = b'X';
        assert!(matches!(
            FrameHeader::decode(&b),
            Err(FrameError::BadMagic(_))
        ));
    }

    #[test]
    fn rejects_version_mismatch() {
        let mut b = sample().encode().unwrap();
        b[4] = 2;
        assert_eq!(
            FrameHeader::decode(&b),
            Err(FrameError::UnsupportedVersion(2))
        );
    }

    #[test]
    fn rejects_unknown_channel() {
        let mut b = sample().encode().unwrap();
        b[5] = 9;
        assert_eq!(FrameHeader::decode(&b), Err(FrameError::UnknownChannel(9)));
    }

    #[test]
    fn rejects_reserved_flags() {
        let mut b = sample().encode().unwrap();
        b[7] = 0x80;
        assert!(matches!(
            FrameHeader::decode(&b),
            Err(FrameError::ReservedFlags(_))
        ));
    }

    #[test]
    fn rejects_oversize_payload() {
        let mut h = sample();
        h.payload_len = MAX_PAYLOAD_LEN + 1;
        assert!(h.encode().is_err());
        let mut b = sample().encode().unwrap();
        b[20..24].copy_from_slice(&(MAX_PAYLOAD_LEN + 1).to_le_bytes());
        assert!(matches!(
            FrameHeader::decode(&b),
            Err(FrameError::PayloadTooLarge(_))
        ));
    }

    #[test]
    fn garbage_never_panics() {
        // Cheap deterministic fuzz: an LCG over header bytes.
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..100_000 {
            let mut b = [0u8; HEADER_LEN];
            for byte in b.iter_mut() {
                x = x
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                *byte = (x >> 56) as u8;
            }
            if x & 1 == 0 {
                b[0..5].copy_from_slice(b"SETU\x01");
            }
            if let Ok(h) = FrameHeader::decode(&b) {
                assert!(h.payload_len <= MAX_PAYLOAD_LEN);
            }
        }
    }
}
