//! Capture sources.
//!
//! Capture is deliberately independent of virtual-output creation
//! (ADR 0005): the compositor owns the output, and we capture whichever
//! monitor the user picks in the ScreenCast portal dialog. The portal hands
//! back a PipeWire remote fd and a node id; the encoder crate builds a
//! `pipewiresrc` from them.

#[cfg(feature = "portal")]
pub mod portal;
#[cfg(feature = "portal")]
pub mod touch;

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("screen-share request was cancelled in the portal dialog")]
    Cancelled,
    #[error("portal returned no stream")]
    NoStream,
    #[error("ScreenCast portal: {0}")]
    Portal(String),
    #[error("restore-token store: {0}")]
    Io(#[from] std::io::Error),
}
