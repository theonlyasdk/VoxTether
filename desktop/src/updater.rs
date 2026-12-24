use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, path::PathBuf, time::Duration};

pub const APP_VERSION: &str = env!("VOXTETHER_VERSION");
const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/theonlyasdk/VoxTether/releases/latest";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstallKind {
    NsisInstaller,
    MsiInstaller,
    PortableZip,
    BrowserFallback,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub version: String,
    pub notes: String,
    pub asset_name: String,
    pub download_url: String,
    pub size: u64,
    pub html_url: String,
    pub install_kind: InstallKind,
}

#[derive(Clone, Debug, Serialize, Default)]
pub struct UpdateState {
    pub checking: bool,
    pub downloading: bool,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub speed_bps: u64,
    pub available: Option<UpdateInfo>,
    pub message: String,
    pub error: String,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

fn parse_semver(raw: &str) -> ([u64; 3], String) {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    let without_build = cleaned.split('+').next().unwrap_or("");
    let (core, pre) = match without_build.split_once('-') {
        Some((c, p)) => (c, p.to_string()),
        None => (without_build, String::new()),
    };
    let mut parts = core.split('.');
    let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    ([major, minor, patch], pre)
}

pub fn compare_semver(a: &str, b: &str) -> Ordering {
    let (na, pa) = parse_semver(a);
    let (nb, pb) = parse_semver(b);
    match na.cmp(&nb) {
        Ordering::Equal => match (pa.is_empty(), pb.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => pa.cmp(&pb),
        },
        other => other,
    }
}

#[cfg(target_os = "windows")]
fn windows_install_kind() -> InstallKind {
    let Ok(exe) = std::env::current_exe() else {
        return InstallKind::NsisInstaller;
    };
    let Some(dir) = exe.parent() else {
        return InstallKind::NsisInstaller;
    };
    if dir.join("uninstall.exe").exists() {
        return InstallKind::NsisInstaller;
    }
    let lower = exe.to_string_lossy().to_ascii_lowercase();
    if lower.contains("\\target\\debug\\") || lower.contains("\\target\\release\\") {
        return InstallKind::NsisInstaller;
    }
    if lower.contains("\\program files") {
        return InstallKind::MsiInstaller;
    }
    InstallKind::PortableZip
}

fn select_asset(assets: &[GithubAsset]) -> Option<(&GithubAsset, InstallKind)> {
    #[cfg(target_os = "windows")]
    {
        let preferred = windows_install_kind();
        let nsis = assets.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.ends_with("-setup.exe") || (n.ends_with(".exe") && n.contains("setup"))
        });
        let msi = assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with(".msi"));
        let portable = assets.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.contains("portable") && n.ends_with(".zip")
        });
        let chosen = match preferred {
            InstallKind::NsisInstaller => nsis.map(|a| (a, InstallKind::NsisInstaller))
                .or_else(|| msi.map(|a| (a, InstallKind::MsiInstaller)))
                .or_else(|| portable.map(|a| (a, InstallKind::PortableZip))),
            InstallKind::MsiInstaller => msi.map(|a| (a, InstallKind::MsiInstaller))
                .or_else(|| nsis.map(|a| (a, InstallKind::NsisInstaller)))
                .or_else(|| portable.map(|a| (a, InstallKind::PortableZip))),
            InstallKind::PortableZip => portable.map(|a| (a, InstallKind::PortableZip))
                .or_else(|| nsis.map(|a| (a, InstallKind::NsisInstaller)))
                .or_else(|| msi.map(|a| (a, InstallKind::MsiInstaller))),
            InstallKind::BrowserFallback => None,
        };
        if chosen.is_some() {
            return chosen;
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(asset) = assets.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.ends_with(".dmg") || n.ends_with(".app.tar.gz")
        }) {
            return Some((asset, InstallKind::BrowserFallback));
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(asset) = assets.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.ends_with(".appimage") || n.ends_with(".deb") || n.ends_with(".rpm")
        }) {
            return Some((asset, InstallKind::BrowserFallback));
        }
    }
    None
}

fn http_client(timeout: Duration) -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(format!("VoxTether-Desktop/{APP_VERSION}"))
        .timeout(timeout)
        .build()?)
}

