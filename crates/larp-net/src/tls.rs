//! TLS for QUIC with no certificate authority: a server makes itself a
//! certificate each start, and clients take any (sixm has no accounts and
//! no central service; who a *player* is rests on their signed key, not on
//! TLS). The server's certificate fingerprint is logged for those who want
//! to compare.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};

use crate::proto::{ALPN, VERSION};
use crate::{Error, keyfile};

#[allow(deprecated)] // ring has no post-quantum key exchange; fine for this.
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn transport() -> quinn::TransportConfig {
    let mut t = quinn::TransportConfig::default();
    t.keep_alive_interval(Some(std::time::Duration::from_secs(2)));
    t.max_idle_timeout(Some(std::time::Duration::from_secs(15).try_into().expect("15 s is a valid idle time")));
    t.datagram_receive_buffer_size(Some(1 << 20));
    t.datagram_send_buffer_size(crate::outbox::QUIC_HOLDS);
    t.congestion_controller_factory(Arc::new(crate::line::Lines::default()));
    t
}

/// A server's QUIC configuration with a self-signed certificate, and that
/// certificate's SHA-256 (hex). With `keep`, the certificate is kept there
/// (DER, and its key at `<keep>.key`) and used again next time, so the
/// fingerprint a server list shows (and games joining from it check) stays
/// the same across restarts; without, a new one each time.
/// With `introduce`, it also speaks to hosts and games to be introduced
/// ([`crate::meet`]). Gives the certificate and its key too.
pub(crate) fn server_config(keep: Option<&std::path::Path>, introduce: bool) -> Result<(quinn::ServerConfig, Vec<u8>, Vec<u8>), Error> {
    let (cert_der, key_der) = certificate(keep)?;
    let (cert, key) = (CertificateDer::from(cert_der.clone()), key_der.clone());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key));
    let mut tls = rustls::ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| Error::Tls(e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key)
        .map_err(|e| Error::Tls(e.to_string()))?;
    tls.alpn_protocols = alpns();
    if introduce {
        tls.alpn_protocols.push(crate::meet::ALPN.to_vec());
    }
    let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls).map_err(|e| Error::Tls(e.to_string()))?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
    config.transport_config(Arc::new(transport()));
    Ok((config, cert_der, key_der))
}

/// The certificate and its key (DER), read from `keep` or, when one of them
/// is not there, made (and written there). Players' games know the server by
/// this certificate: one that can't be read is an error, not a new one.
fn certificate(keep: Option<&std::path::Path>) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let Some(cert_path) = keep else { return new_certificate() };
    let key_path = keyfile::beside(cert_path, ".key");
    // A key being replaced goes first and comes last: the same one before and
    // after means the certificate read between them is its own.
    let kept = || -> Result<Option<(Vec<u8>, Vec<u8>)>, Error> {
        let key = keyfile::read(&key_path)?;
        let cert = keyfile::read_open(cert_path)?;
        let same = key == keyfile::read(&key_path)?;
        Ok(cert.zip(key).filter(|_| same))
    };
    if let Some(pair) = kept()? {
        return Ok(pair);
    }
    let _held = keyfile::hold(cert_path)?;
    // Another server may have made them while this one waited.
    if let Some(pair) = kept()? {
        return Ok(pair);
    }
    let (cert, key) = new_certificate()?;
    // Either is no use without the other, so both are made again. What is left
    // of the old pair is kept beside them, for an owner who finds the other half.
    keyfile::set_aside(&key_path)?;
    keyfile::set_aside(cert_path)?;
    keyfile::write_open(cert_path, &cert)?;
    keyfile::write(&key_path, &key).inspect_err(|_| {
        // Of no use without its key, and the next start would set it aside too.
        let _ = std::fs::remove_file(cert_path);
    })?;
    Ok((cert, key))
}

fn new_certificate() -> Result<(Vec<u8>, Vec<u8>), Error> {
    let made = rcgen::generate_simple_self_signed(vec!["sixm".to_owned()]).map_err(|e| Error::Tls(e.to_string()))?;
    Ok((made.cert.der().to_vec(), made.signing_key.serialize_der()))
}

