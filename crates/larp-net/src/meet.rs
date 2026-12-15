//! Joining a server behind a router that lets no one in, with no tunnel. A
//! router does let in whoever its own side wrote to first, so both sides
//! write to each other at once, and for that each must hear of the other. An
//! *introducer* (a sixm server started with `--introduce`, that anyone can
//! reach) tells them:
//!
//! 1. The host's server learns its address outside ([`crate::socket`]), signs
//!    in at the introducer with its certificate, and stays connected.
//! 2. A game that can't reach it asks the introducer for it, by fingerprint or
//!    by invite code, giving its own address outside.
//! 3. The introducer tells each the other's address. Both knock, both routers
//!    open, and the game connects to the server directly. The introducer
//!    carries none of the play.
//!
//! The introducer is found on the server list by its key ([`INTRODUCER`]): it
//! hears players' addresses, so not just any server may be it. It need not be
//! trusted further: only a server with the certificate asked for is joined,
//! and a host proves it has the certificate it signs in with.
//!
//! An *invite code* (`sixm-k3f9-…`) is the start of a server's fingerprint: it
//! stays the same when the host's address changes, and holds no address.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustls::SignatureScheme;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};

use crate::proto::{read_msg, reader, write_msg};
use crate::socket::{Heard, Shared};
use crate::{Error, tls};

/// What the introducer is spoken to in; other servers don't offer it.
pub const ALPN: &[u8] = b"sixm-meet/1";
/// The introducer's key on the server list (sixm's public server).
pub const INTRODUCER: &str = "cb470bc20d32537b2de5f74211095e077f7bacee0bd3023c7ec1446a6bd3d77c";
/// Who says which address we have outside.
const STUN: [&str; 2] = ["stun.cloudflare.com:3478", "stun.l.google.com:19302"];
/// A router forgets a quiet port after half a minute or so.
const KEEP_OPEN: Duration = Duration::from_secs(20);
const ANSWER_IN: Duration = Duration::from_secs(5);
const MOST_HOSTS: usize = 4096;
/// Introductions to one host: so many at once, then so many a second.
const MOST_VISITS: f32 = 40.0;
const VISITS_A_SECOND: f32 = 8.0;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "say", rename_all = "snake_case")]
enum Say {
    /// A host: my certificate (DER, hex).
    Host { cert: String },
    /// Sign this with its key.
    Sign { nonce: String },
    /// Signed; and where I am outside.
    Signed { signature: String, at: SocketAddr },
    Hosting,
    /// The host's address outside is another now.
    Moved { at: SocketAddr },
    /// A game: the server I want (fingerprint or code), and where I am.
    Want { server: String, at: SocketAddr },
    Found { fingerprint: String, at: SocketAddr },
    Unknown,
    /// To a host: a game wants in from there.
    Visit { at: SocketAddr },
}

const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// A server's invite code.
pub fn code(fingerprint: &str) -> String {
    let start = u64::from_str_radix(fingerprint.get(..16).unwrap_or("0"), 16).unwrap_or(0);
    let c: String = (0..12).map(|i| char::from(ALPHABET[(start >> (59 - 5 * i) & 31) as usize])).collect();
    format!("sixm-{}-{}-{}", &c[..4], &c[4..8], &c[8..])
}

/// `s` as an invite code, as written by [`code`]; `None` if it isn't one.
/// Case, spaces and dashes don't matter, nor o for 0 and i or l for 1.
pub fn read_code(s: &str) -> Option<String> {
    let s = s.trim().to_lowercase();
    let c: String = s
        .strip_prefix("sixm")?
        .chars()
        .filter(|c| !matches!(c, '-' | ' ' | '_'))
        .map(|c| match c {
            'o' => '0',
            'i' | 'l' => '1',
            c => c,
        })
        .collect();
    (c.len() == 12 && c.bytes().all(|b| ALPHABET.contains(&b))).then(|| format!("sixm-{}-{}-{}", &c[..4], &c[4..8], &c[8..]))
}

/// Whether `what` (a fingerprint or a code) means the server with
/// `fingerprint`.
pub fn means(what: &str, fingerprint: &str) -> bool {
    what.eq_ignore_ascii_case(fingerprint) || read_code(what).is_some_and(|c| c == code(fingerprint))
}

