//! ScreenCast portal session for one monitor, optionally with touch input.
//!
//! The first run shows the compositor's picker (choose the Setu virtual
//! output). With `PersistMode::ExplicitlyRevoked` the portal returns a
//! restore token, stored under `$XDG_STATE_HOME/setu/`, so later runs reuse
//! the same choice without a dialog where the portal backend supports it.
//! The session (and therefore the PipeWire stream) lives as long as
//! [`PortalCapture`] does.
//!
//! With touch, the session is a RemoteDesktop one (permission to use a
//! touchscreen) that also carries the screen cast, so the compositor maps
//! touch positions onto the shared monitor. It has its own dialog and token.
//! If it can't be had, a plain screen cast is used and touch stays off.

use crate::CaptureError;
use crate::touch::{Target, TouchInjector};
use ashpd::desktop::PersistMode;
use ashpd::desktop::Session;
use ashpd::desktop::remote_desktop::{DeviceType, RemoteDesktop, SelectDevicesOptions};
use ashpd::desktop::screencast::{
    CursorMode, Screencast, SelectSourcesOptions, SourceType, Stream,
};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::path::PathBuf;

pub struct PortalCapture {
    /// PipeWire node id of the selected monitor stream.
    pub node_id: u32,
    /// Monitor position/size in the compositor's logical layout, if reported.
    pub position: Option<(i32, i32)>,
    pub size: Option<(i32, i32)>,
    fd: OwnedFd,
    session: Handle,
    touch: Option<TouchInjector>,
    _proxy: Screencast,
}

enum Handle {
    Cast(Session<Screencast>),
    /// The proxy is kept for as long as the session.
    Remote(Session<RemoteDesktop>, #[allow(dead_code)] RemoteDesktop),
}

impl PortalCapture {
    /// PipeWire remote fd for `pipewiresrc fd=`. `pipewiresrc` dups it, so
    /// several pipelines may use it while this struct is alive.
    pub fn fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    /// Present if touch was asked for and allowed.
    pub fn touch(&self) -> Option<TouchInjector> {
        self.touch.clone()
    }

    /// [`close`](Self::close) for when a pipeline on [`fd`](Self::fd) may be
    /// stuck. The fd is left open so its number isn't used again: pipewiresrc
    /// finds connections by fd number, and a new screen share that got the
    /// same one would join the stuck connection.
    pub async fn abandon(self) {
        let Self {
            fd,
            session,
            _proxy,
            ..
        } = self;
        std::mem::forget(fd);
        session.close().await;
    }

    pub async fn close(self) {
        self.session.close().await;
    }
}

impl Handle {
    async fn close(self) {
        match self {
            Handle::Cast(s) => {
                let _ = s.close().await;
            }
            Handle::Remote(s, _) => {
                let _ = s.close().await;
            }
        }
    }
}

fn state_file(name: &str) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("setu").join(name))
}

/// Where the restore token lives (`$XDG_STATE_HOME/setu/screencast-token`).
pub fn token_path() -> Option<PathBuf> {
    state_file("screencast-token")
}

fn touch_token_path() -> Option<PathBuf> {
    state_file("remotedesktop-token")
}

fn read_token(file: Option<&PathBuf>, reuse: bool) -> Option<String> {
    if !reuse {
        return None;
    }
    file.and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn save_token(file: Option<PathBuf>, token: Option<&str>) -> Result<(), CaptureError> {
    if let (Some(path), Some(new)) = (file, token) {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, new)?;
    }
    Ok(())
}

fn perr(e: impl std::fmt::Display) -> CaptureError {
    CaptureError::Portal(e.to_string())
}

fn start_error(e: ashpd::Error) -> CaptureError {
    match e {
        ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => CaptureError::Cancelled,
        e => perr(e),
    }
}

fn sources(token: Option<&str>, persist: PersistMode) -> SelectSourcesOptions {
    SelectSourcesOptions::default()
        .set_cursor_mode(CursorMode::EMBEDDED)
        .set_sources(SourceType::MONITOR)
        .set_multiple(false)
        .set_restore_token(token)
        .set_persist_mode(persist)
}

