//! ScreenCast portal session for one monitor.
//!
//! The first run shows the compositor's picker (choose the Setu virtual
//! output). With `PersistMode::ExplicitlyRevoked` the portal returns a
//! restore token, stored under `$XDG_STATE_HOME/setu/`, so later runs reuse
//! the same choice without a dialog where the portal backend supports it.
//! The session (and therefore the PipeWire stream) lives as long as
//! [`PortalCapture`] does.

use crate::CaptureError;
use ashpd::desktop::PersistMode;
use ashpd::desktop::Session;
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::path::PathBuf;

pub struct PortalCapture {
    /// PipeWire node id of the selected monitor stream.
    pub node_id: u32,
    /// Monitor position/size in the compositor's logical layout, if reported.
    pub position: Option<(i32, i32)>,
    pub size: Option<(i32, i32)>,
    fd: OwnedFd,
    session: Session<Screencast>,
    _proxy: Screencast,
}

impl PortalCapture {
    /// PipeWire remote fd for `pipewiresrc fd=`. `pipewiresrc` dups it, so
    /// several pipelines may use it while this struct is alive.
    pub fn fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    pub async fn close(self) {
        let _ = self.session.close().await;
    }
}

/// Where the restore token lives (`$XDG_STATE_HOME/setu/screencast-token`).
pub fn token_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("setu").join("screencast-token"))
}

fn perr(e: impl std::fmt::Display) -> CaptureError {
    CaptureError::Portal(e.to_string())
}

/// Ask the portal for one monitor. `reuse_token` = try the stored choice.
pub async fn open_monitor(reuse_token: bool) -> Result<PortalCapture, CaptureError> {
    let token_file = token_path();
    let token = if reuse_token {
        token_file
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    let proxy = Screencast::new().await.map_err(perr)?;
    let session = proxy
        .create_session(Default::default())
        .await
        .map_err(perr)?;
    proxy
        .select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_cursor_mode(CursorMode::EMBEDDED)
                .set_sources(SourceType::MONITOR)
                .set_multiple(false)
                .set_restore_token(token.as_deref())
                .set_persist_mode(PersistMode::ExplicitlyRevoked),
        )
        .await
        .map_err(perr)?;
    tracing::debug!(
        restoring = token.is_some(),
        "waiting for the screen-share choice"
    );
    let response = proxy
        .start(&session, None, Default::default())
        .await
        .map_err(perr)?
        .response()
        .map_err(|e| match e {
            ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => {
                CaptureError::Cancelled
            }
            e => perr(e),
        })?;
    let stream = response
        .streams()
        .first()
        .ok_or(CaptureError::NoStream)?
        .to_owned();

    if let (Some(path), Some(new)) = (token_file.as_ref(), response.restore_token()) {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, new)?;
    }

    let fd = proxy
        .open_pipe_wire_remote(&session, Default::default())
        .await
        .map_err(perr)?;
    tracing::debug!(
        node = stream.pipe_wire_node_id(),
        size = ?stream.size(),
        position = ?stream.position(),
        "screen-share granted"
    );
    Ok(PortalCapture {
        node_id: stream.pipe_wire_node_id(),
        position: stream.position(),
        size: stream.size(),
        fd,
        session,
        _proxy: proxy,
    })
}
