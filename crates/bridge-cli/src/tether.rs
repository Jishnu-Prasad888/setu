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
            // "3: enx… inet 192.0.2.10/24 brd … scope global …"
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

/// Route metric for the tethering link: far behind Wi-Fi (600) and
/// Ethernet (100) in NetworkManager's defaults.
const TETHER_ROUTE_METRIC: u32 = 30000;

/// Metrics of the default routes (IPv4 and IPv6) that go out through `iface`.
fn default_route_metrics(iface: &str) -> Vec<u32> {
    let mut out = vec![];
    for fam in ["-4", "-6"] {
        let Ok(o) = std::process::Command::new("ip")
            .args([fam, "route", "show", "default", "dev", iface])
            .output()
        else {
            continue;
        };
        out.extend(parse_metrics(&String::from_utf8_lossy(&o.stdout)));
    }
    out
}

fn parse_metrics(routes: &str) -> Vec<u32> {
    routes
        .lines()
        .filter(|l| l.starts_with("default"))
        .map(|l| {
            let mut w = l.split_whitespace();
            w.by_ref().find(|t| *t == "metric");
            w.next().and_then(|m| m.parse().ok()).unwrap_or(0)
        })
        .collect()
}

/// Keep this computer's internet on its own network.
///
/// Android USB tethering makes the tablet the link's default gateway, and
/// NetworkManager prefers wired links over Wi-Fi, so the computer would send
/// all its traffic through a tablet that often has no internet. We move the
/// link's routes to the back (the route stays: it is how we find the
/// tablet). `nmcli device modify` changes only the live connection: nothing
/// is saved, no password is needed, and it is forgotten on unplug.
///
/// Returns true if the routes were changed (the link may blink briefly).
pub fn keep_internet_off(link: &Link) -> bool {
    let metrics = default_route_metrics(&link.iface);
    if !metrics.iter().any(|&m| m < TETHER_ROUTE_METRIC) {
        return false;
    }
    let m = TETHER_ROUTE_METRIC.to_string();
    let res = std::process::Command::new("nmcli")
        .args([
            "device",
            "modify",
            &link.iface,
            "ipv4.route-metric",
            &m,
            "ipv6.route-metric",
            &m,
        ])
        .stdin(std::process::Stdio::null())
        .output();
    match res {
        Ok(o)
            if o.status.success()
                && !default_route_metrics(&link.iface)
                    .iter()
                    .any(|&m| m < TETHER_ROUTE_METRIC) =>
        {
            tracing::info!(
                "keeping this computer's internet on its own network; {} is used only for Setu",
                link.iface
            );
            true
        }
        other => {
            let why = match other {
                Ok(o) if o.status.success() => "the route did not change".to_string(),
                Ok(o) => String::from_utf8_lossy(&o.stderr).trim().to_string(),
                Err(e) => e.to_string(),
            };
            warn!(
                "the tablet link {} is now this computer's internet route, so websites may stop \
                 loading while it is plugged in, and setu could not change that ({why}). \
                 Give {} a route metric above your Wi-Fi's in your network settings.",
                link.iface, link.iface
            );
            false
        }
    }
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
    fn route_metrics() {
        let v4 = "default via 192.0.2.1 dev enx0 proto dhcp src 192.0.2.10 metric 100 \n";
        assert_eq!(parse_metrics(v4), vec![100]);
        let v6 = "default via fe80::1 dev enx0 proto ra metric 30000 pref medium\n";
        assert_eq!(parse_metrics(v6), vec![30000]);
        assert_eq!(parse_metrics("default via 192.0.2.1 dev enx0\n"), vec![0]);
        assert!(parse_metrics("").is_empty());
    }

    #[test]
    fn broadcast_address() {
        let l = Link {
            iface: "x".into(),
            addr: "192.0.2.219".parse().unwrap(),
            prefix: 24,
        };
        assert_eq!(l.broadcast(), "192.0.2.255".parse::<Ipv4Addr>().unwrap());
        let l = Link { prefix: 28, ..l };
        assert_eq!(l.broadcast(), "192.0.2.223".parse::<Ipv4Addr>().unwrap());
    }
}
