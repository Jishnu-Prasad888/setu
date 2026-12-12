//! Tablet touches → the compositor, over libei.
//!
//! The RemoteDesktop session hands out an EI connection to the compositor
//! (`ConnectToEIS`). On it the compositor advertises a virtual touchscreen
//! with one region per monitor, in global logical coordinates and tagged with
//! the monitor's name, and again whenever the layout changes. Touches are
//! placed in the region of the shared monitor.
//!
//! The portal's `NotifyTouch*` calls are not used: xdg-desktop-portal-cosmic
//! passes their positions to the compositor as global ones, while the portal
//! only accepts positions inside the shared stream, so no value reaches a
//! monitor that isn't at the origin (seen 2026-12-12).
//!
//! [`TouchInjector`] is cheap to clone and never blocks: events are queued
//! and a task sends them in order. It keeps track of which fingers are down,
//! so a finger is never left stuck: [`TouchInjector::release_all`] lifts
//! whatever the tablet didn't (disconnect, app closed).

use crate::CaptureError;
use futures_util::StreamExt;
use reis::ei;
use reis::event::{Connection, Device, DeviceCapability, EiEvent};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use tokio::sync::{mpsc, oneshot};

/// Fingers tracked at once (slots `0..SLOTS`).
pub const SLOTS: usize = 10;

/// Events waiting to be sent. Moves stop being queued once less than
/// [`RESERVE`] room is left, so downs and lifts still get through.
const QUEUE: usize = 1024;
const RESERVE: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
}

/// One finger. `x` and `y` run 0..1 across the shared monitor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Touch {
    pub phase: Phase,
    pub slot: u32,
    pub x: f64,
    pub y: f64,
}

/// Which monitor is shared, as the screen cast reports it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Target {
    /// The monitor's name, matching a region's mapping id.
    pub(crate) name: Option<String>,
    /// Its position in the global logical layout.
    pub(crate) position: Option<(i32, i32)>,
}

/// Where the shared monitor sits in the compositor's global logical layout.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Region {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Region {
    /// Global position of a point given as 0..1 across the monitor.
    fn point(self, nx: f64, ny: f64) -> (f64, f64) {
        // Stay inside: x + width already belongs to the next monitor.
        (
            self.x + nx * (self.width - 1.0).max(0.0),
            self.y + ny * (self.height - 1.0).max(0.0),
        )
    }
}

/// The region of the shared monitor among `regions`: by name, else by
/// position, else the only one there is.
fn pick<'a>(
    target: &Target,
    regions: &[(Option<&'a str>, Region)],
) -> Option<(Option<&'a str>, Region)> {
    let by_name = regions
        .iter()
        .find(|(n, _)| n.is_some() && *n == target.name.as_deref());
    let by_position = || {
        let (x, y) = target.position?;
        regions
            .iter()
            .find(|(_, r)| r.x == f64::from(x) && r.y == f64::from(y))
    };
    let only = || (regions.len() == 1).then(|| &regions[0]);
    by_name.or_else(by_position).or_else(only).copied()
}

enum Msg {
    Touch(Touch),
    ReleaseAll,
}

#[derive(Clone)]
pub struct TouchInjector {
    tx: mpsc::Sender<Msg>,
}

fn eerr(e: impl std::fmt::Display) -> CaptureError {
    CaptureError::Portal(format!("input connection: {e}"))
}

fn now_us() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: valid pointer to a timespec; CLOCK_MONOTONIC always exists on Linux.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1_000
}