/// Whom to ask: the usual ones, or stand-ins for tests.
#[derive(Clone, Debug, Default)]
pub struct Ways {
    stun: Vec<String>,
    /// Address and fingerprint; `None`, looked up on the list.
    introducer: Option<(String, String)>,
    /// A test on one PC: private addresses are fine.
    pub(crate) test: bool,
}

impl Ways {
    /// `SIXM_STUN` (addresses, with commas) and `SIXM_INTRODUCER` (`address
    /// fingerprint`) stand in, to test on one PC: a game and a server then also
    /// act as if each were behind a router.
    pub fn usual() -> Ways {
        let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
        match (var("SIXM_STUN"), var("SIXM_INTRODUCER").as_deref().and_then(|v| v.split_once(' '))) {
            (Some(stun), Some((at, fp))) => Ways::test(stun.split(',').map(str::to_owned).collect(), at, fp),
            _ => Ways { stun: STUN.map(str::to_owned).to_vec(), introducer: None, test: false },
        }
    }

    pub(crate) fn test(stun: Vec<String>, at: &str, fingerprint: &str) -> Ways {
        Ways { stun, introducer: Some((at.to_owned(), fingerprint.to_owned())), test: true }
    }

    /// Only a real internet address is ever knocked at: an introducer must not
    /// turn anyone's game or server on their own network.
    fn fit(&self, at: SocketAddr) -> bool {
        self.test || is_public(at)
    }

    /// Connects to the introducer.
    async fn introducer(&self) -> Result<(quinn::Endpoint, quinn::Connection), Error> {
        let (at, fingerprint) = match &self.introducer {
            Some(i) => i.clone(),
            None => {
                let all = tokio::task::spawn_blocking(|| crate::list::fetch(crate::list::DEFAULT_LIST)).await.map_err(|e| Error::Io(e.to_string()))??;
                let it = all.into_iter().find(|s| s.key == INTRODUCER).ok_or_else(|| Error::Io("the introducer is not on the server list".into()))?;
                (it.join, it.listing.fingerprint)
            }
        };
        let at = tokio::task::spawn_blocking(move || crate::client::resolve(&at)).await.map_err(|e| Error::Io(e.to_string()))??;
        let bind = if at.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" };
        let endpoint = std::net::UdpSocket::bind(bind)
            .and_then(|s| Shared::new(s, false))
            .and_then(|s| s.endpoint(None))
            .map_err(crate::socket::refused)?;
        let connecting = endpoint.connect_with(tls::meet_config(fingerprint)?, at, "sixm").map_err(|e| Error::Io(e.to_string()))?;
        let conn = within(async { connecting.await.map_err(|e| Error::Io(format!("the introducer: {e}"))) }).await?;
        Ok((endpoint, conn))
    }
}

fn is_public(at: SocketAddr) -> bool {
    let IpAddr::V4(v) = at.ip().to_canonical() else { return false };
    let [a, b, ..] = v.octets();
    at.port() != 0
        && !(v.is_private() || v.is_loopback() || v.is_link_local() || v.is_documentation() || v.is_unspecified())
        && !(a == 100 && (64..128).contains(&b))
        && a != 0
        && a < 224
}

async fn within<T>(f: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    tokio::time::timeout(ANSWER_IN, f).await.unwrap_or_else(|_| Err(Error::Io("the introducer didn't answer".into())))
}

/// Knocks at `at` for long enough that the other side has begun too.
async fn knock(socket: &Shared, at: SocketAddr) {
    for wait in [0, 60, 120, 200, 300, 400, 600, 800] {
        tokio::time::sleep(Duration::from_millis(wait)).await;
        socket.knock(at);
    }
}

// ---------------------------------------------------------------- the game

