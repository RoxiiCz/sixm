//! Servers on this PC or in this home. The server list gives a home server's
//! internet address, and most routers do not lead that address back in from
//! inside, so people could not join the very server they had started. A game
//! asks around its own network first:
//!
//! - `sixm-near?1 <what>` goes to this PC and the local network, on a few UDP
//!   ports. `<what>` is a certificate's fingerprint or code, an address it is
//!   known by, or `*` (every server, for the server browser).
//! - A server that is meant answers `sixm-near!1 {...}`: its [`Listed`] entry,
//!   whose port is the one to join at the address the answer came from.
//!
//! Only private addresses are answered, and an answer proves nothing: a join
//! still checks the server's certificate against the fingerprint. A join by
//! address alone has no fingerprint to check, so it takes an answer only from
//! this PC ([`may_join`]).

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::list::{Listed, Listing};

/// A server takes the first of these that is free, so several can run on one PC.
const PORTS: std::ops::RangeInclusive<u16> = 30_111..=30_118;
const ASK: &str = "sixm-near?1 ";
const ANSWER: &str = "sixm-near!1 ";
/// How long answers are waited for; one from this PC ends the wait at once.
const WAIT: Duration = Duration::from_millis(300);
/// One datagram, whatever the network.
const MOST: usize = 1200;

/// Whether `ip` is this PC or on a home network.
pub fn is_private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

/// What a server answers with: kept up to date by whoever runs it.
#[derive(Clone, Default)]
pub struct About(Arc<Mutex<Inner>>);

#[derive(Default)]
struct Inner {
    /// Fingerprint and ready-to-send datagram for each mode.
    entries: Vec<(String, Arc<str>)>,
    /// Addresses it is reached at from outside (`1.2.3.4:30120`).
    known: Vec<String>,
}

impl About {
    /// Each of `listings` with its key (one, or free roam and story mode
    /// apart), joined on `port` here.
    pub fn set(&self, listings: &[(Listing, String)], port: u16) {
        // Prepare each reply once per heartbeat, outside the lock.
        let entries = listings
            .iter()
            .filter_map(|(l, key)| Some((l.fingerprint.clone(), packet(l, key, port)?)))
            .collect();
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entries = entries;
    }

    pub fn known_as(&self, address: &str) {
        let mut i = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !i.known.iter().any(|k| k == address) {
            i.known.push(address.to_owned());
        }
    }

    fn answers(&self, what: &str) -> Vec<Arc<str>> {
        let i = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let all = what == "*" || i.known.iter().any(|k| k.eq_ignore_ascii_case(what));
        i.entries
            .iter()
            .filter(|(fingerprint, _)| all || crate::meet::means(what, fingerprint))
            .map(|(_, packet)| Arc::clone(packet))
            .collect()
    }
}

/// A LAN reply borrows the roster for this heartbeat. The address comes from
/// the datagram, and older readers already default a missing description.
#[derive(serde::Serialize)]
struct Reply<'a> {
    name: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    description: &'a str,
    tags: &'a [String],
    port: u16,
    players: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    player_count: Option<u32>,
    max_players: u32,
    fingerprint: &'a str,
    version: u32,
    key: &'a str,
    join: &'static str,
    seen: u64,
}