fn extract_asset_version(asset_name: &str) -> Option<String> {
    let lower = asset_name.to_ascii_lowercase();
    let trimmed = [".exe", ".msi", ".zip", ".dmg", ".appimage", ".deb", ".rpm"]
        .iter()
        .find_map(|ext| lower.strip_suffix(ext).map(|s| &asset_name[..s.len()]))
        .unwrap_or(asset_name);
    for part in trimmed.split('_') {
        let candidate = part.trim_start_matches(['v', 'V']);
        let core = candidate.split('-').next().unwrap_or("");
        let mut nums = core.split('.');
        let valid = nums
            .next()
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            && nums
                .next()
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            && nums
                .next()
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            && nums.next().is_none();
        if valid {
            return Some(candidate.to_string());
        }
    }
    None
}

pub async fn check_latest_release() -> Result<Option<UpdateInfo>> {
    let client = http_client(Duration::from_secs(15))?;
    let response = client
        .get(LATEST_RELEASE_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .context("Could not reach GitHub for updates")?;
    ensure!(
        response.status().is_success(),
        "Update check failed (HTTP {})",
        response.status()
    );
    let release: GithubRelease = response.json().await.context("Invalid release metadata")?;
    let remote_version = release.tag_name.trim().trim_start_matches(['v', 'V']).to_string();
    if remote_version.is_empty() {
        return Ok(None);
    }
    let selected = select_asset(&release.assets);
    let effective_version = selected
        .as_ref()
        .and_then(|(asset, _)| extract_asset_version(&asset.name))
        .unwrap_or_else(|| remote_version.clone());
    if compare_semver(&effective_version, APP_VERSION) != Ordering::Greater {
        return Ok(None);
    }
    if let Some((asset, kind)) = selected
        && asset.browser_download_url.starts_with("https://")
    {
        return Ok(Some(UpdateInfo {
            version: effective_version,
            notes: release.body.trim().to_string(),
            asset_name: asset.name.clone(),
            download_url: asset.browser_download_url.clone(),
            size: asset.size,
            html_url: release.html_url,
            install_kind: kind,
        }));
    }
    if release.html_url.starts_with("https://") {
        return Ok(Some(UpdateInfo {
            version: effective_version,
            notes: release.body.trim().to_string(),
            asset_name: String::new(),
            download_url: String::new(),
            size: 0,
            html_url: release.html_url,
            install_kind: InstallKind::BrowserFallback,
        }));
    }
    Ok(None)
}

pub async fn download_and_launch(
    update: &UpdateInfo,
    mut on_progress: impl FnMut(u64, Option<u64>, u64),
) -> Result<bool> {
    if update.install_kind == InstallKind::BrowserFallback || update.download_url.is_empty() {
        ensure!(
            update.html_url.starts_with("https://"),
            "Update page URL must use HTTPS"
        );
        open::that(&update.html_url).context("Could not open release page")?;
        return Ok(false);
    }
    ensure!(
        update.download_url.starts_with("https://"),
        "Update download URL must use HTTPS"
    );
    let dir = std::env::temp_dir().join("VoxTetherUpdate");
    std::fs::create_dir_all(&dir)?;
    let safe_name: String = update
        .asset_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe_name = if safe_name.is_empty() {
        format!("VoxTether_{}_update.bin", update.version)
    } else {
        safe_name
    };
    let part_path = dir.join(format!("{safe_name}.part"));
    let final_path = dir.join(&safe_name);
    let _ = std::fs::remove_file(&part_path);
    let _ = std::fs::remove_file(&final_path);

    let client = http_client(Duration::from_secs(300))?;
    let mut response = client
        .get(&update.download_url)
        .header("Accept", "application/octet-stream")
        .send()
        .await
        .context("Failed to download update")?;
    ensure!(
        response.status().is_success(),
        "Download failed (HTTP {})",
        response.status()
    );
    let total = response
        .content_length()
        .or((update.size > 0).then_some(update.size));
    on_progress(0, total, 0);

    use std::io::Write;
    let mut file = std::fs::File::create(&part_path)?;
    let mut downloaded = 0u64;
    let mut last_report = 0u64;
    let mut window_start = std::time::Instant::now();
    let mut window_bytes = 0u64;
    let mut speed_bps = 0u64;
    while let Some(chunk) = response.chunk().await? {
        file.write_all(&chunk)?;
        let n = chunk.len() as u64;
        downloaded += n;
        window_bytes += n;
        let elapsed_ms = window_start.elapsed().as_millis() as u64;
        if elapsed_ms >= 200 || downloaded - last_report >= 65536 || total.is_some_and(|t| downloaded >= t) {
            if elapsed_ms >= 200 {
                let sample = (window_bytes * 1000) / elapsed_ms.max(1);
                speed_bps = if speed_bps == 0 {
                    sample
                } else {
                    (speed_bps * 3 + sample) / 4
                };
                window_start = std::time::Instant::now();
                window_bytes = 0;
            }
            last_report = downloaded;
            on_progress(downloaded, total, speed_bps);
        }
    }
    file.sync_all()?;
    drop(file);

    let written = std::fs::metadata(&part_path)?.len();
    ensure!(written > 0, "Downloaded update file is empty");
    if update.size > 0 {
        ensure!(
            written == update.size,
            "Downloaded file size mismatch ({written} of {} bytes)",
            update.size
        );
    }
    std::fs::rename(&part_path, &final_path)?;
    on_progress(written, total.or(Some(written)), speed_bps);

    launch_windows_installer(&final_path, update.install_kind)?;
    Ok(true)
}

#[cfg(target_os = "windows")]
fn launch_windows_installer(path: &PathBuf, kind: InstallKind) -> Result<()> {
    match kind {
        InstallKind::NsisInstaller => {
            std::process::Command::new(path)
                .spawn()
                .context("Could not launch installer")?;
        }
        InstallKind::MsiInstaller => {
            std::process::Command::new("msiexec")
                .arg("/i")
                .arg(path)
                .spawn()
                .context("Could not launch MSI installer")?;
        }
        InstallKind::PortableZip => {
            let exe = std::env::current_exe()?;
            let exe_dir = exe.parent().context("Missing executable folder")?;
            let pid = std::process::id();
            let staging = std::env::temp_dir().join("VoxTetherUpdate").join("extracted");
            let esc = |p: &std::path::Path| p.to_string_lossy().replace('\'', "''");
            let script = format!(
                "Wait-Process -Id {pid} -Timeout 15 -ErrorAction SilentlyContinue; \
                 if (Test-Path '{staging}') {{ Remove-Item -LiteralPath '{staging}' -Recurse -Force }}; \
                 Expand-Archive -LiteralPath '{zip}' -DestinationPath '{staging}' -Force; \
                 $files = Get-ChildItem -LiteralPath '{staging}' -File; \
                 $dirs = Get-ChildItem -LiteralPath '{staging}' -Directory; \
                 $src = if ($files.Count -eq 0 -and $dirs.Count -eq 1) {{ $dirs[0].FullName }} else {{ '{staging}' }}; \
                 Copy-Item -Path (Join-Path $src '*') -Destination '{dest}' -Recurse -Force; \
                 Remove-Item -LiteralPath '{staging}','{zip}' -Recurse -Force -ErrorAction SilentlyContinue; \
                 Start-Process -FilePath '{exe}'",
                pid = pid,
                staging = esc(&staging),
                zip = esc(path),
                dest = esc(exe_dir),
                exe = esc(&exe),
            );
            std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
                .spawn()
                .context("Could not start portable updater")?;
        }
        InstallKind::BrowserFallback => {}
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn launch_windows_installer(_path: &PathBuf, _kind: InstallKind) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering_handles_tags_and_prereleases() {
        assert_eq!(compare_semver("0.3.1", "0.3.0"), Ordering::Greater);
        assert_eq!(compare_semver("v0.4.0", "0.3.9"), Ordering::Greater);
        assert_eq!(compare_semver("1.0.0", "1.0.0-rc1"), Ordering::Greater);
        assert_eq!(compare_semver("0.3.0", "v0.3.0"), Ordering::Equal);
        assert_eq!(compare_semver("0.2.9", "0.3.0"), Ordering::Less);
    }

    #[test]
    fn selects_windows_release_asset() {
        let assets = vec![
            GithubAsset {
                name: "VoxTether_0.4.0_android.apk".into(),
                browser_download_url: "https://github.com/example/a.apk".into(),
                size: 100,
            },
            GithubAsset {
                name: "VoxTether_0.4.0_x64-setup.exe".into(),
                browser_download_url: "https://github.com/example/setup.exe".into(),
                size: 200,
            },
        ];
        #[cfg(target_os = "windows")]
        {
            let selected = select_asset(&assets).expect("asset");
            assert_eq!(selected.0.name, "VoxTether_0.4.0_x64-setup.exe");
        }
        #[cfg(not(target_os = "windows"))]
        let _ = assets;
    }
}