/// Handshake, report the outcome on `up`, then send what arrives on `rx`.
async fn run(
    fd: OwnedFd,
    target: Target,
    mut rx: mpsc::Receiver<Msg>,
    up: oneshot::Sender<Result<(), CaptureError>>,
) {
    let handshake = async {
        let stream = UnixStream::from(fd);
        stream.set_nonblocking(true)?;
        let context = ei::Context::new(stream).map_err(eerr)?;
        context
            .handshake_tokio("setu", ei::handshake::ContextType::Sender)
            .await
            .map_err(eerr)
    };
    let (connection, mut events) = match handshake.await {
        Ok(c) => c,
        Err(e) => {
            let _ = up.send(Err(e));
            return;
        }
    };
    let _ = up.send(Ok(()));
    let mut sender = Sender {
        connection,
        target,
        device: None,
        region: None,
        ready: false,
        sequence: 0,
        ids: [0; SLOTS],
        next_id: 0,
        down: [false; SLOTS],
        taps_logged: 0,
    };
    loop {
        tokio::select! {
            event = events.next() => match event {
                Some(Ok(e)) => sender.event(e),
                Some(Err(e)) => {
                    tracing::warn!("touch stopped: input connection: {e}");
                    break;
                }
                None => {
                    tracing::warn!("touch stopped: the compositor closed the input connection");
                    break;
                }
            },
            first = rx.recv() => {
                let Some(first) = first else { break };
                let mut batch = vec![first];
                while let Ok(m) = rx.try_recv() {
                    batch.push(m);
                }
                sender.send(batch);
            }
        }
    }
}

/// The compositor's virtual touchscreen and what is going on with it.
struct Sender {
    connection: Connection,
    target: Target,
    device: Option<Device>,
    region: Option<Region>,
    /// The compositor is accepting events from the device.
    ready: bool,
    sequence: u32,
    /// Touch id of the finger in each slot; a new one for every touch.
    ids: [u32; SLOTS],
    next_id: u32,
    down: [bool; SLOTS],
    taps_logged: u32,
}

impl Sender {
    fn flush(&self) {
        if let Err(e) = self.connection.flush() {
            tracing::debug!("input connection: {e}");
        }
    }

    fn event(&mut self, event: EiEvent) {
        match event {
            EiEvent::SeatAdded(e) => {
                e.seat.bind_capabilities(DeviceCapability::Touch.into());
                self.flush();
            }
            EiEvent::DeviceAdded(e) if e.device.has_capability(DeviceCapability::Touch) => {
                let regions: Vec<_> = e
                    .device
                    .regions()
                    .iter()
                    .map(|r| {
                        let region = Region {
                            x: f64::from(r.x),
                            y: f64::from(r.y),
                            width: f64::from(r.width),
                            height: f64::from(r.height),
                        };
                        (r.mapping_id.as_deref(), region)
                    })
                    .collect();
                let found = pick(&self.target, &regions);
                match found {
                    Some((name, r)) => {
                        // Follow it by name from now on: it may move.
                        if let Some(name) = name {
                            self.target.name = Some(name.to_string());
                        }
                        if self.region != Some(r) {
                            tracing::info!(
                                "touch goes to {} at ({}, {}), {}x{}",
                                self.target.name.as_deref().unwrap_or("the shared screen"),
                                r.x,
                                r.y,
                                r.width,
                                r.height
                            );
                        }
                        self.region = Some(r);
                    }
                    None => {
                        self.region = None;
                        tracing::warn!("touch: the shared screen is not in the layout");
                    }
                }
                self.device = Some(e.device);
                self.ready = false;
                self.down = [false; SLOTS];
            }
            EiEvent::DeviceResumed(e) if Some(&e.device) == self.device.as_ref() => {
                e.device
                    .device()
                    .start_emulating(self.connection.serial(), self.sequence);
                self.sequence = self.sequence.wrapping_add(1);
                self.ready = true;
                self.flush();
            }
            EiEvent::DevicePaused(e) if Some(&e.device) == self.device.as_ref() => {
                self.ready = false;
                self.down = [false; SLOTS];
            }
            EiEvent::DeviceRemoved(e) if Some(&e.device) == self.device.as_ref() => {
                self.device = None;
                self.ready = false;
                self.down = [false; SLOTS];
            }
            _ => {}
        }
    }