fn packet(listing: &Listing, key: &str, port: u16) -> Option<Arc<str>> {
    let mut reply = Reply {
        name: &listing.name,
        description: &listing.description,
        tags: &listing.tags,
        port,
        players: &listing.players,
        player_count: listing.count_for(listing.players.len()),
        max_players: listing.max_players,
        fingerprint: &listing.fingerprint,
        version: listing.version,
        key,
        join: "",
        seen: 0,
    };
    // Stop serializing as soon as a packet fills, even for a huge roster.
    let mut buffer = [0; MOST];
    buffer[..ANSWER.len()].copy_from_slice(ANSWER.as_bytes());
    let encode = |reply: &Reply, buffer: &mut [u8]| {
        let mut space = &mut buffer[ANSWER.len()..];
        serde_json::to_writer(&mut space, reply).ok()?;
        Some(MOST - space.len())
    };
    let len = encode(&reply, &mut buffer)
        .or_else(|| {
            if reply.description.is_empty() {
                return None;
            }
            reply.description = "";
            encode(&reply, &mut buffer)
        })
        .or_else(|| {
            // Keep the largest prefix of complete names, accounting for JSON
            // escapes and separators. Only a shortened roster needs the count.
            let players = reply.players;
            reply.player_count = listing.count_for(0);
            reply.players = &[];
            let base = encode(&reply, &mut buffer)?;
            let mut space = &mut buffer[base..];
            let mut kept = 0;
            for name in players {
                if kept != 0 {
                    let Some(rest) = space.get_mut(1..) else {
                        break;
                    };
                    space = rest;
                }
                if serde_json::to_writer(&mut space, name).is_err() {
                    break;
                }
                kept += 1;
            }
            reply.players = &players[..kept];
            reply.player_count = listing.count_for(kept);
            encode(&reply, &mut buffer)
        })?;
    std::str::from_utf8(&buffer[..len]).ok().map(Arc::from)
}

/// Answers for a server that listens on `ip`, until the runtime ends. False: no
/// port was free, so it is found by address only.
pub async fn answer(ip: IpAddr, about: About) -> bool {
    for port in PORTS {
        let Ok(socket) = tokio::net::UdpSocket::bind((ip, port)).await else { continue };
        tokio::spawn(async move {
            let mut buf = [0u8; 512];
            loop {
                // An error is a past answer that found no one: go on.
                let Ok((n, from)) = socket.recv_from(&mut buf).await else {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    continue;
                };
                let Some(what) = std::str::from_utf8(&buf[..n]).ok().and_then(|t| t.strip_prefix(ASK)) else { continue };
                if !is_private(from.ip()) {
                    continue;
                }
                for text in about.answers(what.trim()) {
                    let _ = socket.send_to(text.as_bytes(), from).await;
                }
            }
        });
        return true;
    }
    false
}

/// This PC's home-network addresses, the one that leads out first, each with
/// its network's broadcast address.
fn networks() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    let mut all = interfaces();
    // No packet is sent: it only picks the way out (a documentation address).
    if let Ok(s) = UdpSocket::bind("0.0.0.0:0")
        && s.connect("192.0.2.1:9").is_ok()
        && let Ok(SocketAddr::V4(a)) = s.local_addr()
    {
        let out = *a.ip();
        match all.iter().position(|(a, _)| *a == out) {
            Some(i) => all.swap(0, i),
            None => {
                let [a, b, c, _] = out.octets();
                all.insert(0, (out, Ipv4Addr::new(a, b, c, 255)));
            }
        }
    }
    all.retain(|(a, _)| a.is_private());
    all
}

/// This PC's home-network addresses, the one that leads out first.
pub fn own_addresses() -> Vec<Ipv4Addr> {
    networks().into_iter().map(|(a, _)| a).collect()
}

#[cfg(windows)]
fn interfaces() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetIpAddrTable(table: *mut u32, size: *mut u32, sorted: i32) -> u32;
    }
    // A count, then rows of six: address, interface, mask, and three unused.
    let mut table = vec![0u32; 1 + 6 * 64];
    let mut size = (table.len() * 4) as u32;
    // SAFETY: `size` is the buffer's, and no more than that is written.
    if unsafe { GetIpAddrTable(table.as_mut_ptr(), &mut size, 0) } != 0 {
        return Vec::new();
    }
    let rows = (table[0] as usize).min(64);
    table[1..]
        .chunks_exact(6)
        .take(rows)
        .map(|r| {
            let (a, mask) = (r[0].to_ne_bytes(), r[2].to_ne_bytes());
            (Ipv4Addr::from(a), Ipv4Addr::from(std::array::from_fn::<u8, 4, _>(|i| a[i] | !mask[i])))
        })
        .collect()
}

#[cfg(not(windows))]
fn interfaces() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    Vec::new()
}

