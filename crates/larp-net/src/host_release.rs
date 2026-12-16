//! A release can attest its embedded helper independently of the client
//! build a server pins. Keep the exact signed bytes, never an unsigned
//! "newer" flag. Missing or invalid evidence cannot authorize a host.
use crate::update::{newer, sha256_hex};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

/// Zero is the old, unmarked format. A marker is ordering, not trust.
pub fn version(bytes: &[u8]) -> Result<u32, &'static str> {
    if !bytes.starts_with(b"MZ") || !(4096..=32 * 1024 * 1024).contains(&bytes.len()) {
        return Err("invalid_image");
    }
    const TAG: &[u8] = b"SIXM-HOST-V";
    let mut seen = None;
    for (i, _) in bytes
        .windows(TAG.len())
        .enumerate()
        .filter(|(_, w)| *w == TAG)
    {
        let v = bytes.get(i + TAG.len()..i + 24).ok_or("marker")?;
        if seen.is_some()
            || !v.starts_with(b"1:")
            || v[12] != b';'
            || !v[2..12].iter().all(u8::is_ascii_digit)
        {
            return Err("marker");
        }
        seen = Some(
            std::str::from_utf8(&v[2..12])
                .ok()
                .and_then(|n| n.parse::<u32>().ok())
                .filter(|&n| n != 0)
                .ok_or("marker")?,
        );
    }
    Ok(seen.unwrap_or(0))
}

fn digest(manifest: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Claim {
        host_sha256: String,
    }
    let hash = serde_json::from_slice::<Claim>(manifest).ok()?.host_sha256;
    (hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit())).then_some(hash)
}

fn receipt(dir: &Path, hash: &str) -> std::path::PathBuf {
    dir.join(format!(".sixm-host-{hash}.proof"))
}

/// Called only after successful release-key verification. These files are
/// disposable and untrusted; losing one must not force a downgrade.
pub(crate) fn remember(dir: Option<&Path>, manifest: &[u8], signature: &str) {
    let Some(dir) = dir.filter(|p| p.is_absolute()) else {
        return;
    };
    let Some(hash) = digest(manifest) else { return };
    let Ok(text) = std::str::from_utf8(manifest) else {
        return;
    };
    let Ok(bytes) = serde_json::to_vec(&(text, signature.trim())) else {
        return;
    };
    let dest = receipt(dir, &hash);
    if bytes.len() > 16384 || dest.exists() {
        return;
    }
    let tmp = dest.with_extension(format!("{}.tmp", std::process::id()));
    let Ok(mut f) = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
    else {
        return;
    };
    let written = f.write_all(&bytes).and_then(|_| f.sync_all()).is_ok();
    drop(f);
    if written {
        // Same-directory atomic publication, with no overwrite on a race.
        let _ = fs::hard_link(&tmp, dest);
    }
    let _ = fs::remove_file(tmp);
}

/// Hash the actual candidate and authenticate the original manifest again.
/// This does not pin the client to the build which first supplied the helper.
pub fn verified(dir: &Path, host: &[u8], key: &str) -> bool {
    let hash = sha256_hex(host);
    let path = receipt(dir, &hash);
    let mut bytes = Vec::new();
    if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= 16384)
        || fs::File::open(path)
            .and_then(|f| f.take(16385).read_to_end(&mut bytes))
            .is_err()
        || bytes.len() > 16384
    {
        return false;
    }
    let Ok((text, sig)) = serde_json::from_slice::<(String, String)>(&bytes) else {
        return false;
    };
    let manifest = text.as_bytes();
    matches!(newer(manifest, &sig, key, 0), Ok(Some(_))) && digest(manifest) == Some(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_proof_survives_an_older_client_pin_but_not_tampering() {
        let key = crate::Identity::generate().unwrap();
        let dir = std::env::temp_dir().join(format!("sixm-proof-{}", key.public_hex()));
        fs::create_dir(&dir).unwrap();
        let bytes = b"sample helper";
        let hash = sha256_hex(bytes);
        let json = serde_json::to_vec(&serde_json::json!({
            "build": 201, "sha256": sha256_hex(b"client"), "host_sha256": hash
        }))
        .unwrap();
        remember(Some(&dir), &json, &key.sign_hex(&json));
        crate::same_build::pin(&dir, 193).unwrap();
        for _ in 0..2 {
            assert!(verified(&dir, bytes, &key.public_hex()));
            assert_eq!(crate::same_build::pinned(&dir), Some(193));
        }
        assert!(!verified(&dir, b"different", &key.public_hex()));
        assert!(!verified(
            &dir,
            bytes,
            &crate::Identity::generate().unwrap().public_hex()
        ));
        fs::write(receipt(&dir, &hash), b"not a signature").unwrap();
        assert!(!verified(&dir, bytes, &key.public_hex()));
        fs::remove_dir_all(dir).unwrap();
    }
}
