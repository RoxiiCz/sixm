//! The UDP socket games and servers speak QUIC over, with two things beside
//! it on the same port (a router ties what it lets in to the port it saw):
//!
//! - asking a STUN server which address and port the router gives us outside
//!   ([`Shared::outside`]);
//! - knocking: a small datagram to someone who is about to connect, after
//!   which our router lets theirs in ([`Shared::knock`]).
//!
//! Neither kind looks like QUIC (the top bit and the "fixed" bit are clear),
//! and neither is passed on to it.

use std::collections::HashSet;
use std::io::{self, IoSliceMut};
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
#[path = "udp_transport.rs"]
mod transport;
pub(crate) use transport::refused;
use tokio::sync::broadcast;

const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];
const KNOCK: &[u8] = b"\x07sixm-knock";

#[derive(Clone, Debug)]
pub enum Heard {
    /// A STUN server's answer to the request numbered so.
    Outside([u8; 12], SocketAddr),
    /// Someone's knock got in.
    Knock(SocketAddr),
}

#[derive(Debug)]
pub struct Shared {
    quic: Arc<dyn AsyncUdpSocket>,
    raw: std::net::UdpSocket,
    heard: broadcast::Sender<Heard>,
    /// For tests: a home router's manners. Only whoever was written to first
    /// gets in.
    router: Option<Mutex<HashSet<SocketAddr>>>,
}

impl Shared {
    /// Takes `socket` over (within a Tokio runtime). `router`: behave as if
    /// behind one (see the field).
    pub fn new(socket: std::net::UdpSocket, router: bool) -> io::Result<Arc<Shared>> {
        let force = std::env::var_os("SIXM_PLAIN_UDP").as_deref() == Some(std::ffi::OsStr::new("1"));
        Self::open(socket, router, force)
    }

    fn open(socket: std::net::UdpSocket, router: bool, force: bool) -> io::Result<Arc<Shared>> {
        let (quic, raw) = transport::Transport::open(socket, force, |s| quinn::udp::UdpSocketState::new(s.into()))?;
        let quic = Arc::new(quic);
        Ok(Arc::new(Shared { quic, raw, heard: broadcast::channel(64).0, router: router.then(Mutex::default) }))
    }

    /// A QUIC endpoint on it.
    pub fn endpoint(self: &Arc<Self>, server: Option<quinn::ServerConfig>) -> io::Result<quinn::Endpoint> {
        quinn::Endpoint::new_with_abstract_socket(quinn::EndpointConfig::default(), server, self.clone(), Arc::new(quinn::TokioRuntime))
    }

    pub fn listen(&self) -> broadcast::Receiver<Heard> {
        self.heard.subscribe()
    }

    fn wrote_to(&self, to: SocketAddr) {
        if let Some(r) = &self.router {
            r.lock().unwrap_or_else(PoisonError::into_inner).insert(to);
        }
    }

    fn send(&self, what: &[u8], to: SocketAddr) {
        self.wrote_to(to);
        // Lost is lost: everything sent here is sent more than once.
        let _ = self.raw.send_to(what, to);
    }

    pub fn knock(&self, at: SocketAddr) {
        self.send(KNOCK, at);
    }

    /// The addresses we have outside, as each of the STUN `servers` that
    /// answered saw it. All the same: the router keeps one for everyone.
    pub async fn outside(&self, servers: &[String]) -> Vec<SocketAddr> {
        let mut heard = self.listen();
        let mut to: Vec<(SocketAddr, [u8; 12])> = Vec::new();
        for s in servers {
            let found = tokio::time::timeout(Duration::from_secs(2), tokio::net::lookup_host(s.as_str())).await;
            if let Ok(Ok(mut all)) = found
                && let Some(at) = all.find(SocketAddr::is_ipv4)
            {
                let mut n = [0u8; 12];
                let _ = ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut n);
                to.push((at, n));
            }
        }
        let mut found = Vec::new();
        for wait in [200, 400, 800] {
            for (at, n) in &to {
                let mut ask = vec![0, 1, 0, 0];
                ask.extend(COOKIE);
                ask.extend(n);
                self.send(&ask, *at);
            }
            let until = tokio::time::Instant::now() + Duration::from_millis(wait);
            while !to.is_empty() {
                match tokio::time::timeout_at(until, heard.recv()).await {
                    Ok(Ok(Heard::Outside(n, at))) => {
                        if let Some(i) = to.iter().position(|(_, m)| *m == n) {
                            to.remove(i);
                            found.push(at);
                        }
                    }
                    Ok(Ok(_) | Err(broadcast::error::RecvError::Lagged(_))) => {}
                    Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => break,
                }
            }
            if to.is_empty() {
                break;
            }
        }
        found
    }

    /// Takes our own kinds of datagram out of what came in.
    fn sort(&self, data: &[u8], meta: &mut RecvMeta) {
        if let Some(r) = &self.router
            && !r.lock().unwrap_or_else(PoisonError::into_inner).contains(&meta.addr)
        {
            meta.len = 0;
            return;
        }
        // Ours are small and come alone.
        if data.first().is_none_or(|b| b & 0xc0 != 0) {
            return;
        }
        if data.starts_with(KNOCK) {
            let _ = self.heard.send(Heard::Knock(meta.addr));
            meta.len = 0;
        } else if let Some((n, at)) = answer(data) {
            let _ = self.heard.send(Heard::Outside(n, at));
            meta.len = 0;
        }
    }
}