/// The servers near that answer to `what`, each with `join` filled in. Blocks
/// for about [`WAIT`] at most.
pub fn ask(what: &str) -> Vec<Listed> {
    let mut found: Vec<Listed> = Vec::new();
    let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else { return found };
    let _ = socket.set_broadcast(true);
    // Windows stretches short read timeouts to half a second: looked at often
    // instead.
    if socket.set_nonblocking(true).is_err() {
        return found;
    }
    let text = format!("{ASK}{what}");
    let send = |ip: Ipv4Addr| {
        for port in PORTS {
            let _ = socket.send_to(text.as_bytes(), (ip, port));
        }
    };
    let began = Instant::now();
    send(Ipv4Addr::LOCALHOST);
    let mut asked_home = false;
    let mut buf = [0u8; 2048];
    while began.elapsed() < WAIT {
        // This PC first: one here answers before the rest need asking.
        if !asked_home && (what == "*" || began.elapsed() >= Duration::from_millis(40)) {
            asked_home = true;
            send(Ipv4Addr::BROADCAST);
            // That takes one way out only: each home network's own too.
            for (_, all) in networks() {
                send(all);
            }
        }
        let (n, from) = match socket.recv_from(&mut buf) {
            Ok(r) => r,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::WouldBlock {
                    std::thread::sleep(Duration::from_millis(2));
                }
                // Any other is how Windows tells that a port had no one.
                continue;
            }
        };
        let answer = std::str::from_utf8(&buf[..n]).ok().and_then(|t| t.strip_prefix(ANSWER));
        let Some(mut s) = answer.and_then(|t| serde_json::from_str::<Listed>(t).ok()) else { continue };
        if !is_private(from.ip()) {
            continue;
        }
        s.join = SocketAddr::new(from.ip(), s.listing.port).to_string();
        let here = from.ip().is_loopback();
        match found.iter_mut().find(|f| f.listing.fingerprint == s.listing.fingerprint && f.key == s.key) {
            // Heard from twice: this PC's own address is the surest.
            Some(f) if here => *f = s,
            Some(_) => {}
            None => found.push(s),
        }
        if here && what != "*" {
            break;
        }
    }
    found
}