/// A client's QUIC configuration that takes any server certificate (checking
/// only that the handshake is signed by it).
pub fn client_config() -> Result<quinn::ClientConfig, Error> {
    client_config_pinned(None)
}

/// As [`client_config`], and with `pin` (hex SHA-256 of the certificate)
/// only a server with that certificate.
pub fn client_config_pinned(pin: Option<String>) -> Result<quinn::ClientConfig, Error> {
    client_config_for(pin, alpns())
}

/// To the introducer with this certificate ([`crate::meet`]).
pub(crate) fn meet_config(pin: String) -> Result<quinn::ClientConfig, Error> {
    client_config_for(Some(pin), vec![crate::meet::ALPN.to_vec()])
}

fn client_config_for(pin: Option<String>, alpns: Vec<Vec<u8>>) -> Result<quinn::ClientConfig, Error> {
    let p = provider();
    let mut tls = rustls::ClientConfig::builder_with_provider(p.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| Error::Tls(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyCert(p, pin)))
        .with_no_client_auth();
    tls.alpn_protocols = alpns;
    let crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls).map_err(|e| Error::Tls(e.to_string()))?;
    let mut config = quinn::ClientConfig::new(Arc::new(crypto));
    config.transport_config(Arc::new(transport()));
    Ok(config)
}

#[derive(Debug)]
struct AnyCert(Arc<CryptoProvider>, Option<String>);

