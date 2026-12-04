//! Finding devices: LocalSend multicasts a small JSON "who's there?" to 224.0.0.167:53317;
//! others answer (by HTTP register, or by multicast when that fails).

use crate::proto::{Info, Peer, GROUP, PORT};
use socket2::{Domain, Protocol, Socket, Type};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

/// IPv4 addresses of the network interfaces that are up (not loopback).
fn local_addrs() -> Vec<Ipv4Addr> {
    let out = dusk_core::sys::output("ip", &["-4", "-o", "addr", "show", "up"]);
    out.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let _idx = f.next()?;
            let name = f.next()?;
            if name == "lo" {
                return None;
            }
            let i = l.find(" inet ")?;
            l[i + 6..].split(['/', ' ']).next()?.parse().ok()
        })
        .collect()
}

/// The multicast socket, shared with other LocalSend listeners on this machine.
pub fn socket() -> std::io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    s.set_reuse_port(true)?;
    s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, PORT)).into())?;
    let u: UdpSocket = s.into();
    let mut joined = false;
    for a in local_addrs() {
        joined |= u.join_multicast_v4(&GROUP, &a).is_ok();
    }
    if !joined {
        u.join_multicast_v4(&GROUP, &Ipv4Addr::UNSPECIFIED)?;
    }
    let _ = u.set_multicast_loop_v4(false);
    Ok(u)
}

/// Multicast our info (on every interface).
pub fn announce(u: &UdpSocket, me: &Info, first: bool) {
    let mut i = me.clone();
    i.announce = Some(first);
    let Ok(msg) = serde_json::to_vec(&i) else {
        return;
    };
    let addrs = local_addrs();
    if addrs.is_empty() {
        let _ = u.send_to(&msg, (GROUP, PORT));
        return;
    }
    // send out of each interface in turn (Wi-Fi and Ethernet both)
    let s = socket2::SockRef::from(u);
    for a in addrs {
        let _ = s.set_multicast_if_v4(&a);
        let _ = u.send_to(&msg, (GROUP, PORT));
    }
}

/// One datagram → the device it came from (not us).
pub fn parse(buf: &[u8], from: SocketAddr, me: &Info) -> Option<(Peer, bool)> {
    let i: Info = serde_json::from_slice(buf).ok()?;
    if i.fingerprint == me.fingerprint || i.alias.is_empty() {
        return None;
    }
    Some((Peer::from_info(&i, from.ip().to_string()), i.announce == Some(true)))
}