/// Whether a join may go to `found`, an answer to [`ask`]. Named by its
/// certificate or code (`named`), it is joined with that certificate pinned,
/// so any answer that names it will do. Asked for by address alone, nothing
/// is checked at the join, and anyone on the network may answer: only a
/// server on this PC is taken then.
pub(crate) fn may_join(named: Option<&str>, found: &Listed) -> bool {
    match named {
        Some(w) => crate::meet::means(w, &found.listing.fingerprint),
        None => found.join.parse::<SocketAddr>().is_ok_and(|a| a.ip().to_canonical().is_loopback()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_join_by_address_alone_takes_only_a_server_on_this_pc() {
        let found = |join: &str| Listed {
            listing: Listing { fingerprint: "ab".repeat(32), ..Default::default() },
            key: String::new(),
            join: join.into(),
            seen: 0,
        };
        // Anyone in the home (or the café) can answer an address.
        assert!(!may_join(None, &found("192.168.1.20:30120")));
        assert!(!may_join(None, &found("not an address")));
        assert!(may_join(None, &found("127.0.0.1:30120")));
        assert!(may_join(None, &found("[::1]:30120")));
        // Named by its certificate, it is joined with that certificate pinned.
        assert!(may_join(Some(&"AB".repeat(32)), &found("192.168.1.20:30120")));
        assert!(!may_join(Some(&"cd".repeat(32)), &found("127.0.0.1:30120")));
    }

    fn about(name: &str, fp: &str) -> About {
        let a = About::default();
        a.set(&[(Listing { name: name.into(), fingerprint: fp.repeat(32), max_players: 8, version: 11, ..Default::default() }, fp.repeat(32))], 4000);
        a
    }

    #[test]
    fn a_server_here_is_found_by_certificate_address_and_browsing() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (one, two) = (about("one", "a7"), about("two", "b8"));
        one.known_as("203.0.113.9:30120");
        // Loopback only: this PC asks itself first, and a wider listener makes Windows prompt for the firewall.
        let any = IpAddr::from(Ipv4Addr::LOCALHOST);
        let up = rt.block_on(async { (answer(any, one).await, answer(any, two).await) });
        assert_eq!(up, (true, true), "two on one PC");
        let began = Instant::now();
        let f = ask(&"A7".repeat(32));
        assert_eq!(f.iter().map(|s| (s.listing.name.as_str(), s.join.as_str())).collect::<Vec<_>>(), [("one", "127.0.0.1:4000")]);
        assert!(began.elapsed() < WAIT, "one on this PC is not waited for");
        assert_eq!(ask("203.0.113.9:30120")[0].listing.name, "one");
        assert!(ask(&"c9".repeat(32)).is_empty() && ask("203.0.113.9:1").is_empty());
        let mut all: Vec<_> = ask("*").into_iter().map(|s| s.listing.name).filter(|n| n == "one" || n == "two").collect();
        all.sort();
        assert_eq!(all, ["one", "two"]);
    }

    #[test]
    fn a_short_roster_keeps_its_total_and_only_whole_names() {
        let mut l = Listing {
            name: "local".into(),
            description: "d".repeat(MOST),
            players: vec!["a\"\\\n東京".into(); 256],
            fingerprint: "ab".repeat(32),
            max_players: 256,
            ..Default::default()
        };
        let text = packet(&l, "k", 4).unwrap();
        assert!(text.len() <= MOST);
        let parsed: Listed = serde_json::from_str(text.strip_prefix(ANSWER).unwrap()).unwrap();
        let got = parsed.listing;
        assert_eq!(got.occupancy(), 256);
        assert!(got.description.is_empty());
        assert!(!got.players.is_empty() && got.players.len() < 256);
        assert_eq!(got.players, l.players[..got.players.len()]);
        assert!(text.len() + 1 + serde_json::to_vec(&l.players[0]).unwrap().len() > MOST);

        l.players[0] = "x".repeat(MOST);
        let text = packet(&l, "k", 4).unwrap();
        let parsed: Listed = serde_json::from_str(text.strip_prefix(ANSWER).unwrap()).unwrap();
        assert!(parsed.listing.players.is_empty());
        assert_eq!(parsed.listing.occupancy(), 256);
        l.name = "x".repeat(MOST);
        assert!(packet(&l, "k", 4).is_none());
    }

    #[test]
    fn a_heartbeat_replaces_every_reply_and_small_rosters_need_no_count() {
        let a = about("first", "ab");
        let old = a.answers("*").pop().unwrap();
        let mut l = Listing {
            name: "second".into(),
            description: "description".into(),
            tags: vec!["test".into()],
            address: Some("host".into()),
            port: 1,
            players: vec!["p".into()],
            fingerprint: "cd".repeat(32),
            version: 11,
            max_players: 8,
            ..Default::default()
        };
        a.set(&[(l.clone(), "k".into())], 4);
        assert!(a.answers(&"ab".repeat(32)).is_empty());
        let text = a.answers(&l.fingerprint).pop().unwrap();
        assert_ne!(old, text);
        assert!(!text.contains("player_count"));
        let parsed: Listed = serde_json::from_str(text.strip_prefix(ANSWER).unwrap()).unwrap();
        l.port = 4;
        l.address = None;
        assert_eq!(parsed.listing, l);
        assert_eq!(parsed.listing.occupancy(), 1);
        assert_eq!(parsed.key, "k");
        a.set(&[], 4);
        assert!(a.answers("*").is_empty());
    }

    #[test]
    fn an_answer_fits_one_datagram() {
        let a = About::default();
        let l = Listing { name: "n".into(), description: "d".repeat(300), players: vec!["p".repeat(32); 200], fingerprint: "ab".repeat(32), ..Default::default() };
        a.set(&[(l, "k".into())], 1);
        let got = a.answers("*");
        assert!(got.len() == 1 && got[0].len() <= MOST);
        let private = |a: &str| is_private(a.parse().unwrap());
        assert!(private("192.168.1.4") && private("::ffff:10.0.0.1") && !private("8.8.8.8"));
    }
}
