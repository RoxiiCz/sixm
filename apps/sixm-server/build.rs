use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=SIXM_GIT_COMMIT");
    println!("cargo:rerun-if-changed=../../.git/HEAD");
    println!("cargo:rerun-if-changed=../../.git/refs");
    let id = std::env::var("SIXM_GIT_COMMIT").ok().or_else(|| {
        let result = Command::new("git").args(["rev-parse", "HEAD"]).output().ok()?;
        result.status.success().then(|| String::from_utf8_lossy(&result.stdout).trim().to_owned())
    });
    let id = id.as_deref().filter(|s| (7..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit()));
    println!("cargo:rustc-env=SIXM_SERVER_COMMIT={}", id.unwrap_or("unknown"));
}
