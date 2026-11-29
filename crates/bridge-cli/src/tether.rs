//! Find the USB-tethering link and announce the host on it.
//!
//! With Android USB tethering the phone/tablet is the router and the laptop
//! gets a DHCP address that changes between plugs. So instead of asking the
//! user for an IP, the host
//!  1. waits for a tethering interface (USB network drivers below, or a
//!     usb*/rndis*/enx* name) to get an IPv4 address,
//!  2. listens on that address only (never 0.0.0.0, see SECURITY.md), and
//!  3. broadcasts a small UDP beacon on that link's subnet once a second, so
//!     the app knows a computer is there, and
//!  4. dials the tablet (the link's gateway) once a second. Android sends an
//!     app's *outgoing* connections over its default network (Wi-Fi) even
//!     for the tethering subnet, so the app listens and the host connects;
//!     incoming connections on the tethering link work.
//!
//! Beacon (UDP, port [`BEACON_PORT`]): ASCII `SETU1 <tcp-port> <hostname>`.
//! It goes only to the tethering subnet's broadcast address.

use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;
use tokio::net::UdpSocket;
use tracing::{debug, warn};

pub const BEACON_PORT: u16 = 7879;
const USB_NET_DRIVERS: &[&str] = &["rndis_host", "cdc_ncm", "cdc_ether", "ipheth", "cdc_eem"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub iface: String,
    pub addr: Ipv4Addr,
    pub prefix: u8,
}

impl Link {
    pub fn broadcast(&self) -> Ipv4Addr {
        let mask = if self.prefix == 0 {
            0
        } else {
            u32::MAX << (32 - u32::from(self.prefix))
        };
        Ipv4Addr::from(u32::from(self.addr) | !mask)
    }
}

/// All interfaces with an IPv4 address, from `ip -o -4 addr`.
pub fn ipv4_links() -> Vec<Link> {
    let Ok(out) = std::process::Command::new("ip")
        .args(["-o", "-4", "addr", "show"])
        .output()
    else {
        return vec![];
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            // "3: enx9e2d… inet 10.71.55.219/24 brd … scope global …"
            let mut it = l.split_whitespace();
            let iface = it.nth(1)?.to_string();
            let cidr = it.skip_while(|t| *t != "inet").nth(1)?;
            let (a, p) = cidr.split_once('/')?;
            Some(Link {
                iface,
                addr: a.parse().ok()?,
                prefix: p.parse().ok()?,
            })
        })
        .collect()
}

pub fn is_usb_tether(iface: &str) -> bool {
    let driver = std::fs::read_link(format!("/sys/class/net/{iface}/device/driver"))
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    if let Some(d) = driver {
        return USB_NET_DRIVERS.contains(&d.as_str());
    }
    iface.starts_with("usb") || iface.starts_with("rndis") || iface.starts_with("enx")
}

pub fn find_tether() -> Option<Link> {
    ipv4_links().into_iter().find(|l| is_usb_tether(&l.iface))
}

/// Poll until a tethering link with an address appears.
pub async fn wait_for_tether() -> Link {
    let mut told = false;
    loop {
        if let Some(l) = find_tether() {
            return l;
        }
        if !told {
            tracing::info!(
                "waiting for the tablet: connect the USB cable and turn on USB tethering on the tablet"
            );
            told = true;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// The tablet's address on the link: with Android USB tethering the tablet
/// is the DHCP server and default gateway of this interface.
pub fn peer_of(link: &Link) -> Option<Ipv4Addr> {
    let out = std::process::Command::new("ip")
        .args(["-4", "route", "show", "dev", &link.iface])
        .output()
        .ok()?;
    let via = String::from_utf8_lossy(&out.stdout).lines().find_map(|l| {
        let mut w = l.split_whitespace();
        (w.next()? == "default" && w.next()? == "via")
            .then(|| w.next()?.parse().ok())
            .flatten()
    });
    // No default route on the link (e.g. the DHCP client skipped it): use
    // the only other machine we've talked to on it.
    via.or_else(|| {
        let out = std::process::Command::new("ip")
            .args(["-4", "neigh", "show", "dev", &link.iface])
            .output()
            .ok()?;
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.contains("FAILED"))
            .find_map(|l| l.split_whitespace().next()?.parse().ok())
            .filter(|ip| *ip != link.addr)
    })
}

/// True while `link` still exists with the same address.
pub fn still_up(link: &Link) -> bool {
    ipv4_links().iter().any(|l| l == link)
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "linux".into())
}

/// Broadcast the beacon on `link` every second until the task is dropped.
pub async fn beacon(link: Link, tcp_port: u16) {
    let sock = match UdpSocket::bind(SocketAddrV4::new(link.addr, 0)).await {
        Ok(s) => s,
        Err(e) => {
            warn!("beacon disabled: {e}");
            return;
        }
    };
    if let Err(e) = sock.set_broadcast(true) {
        warn!("beacon disabled: {e}");
        return;
    }
    let msg = format!("SETU1 {tcp_port} {}", hostname());
    let to = SocketAddr::V4(SocketAddrV4::new(link.broadcast(), BEACON_PORT));
    loop {
        if let Err(e) = sock.send_to(msg.as_bytes(), to).await {
            debug!("beacon send failed: {e}");
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broadcast_address() {
        let l = Link {
            iface: "x".into(),
            addr: "10.71.55.219".parse().unwrap(),
            prefix: 24,
        };
        assert_eq!(l.broadcast(), "10.71.55.255".parse::<Ipv4Addr>().unwrap());
        let l = Link { prefix: 28, ..l };
        assert_eq!(l.broadcast(), "10.71.55.223".parse::<Ipv4Addr>().unwrap());
    }
}