/// A STUN answer's number and the address in it.
fn answer(d: &[u8]) -> Option<([u8; 12], SocketAddr)> {
    if d.len() < 20 || d[..2] != [1, 1] || d[4..8] != COOKIE {
        return None;
    }
    let mut rest = &d[20..];
    while rest.len() >= 4 {
        let (kind, len) = (u16::from_be_bytes([rest[0], rest[1]]), usize::from(u16::from_be_bytes([rest[2], rest[3]])));
        let value = rest.get(4..4 + len)?;
        // XOR-MAPPED-ADDRESS, IPv4: hidden with the cookie.
        if kind == 0x0020 && len == 8 && value[1] == 1 {
            let port = u16::from_be_bytes([value[2] ^ COOKIE[0], value[3] ^ COOKIE[1]]);
            let ip = Ipv4Addr::from(std::array::from_fn::<u8, 4, _>(|i| value[4 + i] ^ COOKIE[i]));
            return Some((d[8..20].try_into().ok()?, SocketAddr::from((ip, port))));
        }
        rest = rest.get(4 + len.next_multiple_of(4)..)?;
    }
    None
}

impl AsyncUdpSocket for Shared {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.quic.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        self.wrote_to(transmit.destination);
        self.quic.try_send(transmit)
    }

    fn poll_recv(&self, cx: &mut Context, bufs: &mut [IoSliceMut<'_>], meta: &mut [RecvMeta]) -> Poll<io::Result<usize>> {
        let got = std::task::ready!(self.quic.poll_recv(cx, bufs, meta))?;
        for (b, m) in bufs.iter().zip(meta.iter_mut()).take(got) {
            self.sort(&b[..m.len], m);
        }
        Poll::Ready(Ok(got))
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.quic.local_addr()
    }

    fn max_transmit_segments(&self) -> usize {
        self.quic.max_transmit_segments()
    }

    fn max_receive_segments(&self) -> usize {
        self.quic.max_receive_segments()
    }

    fn may_fragment(&self) -> bool {
        self.quic.may_fragment()
    }
}

/// A STUN server on this PC, for tests: answers with the address it sees
/// (its port moved by `shift`: what a strict router's looks like).
#[cfg(test)]
pub(crate) fn stun_server(shift: u16) -> String {
    let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let at = s.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let mut b = [0u8; 256];
        loop {
            let Ok((20, SocketAddr::V4(from))) = s.recv_from(&mut b) else { continue };
            let mut a = vec![1, 1, 0, 20];
            a.extend(&b[4..20]);
            // An attribute of another kind first, padded.
            a.extend([0x80, 0x22, 0, 3, b'x', b'y', b'z', 0]);
            a.extend([0, 0x20, 0, 8, 0, 1]);
            a.extend((from.port() + shift).to_be_bytes().iter().zip(COOKIE).map(|(x, c)| x ^ c));
            a.extend(from.ip().octets().iter().zip(COOKIE).map(|(x, c)| x ^ c));
            let _ = s.send_to(&a, from);
        }
    });
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stun_answer_is_read() {
        // RFC 5769's sample IPv4 response: 192.0.2.1, port 32853.
        let mut d = vec![1, 1, 0, 12, 0x21, 0x12, 0xa4, 0x42, 0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86, 0xfa, 0x87, 0xdf, 0xae];
        d.extend([0x00, 0x20, 0x00, 0x08, 0x00, 0x01, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43]);
        assert_eq!(answer(&d).unwrap().1, "192.0.2.1:32853".parse().unwrap());
        for cut in 0..d.len() {
            assert!(answer(&d[..cut]).is_none());
        }
    }

    /// What `restart` needs: the port is free once we let go of it, though a
    /// program we started still runs.
    #[tokio::test]
    async fn a_program_we_start_does_not_keep_the_port() {
        let s = Shared::new(std::net::UdpSocket::bind("127.0.0.1:0").unwrap(), false).unwrap();
        let at = s.local_addr().unwrap();
        // Waits for input that doesn't come.
        let mut child = std::process::Command::new(if cfg!(windows) { "cmd" } else { "cat" })
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        drop(s);
        let again = std::net::UdpSocket::bind(at);
        let running = child.try_wait().unwrap().is_none();
        let _ = child.kill();
        let _ = child.wait();
        assert!(running, "it has to run while the port is tried");
        assert!(again.is_ok(), "{again:?}");
    }

    #[tokio::test]
    async fn the_outside_address_is_learnt_beside_quic() {
        let s = Shared::new(std::net::UdpSocket::bind("127.0.0.1:0").unwrap(), true).unwrap();
        let _endpoint = s.endpoint(None).unwrap();
        let me = s.local_addr().unwrap();
        assert_eq!(s.outside(&[stun_server(0), stun_server(0)]).await, [me, me]);
        let moved = s.outside(&[stun_server(0), stun_server(1)]).await;
        assert!(moved.contains(&me) && moved[0] != moved[1]);
        assert!(s.outside(&["127.0.0.1:9".into()]).await.is_empty());
    }

    #[tokio::test]
    async fn a_knock_gets_in_once_we_have_knocked() {
        let new = || Shared::new(std::net::UdpSocket::bind("127.0.0.1:0").unwrap(), true).unwrap();
        let (a, b) = (new(), new());
        let _endpoints = (a.endpoint(None).unwrap(), b.endpoint(None).unwrap());
        let (at_a, at_b) = (a.local_addr().unwrap(), b.local_addr().unwrap());
        let mut heard = b.listen();
        a.knock(at_b);
        assert!(tokio::time::timeout(Duration::from_millis(200), heard.recv()).await.is_err(), "the router keeps it out");
        b.knock(at_a);
        a.knock(at_b);
        assert!(matches!(tokio::time::timeout(Duration::from_secs(1), heard.recv()).await, Ok(Ok(Heard::Knock(f))) if f == at_a));
    }
}