    fn send(&mut self, batch: Vec<Msg>) {
        for t in plan(&mut self.down, batch) {
            let (Some(device), Some(region), true) = (&self.device, self.region, self.ready) else {
                if t.phase == Phase::Down {
                    tracing::warn!("touch ignored: the compositor's touchscreen isn't ready");
                }
                continue;
            };
            let Some(screen) = device.interface::<ei::Touchscreen>() else {
                continue;
            };
            let slot = t.slot as usize;
            let (x, y) = region.point(t.x, t.y);
            match t.phase {
                Phase::Down => {
                    self.ids[slot] = self.next_id;
                    self.next_id = self.next_id.wrapping_add(1);
                    screen.down(self.ids[slot], x as f32, y as f32);
                    // The first few, so a "touch doesn't work" report shows
                    // whether they arrive and where they are sent.
                    if self.taps_logged < 5 {
                        self.taps_logged += 1;
                        tracing::info!(
                            "touch from the tablet at {:.0}%, {:.0}% → desktop ({x:.0}, {y:.0})",
                            t.x * 100.0,
                            t.y * 100.0
                        );
                    }
                }
                Phase::Move => screen.motion(self.ids[slot], x as f32, y as f32),
                Phase::Up => screen.up(self.ids[slot]),
            }
            // One frame per event: a finger can't go down and up in the same one.
            device.device().frame(self.connection.serial(), now_us());
        }
        self.flush();
    }
}

impl TouchInjector {
    /// Talk EI over `fd` (from `ConnectToEIS`) about the monitor `target`.
    /// The connection runs on its own thread (its event stream isn't `Send`)
    /// until every clone of the injector is dropped.
    pub(crate) async fn connect(fd: OwnedFd, target: Target) -> Result<Self, CaptureError> {
        let (tx, rx) = mpsc::channel::<Msg>(QUEUE);
        let (up_tx, up_rx) = oneshot::channel();
        std::thread::Builder::new()
            .name("setu-touch".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt.block_on(run(fd, target, rx, up_tx)),
                    Err(e) => {
                        let _ = up_tx.send(Err(eerr(e)));
                    }
                }
            })?;
        up_rx.await.map_err(eerr)??;
        Ok(TouchInjector { tx })
    }

    pub fn send(&self, t: Touch) {
        if t.phase == Phase::Move && self.tx.capacity() < RESERVE {
            return;
        }
        let _ = self.tx.try_send(Msg::Touch(t));
    }

    /// Lift every finger that is still down.
    pub fn release_all(&self) {
        let _ = self.tx.try_send(Msg::ReleaseAll);
    }
}

/// Turn queued messages into the events to send, keeping `down` current:
/// bad slots and positions are dropped, a move or lift without a finger down
/// is ignored, a second "down" lifts first, and only the newest of several
/// queued moves of a finger is sent.
fn plan(down: &mut [bool; SLOTS], batch: Vec<impl Into<Queued>>) -> Vec<Touch> {
    let mut out: Vec<Touch> = Vec::with_capacity(batch.len());
    for m in batch {
        let t = match m.into() {
            Queued::ReleaseAll => {
                for (slot, d) in down.iter_mut().enumerate() {
                    if std::mem::take(d) {
                        out.push(lift(slot as u32));
                    }
                }
                continue;
            }
            Queued::Touch(t) => t,
        };
        let slot = t.slot as usize;
        if slot >= SLOTS || !t.x.is_finite() || !t.y.is_finite() {
            continue;
        }
        let t = Touch {
            x: t.x.clamp(0.0, 1.0),
            y: t.y.clamp(0.0, 1.0),
            ..t
        };
        match t.phase {
            Phase::Down => {
                if down[slot] {
                    out.push(lift(t.slot));
                }
                down[slot] = true;
                out.push(t);
            }
            Phase::Move if down[slot] => match out.iter_mut().rev().find(|p| p.slot == t.slot) {
                Some(prev) if prev.phase == Phase::Move => *prev = t,
                _ => out.push(t),
            },
            Phase::Up if down[slot] => {
                down[slot] = false;
                out.push(t);
            }
            Phase::Move | Phase::Up => {}
        }
    }
    out
}

fn lift(slot: u32) -> Touch {
    Touch {
        phase: Phase::Up,
        slot,
        x: 0.0,
        y: 0.0,
    }
}