/// Ask the portal for one monitor. `reuse_token` = try the stored choice.
/// `touch` = also ask to use a touchscreen on it.
pub async fn open_monitor(reuse_token: bool, touch: bool) -> Result<PortalCapture, CaptureError> {
    if touch {
        match open_with_touch(reuse_token).await {
            Ok(cap) => return Ok(cap),
            Err(CaptureError::Cancelled) => return Err(CaptureError::Cancelled),
            Err(e) => tracing::warn!("touch input is not available: {e}"),
        }
    }
    open_cast(reuse_token).await
}

fn capture(
    stream: &Stream,
    fd: OwnedFd,
    session: Handle,
    touch: Option<TouchInjector>,
    proxy: Screencast,
) -> PortalCapture {
    tracing::debug!(
        node = stream.pipe_wire_node_id(),
        size = ?stream.size(),
        position = ?stream.position(),
        touch = touch.is_some(),
        "screen-share granted"
    );
    PortalCapture {
        node_id: stream.pipe_wire_node_id(),
        position: stream.position(),
        size: stream.size(),
        fd,
        session,
        touch,
        _proxy: proxy,
    }
}

async fn open_cast(reuse_token: bool) -> Result<PortalCapture, CaptureError> {
    let token = read_token(token_path().as_ref(), reuse_token);
    let proxy = Screencast::new().await.map_err(perr)?;
    let session = proxy
        .create_session(Default::default())
        .await
        .map_err(perr)?;
    proxy
        .select_sources(
            &session,
            sources(token.as_deref(), PersistMode::ExplicitlyRevoked),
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
        .map_err(start_error)?;
    let stream = response
        .streams()
        .first()
        .ok_or(CaptureError::NoStream)?
        .to_owned();
    save_token(token_path(), response.restore_token())?;
    let fd = proxy
        .open_pipe_wire_remote(&session, Default::default())
        .await
        .map_err(perr)?;
    Ok(capture(&stream, fd, Handle::Cast(session), None, proxy))
}

async fn open_with_touch(reuse_token: bool) -> Result<PortalCapture, CaptureError> {
    let token = read_token(touch_token_path().as_ref(), reuse_token);
    let remote = RemoteDesktop::new().await.map_err(perr)?;
    let proxy = Screencast::new().await.map_err(perr)?;
    let session = remote
        .create_session(Default::default())
        .await
        .map_err(perr)?;
    remote
        .select_devices(
            &session,
            SelectDevicesOptions::default()
                .set_devices(DeviceType::TOUCHSCREEN)
                .set_restore_token(token.as_deref())
                .set_persist_mode(PersistMode::ExplicitlyRevoked),
        )
        .await
        .map_err(perr)?
        .response()
        .map_err(start_error)?;
    // Persistence belongs to the remote-desktop side of a shared session.
    proxy
        .select_sources(&session, sources(None, PersistMode::DoNot))
        .await
        .map_err(perr)?
        .response()
        .map_err(start_error)?;
    tracing::debug!(
        restoring = token.is_some(),
        "waiting for the screen-share and touch permission"
    );
    let response = remote
        .start(&session, None, Default::default())
        .await
        .map_err(perr)?
        .response()
        .map_err(start_error)?;
    let stream = response
        .streams()
        .first()
        .ok_or(CaptureError::NoStream)?
        .to_owned();
    save_token(touch_token_path(), response.restore_token())?;
    let fd = proxy
        .open_pipe_wire_remote(&session, Default::default())
        .await
        .map_err(perr)?;
    let touch = if response.devices().contains(DeviceType::TOUCHSCREEN) {
        let target = Target {
            name: stream.mapping_id().map(String::from),
            position: stream.position(),
        };
        match remote.connect_to_eis(&session, Default::default()).await {
            Ok(eis) => TouchInjector::connect(eis, target)
                .await
                .map_err(|e| tracing::warn!("touch input is not available: {e}"))
                .ok(),
            Err(e) => {
                tracing::warn!("touch input is not available: {e}");
                None
            }
        }
    } else {
        tracing::warn!("touch permission was not given");
        None
    };
    Ok(capture(
        &stream,
        fd,
        Handle::Remote(session, remote),
        touch,
        proxy,
    ))
}