/// Finds the server `what` (a fingerprint or a code) and opens the way to it
/// from `socket`. Gives where it is and its fingerprint.
pub async fn reach(socket: &Arc<Shared>, ways: &Ways, what: &str) -> Result<(SocketAddr, String), Error> {
    let (outside, introducer) = tokio::join!(socket.outside(&ways.stun), ways.introducer());
    let (mine, (_endpoint, conn)) = with_outside(&outside, introducer)?;
    let (fingerprint, at) = within(async {
        let (mut send, mut recv) = conn.open_bi().await.map_err(|e| Error::Io(e.to_string()))?;
        write_msg(&mut send, &Say::Want { server: what.to_owned(), at: mine }).await?;
        match read_msg::<Say>(&mut recv).await? {
            Some(Say::Found { fingerprint, at }) => Ok((fingerprint, at)),
            Some(Say::Unknown) => Err(Error::Io("that server isn't running, or isn't open to others".into())),
            other => Err(Error::Protocol(format!("the introducer said {other:?}"))),
        }
    })
    .await?;
    conn.close(0u32.into(), b"thanks");
    if !means(what, &fingerprint) || !ways.fit(at) {
        return Err(Error::Protocol("the introducer named another server".into()));
    }
    let mut heard = socket.listen();
    let knocking = {
        let s = socket.clone();
        tokio::spawn(async move { knock(&s, at).await })
    };
    // Its knock shows the way is open, and from which port if its router gave
    // us another. Without one, trying is all there is.
    let from = tokio::time::timeout(Duration::from_millis(1500), async {
        loop {
            match heard.recv().await {
                Ok(Heard::Knock(from)) if from.ip() == at.ip() => return from,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return at,
                _ => {}
            }
        }
    })
    .await
    .unwrap_or(at);
    drop(knocking);
    Ok((from, fingerprint))
}

// ---------------------------------------------------------------- the host

/// How a host stands with the introducer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    /// Not known yet.
    Trying,
    /// Games are led here.
    Open,
    /// They are, but this router gives everyone another port: only some get in.
    Strict,
    /// The introducer, or the way to learn our address, can't be had now.
    Down,
}

/// What a host signs in with, and the socket it serves on.
#[derive(Clone)]
pub struct Host {
    pub(crate) socket: Arc<Shared>,
    pub(crate) cert: Arc<Vec<u8>>,
    pub(crate) key: Arc<Vec<u8>>,
}

/// A host's standing with the introducer, until dropped.
pub struct Signed {
    standing: watch::Receiver<Standing>,
    task: tokio::task::JoinHandle<()>,
}

impl Signed {
    pub fn standing(&self) -> Standing {
        *self.standing.borrow()
    }
}

impl Drop for Signed {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Host {
    /// Signs in and stays so. `mapped`: the port the router opened for good, if
    /// it did: games come in there without knocking.
    pub fn sign_in(&self, ways: Ways, mapped: Option<u16>) -> Signed {
        let (tx, standing) = watch::channel(Standing::Trying);
        let host = self.clone();
        let task = tokio::spawn(async move {
            let mut wait = 5;
            loop {
                let began = Instant::now();
                let _ = host.stay(&ways, mapped, &tx).await;
                tx.send_replace(Standing::Down);
                // A restart of the introducer ends every host's stay at once:
                // they don't all come back in the same second.
                wait = if began.elapsed() > Duration::from_secs(60) { 2 } else { (wait * 2).min(60) };
                let spread = u64::from(host.cert.last().copied().unwrap_or(0)) * 10;
                tokio::time::sleep(Duration::from_millis(wait * 1000 + spread)).await;
            }
        });
        Signed { standing, task }
    }