enum Queued {
    Touch(Touch),
    ReleaseAll,
}

impl From<Msg> for Queued {
    fn from(m: Msg) -> Self {
        match m {
            Msg::Touch(t) => Queued::Touch(t),
            Msg::ReleaseAll => Queued::ReleaseAll,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(phase: Phase, slot: u32, x: f64) -> Msg {
        Msg::Touch(Touch {
            phase,
            slot,
            x,
            y: 0.5,
        })
    }

    fn phases(v: &[Touch]) -> Vec<(Phase, u32)> {
        v.iter().map(|t| (t.phase, t.slot)).collect()
    }

    #[test]
    fn points_are_on_the_shared_monitor() {
        // The tablet screen right of a 1920 px laptop screen, at 150%.
        let r = Region {
            x: 1920.0,
            y: 0.0,
            width: 1280.0,
            height: 720.0,
        };
        assert_eq!(r.point(0.0, 0.0), (1920.0, 0.0));
        assert_eq!(r.point(1.0, 1.0), (3199.0, 719.0));
    }

    #[test]
    fn the_shared_monitor_is_picked_by_name_then_position() {
        let laptop = Region {
            x: 0.0,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        };
        let tablet = Region {
            x: 1920.0,
            y: 0.0,
            width: 1280.0,
            height: 720.0,
        };
        let regions = [(Some("eDP-1"), laptop), (Some("Virtual-1"), tablet)];
        let target = |name: Option<&str>, position| Target {
            name: name.map(String::from),
            position,
        };
        let got = |t: &Target| pick(t, &regions).map(|(_, r)| r);
        assert_eq!(got(&target(Some("Virtual-1"), Some((0, 0)))), Some(tablet));
        assert_eq!(got(&target(None, Some((1920, 0)))), Some(tablet));
        assert_eq!(got(&target(Some("HDMI-1"), Some((5, 5)))), None);
        assert_eq!(
            pick(&target(None, None), &regions[..1]).map(|(_, r)| r),
            Some(laptop)
        );
    }

    #[test]
    fn stray_events_are_ignored() {
        let mut down = [false; SLOTS];
        let out = plan(
            &mut down,
            vec![
                t(Phase::Move, 0, 0.1),
                t(Phase::Up, 0, 0.1),
                t(Phase::Down, 10, 0.1),
                t(Phase::Down, 1, f64::NAN),
            ],
        );
        assert!(out.is_empty());
    }

    #[test]
    fn queued_moves_collapse_per_finger() {
        let mut down = [false; SLOTS];
        let out = plan(
            &mut down,
            vec![
                t(Phase::Down, 0, 0.1),
                t(Phase::Down, 1, 0.9),
                t(Phase::Move, 0, 0.2),
                t(Phase::Move, 1, 0.8),
                t(Phase::Move, 0, 0.3),
                t(Phase::Up, 0, 0.3),
            ],
        );
        assert_eq!(
            phases(&out),
            [
                (Phase::Down, 0),
                (Phase::Down, 1),
                (Phase::Move, 0),
                (Phase::Move, 1),
                (Phase::Up, 0),
            ]
        );
        assert_eq!(out[2].x, 0.3);
        assert!(!down[0] && down[1]);
    }

    #[test]
    fn release_all_lifts_what_is_still_down() {
        let mut down = [false; SLOTS];
        plan(
            &mut down,
            vec![t(Phase::Down, 3, 0.1), t(Phase::Down, 5, 0.1)],
        );
        let out = plan(&mut down, vec![Msg::ReleaseAll]);
        assert_eq!(phases(&out), [(Phase::Up, 3), (Phase::Up, 5)]);
        assert!(plan(&mut down, vec![Msg::ReleaseAll]).is_empty());
    }

    #[test]
    fn positions_are_clamped_and_double_down_lifts() {
        let mut down = [false; SLOTS];
        let out = plan(
            &mut down,
            vec![t(Phase::Down, 0, 1.5), t(Phase::Down, 0, -1.0)],
        );
        assert_eq!(
            phases(&out),
            [(Phase::Down, 0), (Phase::Up, 0), (Phase::Down, 0)]
        );
        assert_eq!((out[0].x, out[2].x), (1.0, 0.0));
    }
}

/// The whole path against a stand-in compositor that lays out its touchscreen
/// the way cosmic-comp does: one region per monitor, named after it.
#[cfg(test)]
mod ei_tests {
    use super::*;
    use reis::eis;
    use reis::request::{DeviceCapability as Cap, EisRequest, EisRequestConverter};
    use std::sync::mpsc::{Receiver, Sender as Report, channel};
    use std::time::{Duration, Instant};

    #[derive(Debug, PartialEq)]
    enum Got {
        Ready,
        Down(f32, f32),
        Motion(f32, f32),
        Up,
    }

    fn serve(socket: UnixStream, report: Report<Got>) {
        socket.set_nonblocking(true).unwrap();
        let context = eis::Context::new(socket).unwrap();
        let mut handshaker = reis::handshake::EisHandshaker::new(&context, 1);
        let mut converter: Option<EisRequestConverter> = None;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match context.read() {
                // Nothing waiting yet.
                Ok(0) => std::thread::sleep(Duration::from_millis(2)),
                Ok(_) => {}
                Err(_) => return,
            }
            while let Some(result) = context.pending_request() {
                let reis::PendingRequestResult::Request(request) = result else {
                    panic!("bad request from the client");
                };
                if let Some(c) = converter.as_mut() {
                    c.handle_request(request).unwrap();
                } else if let Some(resp) = handshaker.handle_request(request).unwrap() {
                    let c = EisRequestConverter::new(&context, resp, 1);
                    let _ = c.handle().add_seat(Some("default"), Cap::Touch.into());
                    converter = Some(c);
                }
            }
            let Some(c) = converter.as_mut() else {
                let _ = context.flush();
                continue;
            };
            while let Some(request) = c.next_request() {
                let got = match request {
                    EisRequest::Bind(bind) => {
                        let device = bind.seat.add_device(
                            Some("virtual touch"),
                            eis::device::DeviceType::Virtual,
                            Cap::Touch.into(),
                            |d| {
                                let d = d.device();
                                d.region_mapping_id("eDP-1");
                                d.region(0, 0, 1920, 1080, 1.0);
                                d.region_mapping_id("Virtual-1");
                                d.region(1920, 0, 1280, 720, 1.5);
                            },
                        );
                        device.resumed();
                        continue;
                    }
                    EisRequest::DeviceStartEmulating(_) => Got::Ready,
                    EisRequest::TouchDown(t) => Got::Down(t.x, t.y),
                    EisRequest::TouchMotion(t) => Got::Motion(t.x, t.y),
                    EisRequest::TouchUp(_) => Got::Up,
                    _ => continue,
                };
                let _ = report.send(got);
            }
            let _ = context.flush();
        }
    }

    fn next(rx: &Receiver<Got>) -> Got {
        rx.recv_timeout(Duration::from_secs(5))
            .expect("nothing arrived at the compositor")
    }

    #[tokio::test]
    async fn touches_land_on_the_shared_monitor() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (report, rx) = channel();
        std::thread::spawn(move || serve(theirs, report));
        let target = Target {
            name: Some("Virtual-1".into()),
            position: Some((1920, 0)),
        };
        let injector = TouchInjector::connect(ours.into(), target).await.unwrap();
        assert_eq!(next(&rx), Got::Ready);

        let touch = |phase, x, y| Touch {
            phase,
            slot: 0,
            x,
            y,
        };
        injector.send(touch(Phase::Down, 0.0, 0.0));
        assert_eq!(next(&rx), Got::Down(1920.0, 0.0));
        injector.send(touch(Phase::Move, 1.0, 1.0));
        assert_eq!(next(&rx), Got::Motion(1920.0 + 1279.0, 719.0));
        // Never lifted by the tablet: releasing does it.
        injector.release_all();
        assert_eq!(next(&rx), Got::Up);
    }
}
