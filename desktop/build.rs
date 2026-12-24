fn parse_semver(raw: &str) -> (u64, u64, u64) {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next().unwrap_or("");
    let mut parts = core.split('.');
    let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (major, minor, patch)
}

fn main() {
    println!("cargo:rerun-if-changed=../shared/version.txt");
    let pkg_version = env!("CARGO_PKG_VERSION").trim();
    let shared_version = std::fs::read_to_string("../shared/version.txt")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let resolved = match shared_version {
        Some(ref shared) if parse_semver(shared) >= parse_semver(pkg_version) => shared.as_str(),
        _ => pkg_version,
    };
    println!("cargo:rustc-env=VOXTETHER_VERSION={resolved}");
    tauri_build::build();
}