    async fn stay(&self, ways: &Ways, mapped: Option<u16>, tx: &watch::Sender<Standing>) -> Result<(), Error> {
        let at = |outside: &[SocketAddr]| {
            let first = *outside.first()?;
            Some(mapped.map_or(first, |p| SocketAddr::new(first.ip(), p)))
        };
        let standing = |outside: &[SocketAddr]| match mapped {
            None if outside.windows(2).any(|w| w[0] != w[1]) => Standing::Strict,
            _ => Standing::Open,
        };
        let outside = self.socket.outside(&ways.stun).await;
        let mut here = at(&outside).ok_or_else(|| Error::Io("no address outside".into()))?;
        let (_endpoint, conn) = ways.introducer().await?;
        let (mut send, mut recv) = conn.open_bi().await.map_err(|e| Error::Io(e.to_string()))?;
        within(async {
            write_msg(&mut send, &Say::Host { cert: tls::hex(&self.cert) }).await?;
            let Some(Say::Sign { nonce }) = read_msg(&mut recv).await? else { return Err(Error::Protocol("no nonce".into())) };
            let signature = sign(&self.key, &nonce)?;
            write_msg(&mut send, &Say::Signed { signature, at: here }).await?;
            match read_msg(&mut recv).await? {
                Some(Say::Hosting) => Ok(()),
                _ => Err(Error::Protocol("not taken in".into())),
            }
        })
        .await?;
        tx.send_replace(standing(&outside));
        let mut said = reader::<Say>(recv);
        let mut keep = tokio::time::interval_at(tokio::time::Instant::now() + KEEP_OPEN, KEEP_OPEN);
        loop {
            tokio::select! {
                msg = said.recv() => match msg {
                    Some(Ok(Some(Say::Visit { at }))) if ways.fit(at) => {
                        let s = self.socket.clone();
                        tokio::spawn(async move { knock(&s, at).await });
                    }
                    Some(Ok(Some(_))) => {}
                    _ => return Ok(()),
                },
                _ = keep.tick() => {
                    let outside = self.socket.outside(&ways.stun).await;
                    if let Some(now) = at(&outside) {
                        tx.send_replace(standing(&outside));
                        if now != here {
                            here = now;
                            write_msg(&mut send, &Say::Moved { at: here }).await?;
                        }
                    }
                }
            }
        }
    }
}

fn words(nonce: &str) -> Vec<u8> {
    format!("sixm host {nonce}").into_bytes()
}

fn sign(key: &[u8], nonce: &str) -> Result<String, Error> {
    let no = |e: &dyn std::fmt::Display| Error::Key(format!("the certificate's key: {e}"));
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key));
    let key = rustls::crypto::ring::sign::any_supported_type(&key).map_err(|e| no(&e))?;
    let signer = key.choose_scheme(&[SignatureScheme::ED25519, SignatureScheme::ECDSA_NISTP256_SHA256, SignatureScheme::ECDSA_NISTP384_SHA384]).ok_or_else(|| no(&"of no known kind"))?;
    signer.sign(&words(nonce)).map(|s| tls::hex(&s)).map_err(|e| no(&e))
}

fn signed(cert: &[u8], nonce: &str, signature: &str) -> bool {
    let der = CertificateDer::from(cert);
    let (Ok(c), Some(s)) = (webpki::EndEntityCert::try_from(&der), tls::unhex(signature)) else { return false };
    // The one for the certificate's kind of key; the others say no.
    [webpki::ring::ED25519, webpki::ring::ECDSA_P256_SHA256, webpki::ring::ECDSA_P384_SHA384].into_iter().any(|kind| c.verify_signature(kind, &words(nonce), &s).is_ok())
}

// ---------------------------------------------------------- the introducer

struct Known {
    at: SocketAddr,
    tell: mpsc::Sender<Say>,
    /// Which sign-in this is: an older one ending leaves a newer alone.
    sign_in: u64,
    visits: (f32, Instant),
}

/// The servers signed in here.
#[derive(Clone, Default)]
pub struct Introducer(Arc<Mutex<(HashMap<String, Known>, u64)>>, bool);

impl std::fmt::Debug for Introducer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Introducer({} hosts)", self.hosts())
    }
}

impl Introducer {
    #[cfg(test)]
    pub(crate) fn for_tests() -> Introducer {
        Introducer(Arc::default(), true)
    }

    fn known(&self) -> std::sync::MutexGuard<'_, (HashMap<String, Known>, u64)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many servers are signed in.
    pub fn hosts(&self) -> usize {
        self.known().0.len()
    }

    fn fit(&self, at: SocketAddr) -> bool {
        self.1 || std::env::var_os("SIXM_STUN").is_some() || is_public(at)
    }

