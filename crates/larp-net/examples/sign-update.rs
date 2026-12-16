//! Signs a release's `sixm.dll` for the mod's self-update, and optionally
//! the server programs for the server's `restart`:
//! `sign-update <release.key> [<build> <sixm.dll> <out folder> [<server program>...]]`.
//! Each server program is named in the manifest by its file name, which must
//! be its name on the release (`sixm-server.exe`, `sixm-server-linux-x86_64`).
//! The key is made if missing; its public half is printed, and goes in the
//! mod. Keep the key file private and backed up.

use std::path::Path;

use larp_net::update::{Manifest, sha256_hex};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let key = larp_net::Identity::load_or_create(Path::new(args.first().ok_or("give the key file")?))?;
    println!("public key {}", key.public_hex());
    if let [_, build, dll, out, servers @ ..] = args.as_slice() {
        let client = std::fs::read(dll)?;
        let mut manifest = serde_json::to_value(Manifest { build: build.parse()?, sha256: sha256_hex(&client) })?;
        // Older manifests and readers do not require this field. A release
        // that supplies it must use the very same pinned, embedded image.
        if let Some(path) = std::env::var_os("SIXM_HOST_DLL") {
            let host = std::fs::read(path)?;
            let hash = sha256_hex(&host);
            if hash != include_str!("../../../apps/sixm-launcher/host.sha256").trim()
                || !matches!(larp_net::host_release::version(&host), Ok(1..))
                || !client.windows(host.len()).any(|window| window == host)
            {
                return Err("helper is not the pinned, versioned image embedded in the client".into());
            }
            manifest["host_sha256"] = hash.into();
        }
        if !servers.is_empty() {
            let mut hashes = serde_json::Map::new();
            for s in servers {
                let name = Path::new(s).file_name().and_then(|n| n.to_str()).ok_or("a server program's name")?;
                hashes.insert(name.to_owned(), sha256_hex(&std::fs::read(s)?).into());
            }
            manifest["servers"] = hashes.into();
        }
        let manifest = serde_json::to_vec(&manifest)?;
        std::fs::write(Path::new(out).join("update.sig"), key.sign_hex(&manifest))?;
        std::fs::write(Path::new(out).join("update.json"), manifest)?;
        println!("signed build {build}");
    }
    Ok(())
}