impl ServerCertVerifier for AnyCert {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if let Some(pin) = &self.1 {
            let got = fingerprint(end_entity.as_ref());
            if &got != pin {
                return Err(rustls::Error::General(format!("the server's certificate is {got}, not the listed {pin}")));
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// The fingerprint of the certificate the other side of `conn` showed.
pub(crate) fn peer_fingerprint(conn: &quinn::Connection) -> Option<String> {
    let certs = conn.peer_identity()?.downcast::<Vec<CertificateDer<'static>>>().ok()?;
    certs.first().map(|c| fingerprint(c))
}

/// A certificate's SHA-256, hex.
pub(crate) fn fingerprint(cert: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, cert).as_ref())
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// The protocols offered in the handshake: this one and every older one,
/// newest first. A game and a server of different versions still connect,
/// so the server can say which is behind (in its refusal) instead of the
/// handshake failing with nothing to show.
fn alpns() -> Vec<Vec<u8>> {
    let mut out = vec![ALPN.to_vec()];
    out.extend((1..VERSION).rev().map(|v| format!("sixm/{v}").into_bytes()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_certificate_stays_the_servers_own() {
        let dir = keyfile::tests::folder("certificate");
        let (cert, key) = (dir.join("a.cert"), dir.join("a.cert.key"));
        let made = certificate(Some(&cert)).unwrap();
        assert_eq!(certificate(Some(&cert)).unwrap(), made);

        // There but unreadable (a folder in its place): kept, and said.
        std::fs::remove_file(&key).unwrap();
        std::fs::create_dir(&key).unwrap();
        assert!(certificate(Some(&cert)).is_err());
        assert_eq!(std::fs::read(&cert).unwrap(), made.0);
        std::fs::remove_dir(&key).unwrap();
        std::fs::write(&key, &made.1).unwrap();
        std::fs::remove_file(&cert).unwrap();
        std::fs::create_dir(&cert).unwrap();
        assert!(certificate(Some(&cert)).is_err());
        assert_eq!(std::fs::read(&key).unwrap(), made.1);

        // Half a pair is no use: both are made again, and then stay.
        std::fs::remove_dir(&cert).unwrap();
        let again = certificate(Some(&cert)).unwrap();
        assert_ne!(again, made);
        assert_eq!(certificate(Some(&cert)).unwrap(), again);
    }

    #[test]
    fn an_unreadable_certificate_is_kept_when_its_key_is_gone() {
        let cert = keyfile::tests::folder("no-key").join("a.cert");
        std::fs::create_dir(&cert).unwrap();
        assert!(certificate(Some(&cert)).is_err());
        assert!(cert.is_dir());
        assert!(!keyfile::beside(&cert, ".key").exists());
    }

    #[test]
    fn a_failed_start_leaves_no_mixed_pair() {
        let cert = keyfile::tests::folder("failed-start").join("a.cert");
        let key = keyfile::beside(&cert, ".key");
        // Something in the way of either file: no key is left behind.
        for path in [&cert, &key] {
            let part = keyfile::beside(path, ".new");
            std::fs::create_dir(&part).unwrap();
            assert!(certificate(Some(&cert)).is_err());
            assert!(!key.exists());
            std::fs::remove_dir(&part).unwrap();
        }
        server_config(Some(&cert), false).unwrap();
    }

    #[test]
    fn the_half_that_is_left_is_kept_even_when_the_new_pair_fails() {
        let cert = keyfile::tests::folder("half-kept").join("a.cert");
        let key = keyfile::beside(&cert, ".key");
        let old = |p: &std::path::Path| std::fs::read(keyfile::beside(p, ".old"));
        let made = certificate(Some(&cert)).unwrap();
        // The certificate is gone, and a new one can't be written.
        std::fs::remove_file(&cert).unwrap();
        let part = keyfile::beside(&cert, ".new");
        std::fs::create_dir(&part).unwrap();
        assert!(certificate(Some(&cert)).is_err());
        assert!(!key.exists());
        assert_eq!(old(&key).unwrap(), made.1);
        // A later start that works leaves it there too.
        std::fs::remove_dir(&part).unwrap();
        let next = certificate(Some(&cert)).unwrap();
        assert_ne!(next, made);
        assert_eq!(old(&key).unwrap(), made.1);
        // The key is gone: the certificate is kept.
        std::fs::remove_file(&key).unwrap();
        certificate(Some(&cert)).unwrap();
        assert_eq!(old(&cert).unwrap(), next.0);
    }

    #[test]
    fn starts_that_keep_failing_never_lose_the_half_that_was_left() {
        for left in ["", ".key"] {
            let cert = keyfile::tests::folder(&format!("keeps-failing{left}")).join("a.cert");
            let key = keyfile::beside(&cert, ".key");
            let made = certificate(Some(&cert)).unwrap();
            let (gone, kept, bytes) = if left.is_empty() { (&key, &cert, &made.0) } else { (&cert, &key, &made.1) };
            std::fs::remove_file(gone).unwrap();
            // The new certificate can be written, its key can't.
            let part = keyfile::beside(&key, ".new");
            std::fs::create_dir(&part).unwrap();
            for _ in 0..3 {
                assert!(certificate(Some(&cert)).is_err());
                assert!(!key.exists());
                assert_eq!(&std::fs::read(keyfile::beside(kept, ".old")).unwrap(), bytes);
                // Nothing of the failed start stays behind.
                assert!(!cert.exists());
                assert!(!keyfile::beside(&cert, ".old2").exists());
            }
            std::fs::remove_dir(&part).unwrap();
            server_config(Some(&cert), false).unwrap();
            assert_eq!(&std::fs::read(keyfile::beside(kept, ".old")).unwrap(), bytes);
        }
    }

    #[test]
    fn servers_replacing_half_a_pair_at_once_never_mix_two() {
        let cert = keyfile::tests::folder("half-at-once").join("a.cert");
        let key = keyfile::beside(&cert, ".key");
        for round in 0..20 {
            certificate(Some(&cert)).unwrap();
            // Only the certificate is left, then only the key.
            std::fs::remove_file(if round % 2 == 0 { &key } else { &cert }).unwrap();
            let pairs: Vec<_> = std::thread::scope(|s| {
                let all: Vec<_> = (0..8).map(|_| s.spawn(|| certificate(Some(&cert)).unwrap())).collect();
                all.into_iter().map(|t| t.join().unwrap()).collect()
            });
            assert!(pairs.iter().all(|p| *p == pairs[0]));
            server_config(Some(&cert), false).unwrap();
        }
    }

    #[test]
    fn servers_starting_at_once_share_one_certificate() {
        let cert = keyfile::tests::folder("servers-at-once").join("a.cert");
        let pairs: Vec<_> = std::thread::scope(|s| {
            let all: Vec<_> = (0..8).map(|_| s.spawn(|| certificate(Some(&cert)).unwrap())).collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert!(pairs.iter().all(|p| *p == pairs[0]));
        server_config(Some(&cert), false).unwrap();
    }
}