    /// One connection: a host, for as long as it stays, or a game's question.
    pub(crate) async fn serve(&self, conn: quinn::Connection) -> Result<(), Error> {
        let (mut send, mut recv) = within(async { conn.accept_bi().await.map_err(|e| Error::Io(e.to_string())) }).await?;
        match within(read_msg::<Say>(&mut recv)).await? {
            Some(Say::Want { server, at }) => {
                let answer = if self.fit(at) { self.visit(&server, at) } else { Say::Unknown };
                write_msg(&mut send, &answer).await?;
                let _ = send.finish();
                // The game closes once it has read it.
                let _ = tokio::time::timeout(ANSWER_IN, conn.closed()).await;
                Ok(())
            }
            Some(Say::Host { cert }) => {
                let cert = tls::unhex(&cert).ok_or_else(|| Error::Protocol("a certificate not hex".into()))?;
                let mut n = [0u8; 32];
                ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut n).map_err(|_| Error::Key("no randomness".into()))?;
                let nonce = tls::hex(&n);
                write_msg(&mut send, &Say::Sign { nonce: nonce.clone() }).await?;
                let Some(Say::Signed { signature, at }) = within(read_msg::<Say>(&mut recv)).await? else { return Err(Error::Protocol("not signed".into())) };
                if !signed(&cert, &nonce, &signature) || !self.fit(at) {
                    return Err(Error::Protocol("a host's certificate or address is no good".into()));
                }
                self.keep(tls::fingerprint(&cert), at, send, recv).await
            }
            _ => Err(Error::Protocol("neither a host nor a game".into())),
        }
    }

    async fn keep(&self, fingerprint: String, at: SocketAddr, mut send: quinn::SendStream, recv: quinn::RecvStream) -> Result<(), Error> {
        let (tell, mut visits) = mpsc::channel(64);
        let sign_in = {
            let mut k = self.known();
            if k.0.len() >= MOST_HOSTS && !k.0.contains_key(&fingerprint) {
                return Err(Error::Refused("too many hosts".into()));
            }
            k.1 += 1;
            let n = k.1;
            k.0.insert(fingerprint.clone(), Known { at, tell, sign_in: n, visits: (MOST_VISITS, Instant::now()) });
            n
        };
        let mut said = reader::<Say>(recv);
        let done = async {
            write_msg(&mut send, &Say::Hosting).await?;
            loop {
                tokio::select! {
                    v = visits.recv() => match v {
                        Some(v) => write_msg(&mut send, &v).await?,
                        None => return Ok(()), // signed in again
                    },
                    msg = said.recv() => match msg {
                        Some(Ok(Some(Say::Moved { at }))) if self.fit(at) => {
                            if let Some(h) = self.known().0.get_mut(&fingerprint).filter(|h| h.sign_in == sign_in) {
                                h.at = at;
                            }
                        }
                        Some(Ok(Some(_))) => {}
                        _ => return Ok(()),
                    },
                }
            }
        }
        .await;
        let mut k = self.known();
        if k.0.get(&fingerprint).is_some_and(|h| h.sign_in == sign_in) {
            k.0.remove(&fingerprint);
        }
        done
    }

    /// A game at `at` wants `server`: the host is told, and the game.
    fn visit(&self, server: &str, at: SocketAddr) -> Say {
        let mut k = self.known();
        let found = match k.0.get_mut(&server.to_ascii_lowercase()) {
            Some(h) => Some((server.to_ascii_lowercase(), h)),
            None => k.0.iter_mut().find(|(f, _)| means(server, f)).map(|(f, h)| (f.clone(), h)),
        };
        let Some((fingerprint, h)) = found else { return Say::Unknown };
        let (left, last) = h.visits;
        let left = (left + last.elapsed().as_secs_f32() * VISITS_A_SECOND).min(MOST_VISITS);
        if left < 1.0 || h.tell.try_send(Say::Visit { at }).is_err() {
            h.visits = (left, Instant::now());
            return Say::Unknown;
        }
        h.visits = (left - 1.0, Instant::now());
        Say::Found { fingerprint, at: h.at }
    }
}

#[cfg(test)]
#[path = "meet_tests.rs"]
mod tests;

fn with_outside<T>(outside: &[SocketAddr], introducer: Result<T, Error>) -> Result<(SocketAddr, T), Error> {
    let introducer = match introducer {
        Err(e @ Error::SocketSetup(_)) => return Err(e),
        result => result,
    };
    let mine = *outside.first().ok_or_else(|| Error::Io("our own internet address could not be learnt".into()))?;
    Ok((mine, introducer?))
}

#[test]
fn code_only_keeps_local_socket_error_when_stun_is_down() {
    let result = with_outside::<()>(&[], Err(crate::socket::refused(std::io::Error::from_raw_os_error(10022))));
    assert!(matches!(result, Err(Error::SocketSetup(_))));
    assert!(matches!(with_outside::<()>(&[], Err(Error::Io("timeout".into()))), Err(Error::Io(e)) if e == "our own internet address could not be learnt"));
}
