#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

#[cfg(target_os = "macos")]
mod accessory_mac;
mod audio;
mod containers;
mod discovery;
mod effects;
mod noise;
mod pairing;
mod protocol;
mod recording;
mod session;
mod shortcuts;
mod updater;
mod voice;
#[cfg(target_os = "linux")]
mod wayland;

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use session::App;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{
    Manager, State, WebviewWindowBuilder, WindowEvent,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
};

type Reply<T> = std::result::Result<T, String>;
fn reply<T>(value: Result<T>) -> Reply<T> {
    value.map_err(|error| format!("{error:#}"))
}

#[tauri::command]
fn window_minimize(window: tauri::WebviewWindow) {
    let _ = window.minimize();
}

#[tauri::command]
fn window_toggle_maximize(window: tauri::WebviewWindow) -> bool {
    let maximized = window.is_maximized().unwrap_or(false);
    if maximized {
        let _ = window.unmaximize();
        false
    } else {
        let _ = window.maximize();
        true
    }
}

#[tauri::command]
fn window_is_maximized(window: tauri::WebviewWindow) -> bool {
    window.is_maximized().unwrap_or(false)
}

#[tauri::command]
fn window_close(window: tauri::WebviewWindow) {
    let _ = window.close();
}

#[tauri::command]
fn window_drag(window: tauri::WebviewWindow) {
    let _ = window.start_dragging();
}

#[tauri::command]
fn snapshot(app: State<App>) -> session::Snapshot {
    app.snapshot()
}

#[tauri::command]
fn set_visualization(app: State<App>, style: session::Visualization) -> Reply<()> {
    reply(app.persist(|prefs| prefs.visualization = style))?;
    app.0.style_changed.notify_one();
    Ok(())
}

fn apply_window_theme(window: &tauri::WebviewWindow, theme: session::Theme) {
    let target = match theme {
        session::Theme::System => None,
        session::Theme::Light => Some(tauri::Theme::Light),
        session::Theme::Dark => Some(tauri::Theme::Dark),
    };
    let _ = window.set_theme(target);
}

#[tauri::command]
fn set_theme(app: State<App>, window: tauri::WebviewWindow, theme: session::Theme) -> Reply<()> {
    reply(app.persist(|prefs| prefs.theme = theme))?;
    apply_window_theme(&window, theme);
    Ok(())
}

#[tauri::command]
fn live_waveform(app: State<App>) -> Vec<f32> {
    app.0.status.lock().unwrap().waveform.to_vec()
}

#[tauri::command]
async fn measure_threshold(app: State<'_, App>) -> Reply<i32> {
    let mut samples = Vec::with_capacity(50);
    for _ in 0..50 {
        let (stage, input) = {
            let status = app.0.status.lock().unwrap();
            (status.stage, status.input)
        };
        if stage != "Streaming" {
            return Err("Connect your phone to measure the noise floor.".into());
        }
        samples.push(input);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    samples.sort_by(f32::total_cmp);
    let p90 = samples[(samples.len() * 9) / 10].max(1e-5);
    let db = (20.0 * p90.log10() + 4.0).round().clamp(-90.0, 0.0) as i32;
    Ok(db)
}

#[derive(Clone)]
struct TrayPrefs {
    autostart: CheckMenuItem<tauri::Wry>,
    close_to_tray: CheckMenuItem<tauri::Wry>,
}

#[tauri::command]
fn set_close_to_tray(
    app: State<App>,
    tray_prefs: State<TrayPrefs>,
    enabled: bool,
) -> Reply<()> {
    reply(app.persist(|prefs| prefs.close_to_tray = enabled))?;
    let _ = tray_prefs.close_to_tray.set_checked(enabled);
    Ok(())
}

#[tauri::command]
fn set_suppress_version_warning(app: State<App>, suppressed: bool) -> Reply<()> {
    reply(app.persist(|prefs| prefs.suppress_version_warning = suppressed))
}

#[tauri::command]
fn set_auto_update(app: State<App>, enabled: bool) -> Reply<()> {
    reply(app.persist(|prefs| prefs.auto_update = enabled))
}

const DAILY_UPDATE_INTERVAL_MS: u64 = 24 * 60 * 60 * 1000;

fn current_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn record_update_check(app: &App) {
    let now = current_epoch_ms();
    let _ = app.persist(|prefs| {
        prefs.last_update_check_ms = now;
        prefs.last_update_check_version = updater::APP_VERSION.to_string();
    });
}

#[tauri::command]
async fn check_updates(app: State<'_, App>) -> Reply<Option<updater::UpdateInfo>> {
    {
        let mut update = app.0.update.lock().unwrap();
        if update.checking || update.downloading {
            return Ok(update.available.clone());
        }
        update.checking = true;
        update.error.clear();
        update.message = "Checking for updates…".into();
    }
    let result = updater::check_latest_release().await;
    if result.is_ok() {
        record_update_check(&app);
    }
    let mut update = app.0.update.lock().unwrap();
    update.checking = false;
    match result {
        Ok(Some(info)) => {
            update.message = format!("Update available: v{}", info.version);
            update.available = Some(info.clone());
            Ok(Some(info))
        }
        Ok(None) => {
            update.available = None;
            update.message = format!("Up to date (v{})", updater::APP_VERSION);
            Ok(None)
        }
        Err(err) => {
            let msg = format!("{err:#}");
            update.error = msg.clone();
            update.message = msg.clone();
            Err(msg)
        }
    }
}

#[tauri::command]
async fn install_update(handle: tauri::AppHandle, app: State<'_, App>) -> Reply<()> {
    let info = {
        let mut update = app.0.update.lock().unwrap();
        if update.downloading {
            return Ok(());
        }
        let info = update
            .available
            .clone()
            .ok_or_else(|| "No update available".to_string())?;
        update.downloading = true;
        update.downloaded_bytes = 0;
        update.total_bytes = (info.size > 0).then_some(info.size);
        update.speed_bps = 0;
        update.error.clear();
        update.message = "Downloading update…".into();
        info
    };
    let state = app.inner().clone();
    let result = updater::download_and_launch(&info, |downloaded, total, speed_bps| {
        let mut update = state.0.update.lock().unwrap();
        update.downloaded_bytes = downloaded;
        if total.is_some() {
            update.total_bytes = total;
        }
        update.speed_bps = speed_bps;
    })
    .await;
    match result {
        Ok(should_exit) => {
            {
                let mut update = app.0.update.lock().unwrap();
                update.downloading = false;
                update.speed_bps = 0;
                update.message = if should_exit {
                    "Launching installer…".into()
                } else {
                    "Opened release page in browser.".into()
                };
            }
            if should_exit {
                let exit_handle = handle.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(150));
                    quit_app(&exit_handle);
                });
            }
            Ok(())
        }
        Err(err) => {
            let msg = format!("{err:#}");
            let mut update = app.0.update.lock().unwrap();
            update.downloading = false;
            update.speed_bps = 0;
            update.error = msg.clone();
            update.message = msg.clone();
            Err(msg)
        }
    }
}

#[tauri::command]
fn pairing_mode(app: State<App>, usb: bool) {
    let switching = {
        let status = app.0.status.lock().unwrap();
        status.usb != usb
            && matches!(
                status.stage,
                "Connecting" | "Reconnecting" | "Pairing" | "Error"
            )
    };
    if switching {
        let _ = app.close_link_ex(true, false);
    }
    if usb {
        let usb_ids: Vec<String> = app
            .0
            .prefs
            .lock()
            .unwrap()
            .peers
            .iter()
            .filter(|peer| peer.usb)
            .map(protocol::Peer::id)
            .collect();
        let mut suppressed = app.0.suppressed_peers.lock().unwrap();
        for id in usb_ids {
            suppressed.remove(&id);
        }
    }
    *app.0.auto_usb.lock().unwrap() = usb;
    *app.0.invite.lock().unwrap() = None;
}

#[tauri::command]
async fn pairing_poll(app: State<'_, App>, usb: bool) -> Reply<String> {
    let idle = || matches!(app.0.status.lock().unwrap().stage, "Idle" | "Error");
    if !idle() {
        return Ok(String::new());
    }
    if !usb {
        return reply(pairing::wifi(&app));
    }
    let generation = *app.0.cancel.borrow();
    let auto_usb = *app.0.auto_usb.lock().unwrap();
    let has_wired = !app.0.wired.lock().unwrap().is_empty();
    let poll = tauri::async_runtime::spawn_blocking(move || pairing::probe_usb(auto_usb, has_wired))
        .await
        .map_err(|e| e.to_string())?;
    let (address, code) = match poll {
        pairing::UsbPoll::Status(message) => return Ok(message),
        pairing::UsbPoll::Pair { address, code } => (address, code),
    };
    if *app.0.cancel.borrow() != generation || !idle() || !*app.0.auto_usb.lock().unwrap() {
        return Ok(String::new());
    }
    let (pin, _) = reply(protocol::pairing_code(&code))?;
    let matched = {
        let prefs = app.0.prefs.lock().unwrap();
        prefs
            .peers
            .iter()
            .find(|p| p.usb && p.pin == pin)
            .or_else(|| prefs.peers.iter().find(|p| p.pin == pin))
            .cloned()
    };
    if let Some(peer) = &matched
        && app.0.suppressed_peers.lock().unwrap().contains(&peer.id())
    {
        return Ok("Select USB again to reconnect.".into());
    }
    if matched.is_none() {
        *app.0.auto_usb.lock().unwrap() = false;
    }
    let peer_name = matched
        .as_ref()
        .map(|p| p.name.clone())
        .unwrap_or_else(|| "USB phone".into());
    let peer_service = matched.as_ref().and_then(|p| p.service.clone());
    let peer_id = matched.as_ref().map(protocol::Peer::id);
    reply(app.launch_link(
        address,
        peer_name,
        true,
        matched.is_none().then_some(code),
        peer_service,
        peer_id,
    ))?;
    Ok(String::new())
}

#[tauri::command(rename_all = "snake_case")]
fn connect(
    app: State<App>,
    address: String,
    name: String,
    usb: bool,
    code: Option<String>,
    service: Option<String>,
    peer_id: Option<String>,
) -> Reply<()> {
    let normalized = reply(protocol::parse_address(&address))?.to_string();
    let name = name.trim().chars().take(80).collect::<String>();
    reply(app.launch_link(
        normalized,
        if name.is_empty() {
            "Android phone".into()
        } else {
            name
        },
        usb,
        code,
        service,
        peer_id,
    ))
}

#[tauri::command]
fn disconnect(app: State<App>) -> Reply<()> {
    reply(app.close_link(true))
}

#[tauri::command(rename_all = "snake_case")]
fn forget(app: State<App>, address: String, usb: bool, peer_id: Option<String>) -> Reply<()> {
    let active_address = app.0.status.lock().unwrap().address.clone();
    let matching_active = active_address == address
        || peer_id.as_deref().is_some_and(|id| {
            app.0
                .prefs
                .lock()
                .unwrap()
                .peers
                .iter()
                .any(|peer| peer.usb == usb && peer.id() == id && peer.address == active_address)
        });
    if matching_active {
        reply(app.close_link_ex(true, false))?;
    }
    if let Some(id) = peer_id.as_deref() {
        app.0.suppressed_peers.lock().unwrap().remove(id);
    }
    reply(app.persist(|prefs| {
        prefs.peers.retain(|peer| {
            if peer.usb != usb {
                return true;
            }
            if let Some(id) = peer_id.as_deref() {
                peer.id() != id
            } else {
                peer.address != address
            }
        });
    }))
}

#[tauri::command]
fn mute(app: State<App>) {
    app.toggle_mute();
}

#[tauri::command]
fn hold_mute(app: State<App>, held: bool) {
    *app.0.hold_mute.lock().unwrap() = held;
}

#[tauri::command]
fn audio_defaults() -> audio::Settings {
    audio::Settings::default()
}

#[tauri::command]
fn effects_meter(app: State<App>, spectrum: bool) -> effects::meter::Reading {
    app.0.meter.read(spectrum)
}

#[tauri::command]
async fn set_audio(app: State<'_, App>, mut settings: audio::Settings, preview: bool) -> Reply<()> {
    settings.clamp();
    let mode = app.0.prefs.lock().unwrap().audio.mode;
    if preview {
        // A drag may preview tone controls but must never change push-to-talk.
        settings.mode = mode;
        *app.0.audio_preview.lock().unwrap() = Some(settings);
        return Ok(());
    }
    let state = app.inner().clone();
    let changed = mode != settings.mode;
    let result = tauri::async_runtime::spawn_blocking(move || {
        state.persist(|prefs| prefs.audio = settings)
    }).await;
    *app.0.audio_preview.lock().unwrap() = None;
    reply(result.map_err(anyhow::Error::from).and_then(|result| result))?;
    if changed {
        *app.0.ptt_held.lock().unwrap() = false;
        *app.0.hold_mute.lock().unwrap() = false;
        *app.0.manual_mute.lock().unwrap() = false;
    }
    Ok(())
}

#[tauri::command]
fn set_hotkeys(app: State<App>, keys: shortcuts::Hotkeys) -> Reply<()> {
    reply(keys.validate())?;
    reply(app.persist(|prefs| prefs.hotkeys = keys))
}

#[tauri::command]
fn choose_output(app: State<App>, id: Option<String>) -> Reply<()> {
    reply(app.persist(|prefs| prefs.output = id))
}

#[tauri::command]
async fn refresh_outputs(app: State<'_, App>) -> Reply<()> {
    let found = tauri::async_runtime::spawn_blocking(audio::endpoints)
        .await
        .map_err(|error| error.to_string())?;
    *app.0.endpoints.lock().unwrap() = reply(found)?;
    Ok(())
}

#[tauri::command]
async fn audio_setup() -> Reply<()> {
    reply(
        tauri::async_runtime::spawn_blocking(audio::setup)
            .await
            .map_err(|error| error.to_string())?,
    )
}

#[tauri::command]
async fn usb_accessory() -> Reply<()> {
    #[cfg(target_os = "macos")]
    return reply(
        tauri::async_runtime::spawn_blocking(accessory_mac::prepare)
            .await
            .map_err(|error| error.to_string())?,
    );
    #[cfg(not(target_os = "macos"))]
    return Err(
        "Enable USB tethering in your Android settings. VoxTether will find the wired interface."
            .into(),
    );
}

#[tauri::command]
fn set_autostart(app: State<App>, tray_prefs: State<TrayPrefs>, enabled: bool) -> Reply<()> {
    reply(configure_autostart(enabled))?;
    reply(app.persist(|prefs| prefs.autostart = enabled))?;
    let _ = tray_prefs.autostart.set_checked(enabled);
    Ok(())
}

#[cfg(target_os = "windows")]
fn configure_autostart(enabled: bool) -> Result<()> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Run")?;
    if enabled {
        key.set_value(
            "VoxTether",
            &format!("\"{}\" --tray", std::env::current_exe()?.display()),
        )?;
    } else if let Err(error) = key.delete_value("VoxTether") {
        if error.kind() != std::io::ErrorKind::NotFound {
            return Err(error.into());
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn configure_autostart(enabled: bool) -> Result<()> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .context("No config directory")?;
    let autostart = config.join("autostart");
    let file = autostart.join("com.asdk.voxtether.desktop");
    if enabled {
        std::fs::create_dir_all(autostart)?;
        let exe = std::env::current_exe()?
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%");
        std::fs::write(
            file,
            format!("[Desktop Entry]\nType=Application\nName=VoxTether\nExec=\"{exe}\" --tray\n"),
        )?;
    } else if file.exists() {
        std::fs::remove_file(file)?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn configure_autostart(enabled: bool) -> Result<()> {
    let home = PathBuf::from(std::env::var_os("HOME").context("No home directory")?);
    let agents = home.join("Library/LaunchAgents");
    let file = agents.join("com.asdk.voxtether.plist");
    let domain = format!("gui/{}", unsafe { libc::getuid() });
    let _ = std::process::Command::new("launchctl")
        .args(["bootout", &domain])
        .arg(&file)
        .output();
    if enabled {
        std::fs::create_dir_all(agents)?;
        let executable = std::env::current_exe()?
            .to_string_lossy()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        std::fs::write(
            &file,
            format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Label</key><string>com.asdk.voxtether</string><key>ProgramArguments</key><array><string>{executable}</string><string>--tray</string></array><key>RunAtLoad</key><true/></dict></plist>"#
            ),
        )?;
    } else if file.exists() {
        std::fs::remove_file(file)?;
    }
    Ok(())
}

#[tauri::command]
fn record_start(app: State<App>, container: recording::Container, processed: bool) -> Reply<()> {
    reply(app.start_recording(container, processed))
}
#[tauri::command]
fn record_pause(app: State<App>) -> Reply<()> {
    reply(session::pause_recording(&app))
}
#[tauri::command]
fn record_stop(app: State<App>) -> Reply<()> {
    reply(app.stop_recording())
}
#[tauri::command]
fn record_marker(app: State<App>, label: String) -> Reply<()> {
    reply(app.mark(label))
}

#[tauri::command]
fn library(app: State<App>) -> Reply<Vec<recording::Take>> {
    reply(recording::library(&app.0.recordings))
}

#[derive(Serialize)]
struct Playback {
    path: PathBuf,
    peaks: Vec<f32>,
}

#[tauri::command]
async fn playback(app: State<'_, App>, id: String) -> Reply<Playback> {
    let root = app.0.recordings.clone();
    let job = tauri::async_runtime::spawn_blocking(move || {
        let take = recording::get(&root, &id)?;
        let path = take.path(&root);
        let peaks = recording::waveform(&root, &take)?;
        Ok(Playback { path, peaks })
    })
    .await
    .map_err(|error| error.to_string())?;
    reply(job)
}

#[tauri::command]
fn rename_take(app: State<App>, id: String, name: String) -> Reply<()> {
    reply(recording::rename(&app.0.recordings, &id, name))
}

#[tauri::command]
fn rename_marker(app: State<App>, id: String, index: usize, label: String) -> Reply<()> {
    reply(recording::rename_marker(&app.0.recordings, &id, index, label))
}

#[tauri::command]
fn delete_take(app: State<App>, id: String) -> Reply<()> {
    reply(recording::delete(&app.0.recordings, &id))?;
    let mut last = app.0.last_take_id.lock().unwrap();
    if last.as_deref() == Some(id.as_str()) {
        *last = None;
    }
    Ok(())
}

#[tauri::command]
async fn trim_take(
    app: State<'_, App>,
    id: String,
    start: f64,
    end: f64,
    replace: bool,
) -> Reply<()> {
    let root = app.0.recordings.clone();
    reply(
        tauri::async_runtime::spawn_blocking(move || {
            let take = recording::get(&root, &id)?;
            ensure!(
                start.is_finite() && start >= 0.0 && end.is_finite() && end > start,
                "Invalid trim range"
            );
            let rate = take.format.rate as f64;
            recording::trim(
                &root,
                &take,
                (start * rate).round() as u64,
                (end * rate).round() as u64,
                replace,
            )
        })
        .await
        .map_err(|error| error.to_string())?,
    )
}

#[tauri::command]
async fn export_take(app: State<'_, App>, id: String) -> Reply<()> {
    let root = app.0.recordings.clone();
    reply(
        tauri::async_runtime::spawn_blocking(move || {
            let take = recording::get(&root, &id)?;
            let source = take.path(&root);
            let extension = source
                .extension()
                .and_then(|value| value.to_str())
                .context("Missing file extension")?;
            let name: String = take
                .name
                .chars()
                .map(|c| {
                    if "\\/:*?\"<>|".contains(c) || c.is_control() {
                        '_'
                    } else {
                        c
                    }
                })
                .collect();
            if let Some(destination) = rfd::FileDialog::new()
                .set_file_name(format!("{name}.{extension}"))
                .save_file()
            {
                let source_path = source.canonicalize()?;
                if destination
                    .canonicalize()
                    .is_ok_and(|path| path == source_path)
                {
                    return Ok(());
                }
                std::fs::copy(&source, &destination)?;
                if extension == "flac" && !take.markers.is_empty() {
                    recording::save_json(
                        &destination.with_extension("markers.json"),
                        &take.markers,
                    )?;
                }
            }
            Ok(())
        })
        .await
        .map_err(|error| error.to_string())?,
    )
}

#[tauri::command]
fn reveal_take(app: State<App>, id: String) -> Reply<()> {
    reply((|| {
        let take = recording::get(&app.0.recordings, &id)?;
        let path = take.path(&app.0.recordings);
        if cfg!(target_os = "windows") {
            std::process::Command::new("explorer.exe")
                .arg(format!("/select,{}", path.display()))
                .spawn()?;
        } else if cfg!(target_os = "macos") {
            std::process::Command::new("open")
                .arg("-R")
                .arg(path)
                .spawn()?;
        } else {
            open::that(&app.0.recordings)?;
        }
        Ok(())
    })())
}

#[tauri::command]
fn open_link(destination: String) -> Reply<()> {
    let url = match destination.as_str() {
        "creator" => "https://github.com/theonlyasdk",
        "source" => "https://github.com/theonlyasdk/VoxTether",
        "feedback" => "https://github.com/theonlyasdk/VoxTether/issues",
        "broadcast" => "https://www.nvidia.com/en-us/geforce/broadcasting/broadcast-app/",
        "website" => "https://theonlyasdk.github.io/",
        _ => return Err("Unknown link".into()),
    };
    open::that(url).map_err(|error| error.to_string())
}

#[tauri::command]
fn open_url(url: String) -> Reply<()> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only HTTP(S) URLs are supported".into());
    }
    open::that(url).map_err(|error| error.to_string())
}

fn show_main_window(handle: &tauri::AppHandle) {
    if let Some(window) = handle.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

#[cfg(target_os = "windows")]
fn copy_utf16(dest: &mut [u16], text: &str) {
    dest.fill(0);
    let limit = dest.len().saturating_sub(1);
    for (dst, unit) in dest[..limit].iter_mut().zip(text.encode_utf16()) {
        *dst = unit;
    }
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn find_tray_hwnd(
    hwnd: windows::Win32::Foundation::HWND,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::core::BOOL {
    use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowThreadProcessId};
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == std::process::id() {
        let mut class_buf = [0u16; 32];
        let len = unsafe { GetClassNameW(hwnd, &mut class_buf) } as usize;
        if len > 0 && String::from_utf16_lossy(&class_buf[..len]) == "tray_icon_app" {
            let out = unsafe { &mut *(lparam.0 as *mut windows::Win32::Foundation::HWND) };
            *out = hwnd;
            return false.into();
        }
    }
    true.into()
}

#[cfg(target_os = "windows")]
fn send_windows_tray_notification(title: &str, body: &str) -> bool {
    use windows::Win32::{
        Foundation::{HWND, LPARAM},
        UI::{
            Shell::{NIF_INFO, NIIF_INFO, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW},
            WindowsAndMessaging::EnumWindows,
        },
    };
    let mut tray_hwnd = HWND::default();
    unsafe {
        let _ = EnumWindows(
            Some(find_tray_hwnd),
            LPARAM(&mut tray_hwnd as *mut HWND as isize),
        );
    }
    if tray_hwnd.0.is_null() {
        return false;
    }
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: tray_hwnd,
        uID: 1,
        uFlags: NIF_INFO,
        dwInfoFlags: NIIF_INFO,
        ..Default::default()
    };
    copy_utf16(&mut nid.szInfoTitle, title);
    copy_utf16(&mut nid.szInfo, body);
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() }
}

fn notify_tray_once(state: &App) {
    let already_shown = state.0.prefs.lock().unwrap().tray_notice_shown;
    if already_shown {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        if send_windows_tray_notification(
            "VoxTether closed to tray",
            "VoxTether is still running in the system tray. Open it from the tray icon or turn off Close to tray in Settings.",
        ) {
            let _ = state.persist(|prefs| prefs.tray_notice_shown = true);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = state.persist(|prefs| prefs.tray_notice_shown = true);
    }
}

#[cfg(target_os = "windows")]
fn descendant_app_pids(root_pid: u32) -> Vec<u32> {
    use std::collections::{HashSet, VecDeque};
    use windows::Win32::{
        Foundation::CloseHandle,
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };
    let mut entries: Vec<(u32, u32, String)> = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    if unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok() {
        loop {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]).to_ascii_lowercase();
            entries.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
            if unsafe { Process32NextW(snapshot, &mut entry) }.is_err() {
                break;
            }
        }
    }
    unsafe {
        let _ = CloseHandle(snapshot);
    }

    let mut targets = Vec::new();
    let mut visited = HashSet::from([root_pid]);
    let mut queue = VecDeque::from([root_pid]);
    while let Some(parent) = queue.pop_front() {
        for (pid, ppid, name) in &entries {
            if *ppid == parent
                && visited.insert(*pid)
                && matches!(name.as_str(), "msedgewebview2.exe" | "voxtether.exe")
            {
                targets.push(*pid);
                queue.push_back(*pid);
            }
        }
    }
    targets
}

fn cleanup_app_subprocesses() {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::{
            Foundation::CloseHandle,
            System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess},
        };
        let root_pid = std::process::id();
        for _ in 0..10 {
            if descendant_app_pids(root_pid).is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        for pid in descendant_app_pids(root_pid) {
            if let Ok(handle) = unsafe { OpenProcess(PROCESS_TERMINATE, false, pid) } {
                unsafe {
                    let _ = TerminateProcess(handle, 0);
                    let _ = CloseHandle(handle);
                }
            }
        }
    }
}

fn prepare_quit(handle: &tauri::AppHandle, destroy_windows: bool) {
    static STOPPING: AtomicBool = AtomicBool::new(false);
    let first = !STOPPING.swap(true, Ordering::AcqRel);
    let state = handle.state::<App>();
    if first {
        state.0.shutdown.store(true, Ordering::Release);
        state.0.browser.shutdown();
        let _ = state.close_link(false);
        if let Some(writer) = state.0.recording.lock().unwrap().take() {
            let _ = writer.stop();
        }
        while *state.0.saving.lock().unwrap() {
            std::thread::sleep(Duration::from_millis(50));
        }
        if let Some(tray) = handle.remove_tray_by_id("main") {
            let _ = tray.set_visible(false);
        }
    }
    if destroy_windows {
        for (_, win) in handle.webview_windows() {
            let _ = win.hide();
            let _ = win.destroy();
        }
    }
}

fn quit_app(handle: &tauri::AppHandle) {
    prepare_quit(handle, true);
    handle.exit(0);
}

fn main() {
    if let Err(error) = entry() {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}

fn entry() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "--verify-capture") {
        #[cfg(target_os = "windows")]
        {
            let (samples, rms) = audio::capture_rms(3000)?;
            println!("CABLE Output: {samples} samples, RMS {rms:.8}");
            ensure!(
                samples != 0 && rms > 0.0001,
                "No audible signal at the Windows capture endpoint"
            );
            return Ok(());
        }
        #[cfg(not(target_os = "windows"))]
        bail!("Direct WASAPI capture verification is only available on Windows");
    }
    if args.first().is_some_and(|arg| arg == "--verify-receiver") {
        return verify_receiver(&args[1..]);
    }
    let hidden = args.iter().any(|arg| arg == "--tray");
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|handle, args, _cwd| {
            if !args.iter().any(|arg| arg == "--tray") {
                show_main_window(handle);
            }
        }))
        .invoke_handler(tauri::generate_handler![
            window_minimize,
            window_toggle_maximize,
            window_is_maximized,
            window_close,
            window_drag,
            snapshot,
            pairing_mode,
            pairing_poll,
            set_close_to_tray,
            set_suppress_version_warning,
            set_auto_update,
            check_updates,
            install_update,
            set_visualization,
            set_theme,
            live_waveform,
            measure_threshold,
            connect,
            disconnect,
            forget,
            mute,
            hold_mute,
            set_audio,
            audio_defaults,
            effects_meter,
            set_hotkeys,
            choose_output,
            refresh_outputs,
            audio_setup,
            open_link,
            open_url,
            usb_accessory,
            set_autostart,
            record_start,
            record_pause,
            record_stop,
            record_marker,
            library,
            playback,
            rename_take,
            rename_marker,
            delete_take,
            trim_take,
            export_take,
            reveal_take
        ])
        .setup(move |app| {
            let base = if cfg!(target_os = "windows") {
                app.path().local_data_dir()?
            } else {
                app.path().data_dir()?
            };
            let mut root = base.join("ASDK").join("VoxTether");
            if cfg!(debug_assertions) {
                if let Some(debug) = std::env::var_os("VOXTETHER_DEBUG_DATA") {
                    root = PathBuf::from(debug);
                }
            }
            let state = App::new(root.clone())?;
            app.asset_protocol_scope()
                .allow_directory(&state.0.recordings, false)?;
            let config = &app.config().app.windows[0];
            let builder = WebviewWindowBuilder::from_config(app, config)?.visible(!hidden);
            let builder = if cfg!(target_os = "macos") {
                builder.incognito(true)
            } else {
                builder.data_directory(root.join("WebView"))
            };
            let window = builder.build()?;
            app.manage(state.clone());
            let (autostart_enabled, close_to_tray_enabled, theme) = {
                let prefs = state.0.prefs.lock().unwrap();
                (prefs.autostart, prefs.close_to_tray, prefs.theme)
            };
            apply_window_theme(&window, theme);
            let open = MenuItem::with_id(app, "open", "Open VoxTether", true, None::<&str>)?;
            let mute =
                MenuItem::with_id(app, "mute", "Toggle microphone mute", true, None::<&str>)?;
            let stop =
                MenuItem::with_id(app, "disconnect", "Disconnect phone", true, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let autostart_item = CheckMenuItem::with_id(
                app,
                "autostart",
                "Start at startup",
                true,
                autostart_enabled,
                None::<&str>,
            )?;
            let close_to_tray_item = CheckMenuItem::with_id(
                app,
                "close_to_tray",
                "Keep in tray",
                true,
                close_to_tray_enabled,
                None::<&str>,
            )?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            let quit = MenuItem::with_id(app, "quit", "Quit VoxTether", true, None::<&str>)?;
            app.manage(TrayPrefs {
                autostart: autostart_item.clone(),
                close_to_tray: close_to_tray_item.clone(),
            });
            let menu = Menu::with_items(
                app,
                &[
                    &open,
                    &mute,
                    &stop,
                    &sep1,
                    &autostart_item,
                    &close_to_tray_item,
                    &sep2,
                    &quit,
                ],
            )?;
            let icon = app
                .default_window_icon()
                .cloned()
                .context("Missing VoxTether icon")?;
            let tray = TrayIconBuilder::with_id("main")
                .icon(icon)
                .tooltip("VoxTether")
                .menu(&menu)
                .on_menu_event(|handle, event| {
                    let state = handle.state::<App>();
                    match event.id.as_ref() {
                        "open" => show_main_window(handle),
                        "mute" => state.toggle_mute(),
                        "disconnect" => {
                            let _ = state.close_link(true);
                        }
                        "autostart" => {
                            let next = !state.0.prefs.lock().unwrap().autostart;
                            if configure_autostart(next).is_ok() {
                                let _ = state.persist(|prefs| prefs.autostart = next);
                            }
                            let actual = state.0.prefs.lock().unwrap().autostart;
                            let _ = handle.state::<TrayPrefs>().autostart.set_checked(actual);
                        }
                        "close_to_tray" => {
                            let next = !state.0.prefs.lock().unwrap().close_to_tray;
                            let _ = state.persist(|prefs| prefs.close_to_tray = next);
                            let actual = state.0.prefs.lock().unwrap().close_to_tray;
                            let _ = handle
                                .state::<TrayPrefs>()
                                .close_to_tray
                                .set_checked(actual);
                        }
                        "quit" => quit_app(handle),
                        _ => {}
                    }
                })
                .build(app)?;
            let tray_state = state.clone();
            std::thread::spawn(move || {
                while !tray_state.0.shutdown.load(Ordering::Acquire) {
                    let stage = tray_state.0.status.lock().unwrap().stage;
                    let mode = tray_state.0.prefs.lock().unwrap().audio.mode;
                    let description = if tray_state.muted(mode) {
                        "Muted"
                    } else {
                        stage
                    };
                    let _ = tray.set_tooltip(Some(format!("VoxTether · {description}")));
                    std::thread::sleep(Duration::from_millis(500));
                }
            });
            shortcuts::start(state.clone());
            state.start_autoconnect();
            let (auto_update, last_check_ms, last_check_version) = {
                let prefs = state.0.prefs.lock().unwrap();
                (
                    prefs.auto_update,
                    prefs.last_update_check_ms,
                    prefs.last_update_check_version.clone(),
                )
            };
            let version_updated =
                !last_check_version.is_empty() && last_check_version != updater::APP_VERSION;
            let effective_last_ms = if version_updated { 0 } else { last_check_ms };
            if auto_update
                && current_epoch_ms().saturating_sub(effective_last_ms) >= DAILY_UPDATE_INTERVAL_MS
            {
                let update_state = state.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    if let Ok(found) = updater::check_latest_release().await {
                        record_update_check(&update_state);
                        if let Some(info) = found {
                            let mut update = update_state.0.update.lock().unwrap();
                            update.message = format!("Update available: v{}", info.version);
                            update.available = Some(info);
                        }
                    }
                });
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<App>();
                if state.0.prefs.lock().unwrap().close_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                    notify_tray_once(&state);
                } else {
                    prepare_quit(window.app_handle(), false);
                }
            }
        })
        .build(tauri::generate_context!())?
        .run(|handle, event| {
            if let tauri::RunEvent::Exit = event {
                prepare_quit(handle, true);
                cleanup_app_subprocesses();
            }
        });
    cleanup_app_subprocesses();
    std::process::exit(0);
}

fn verify_receiver(args: &[String]) -> Result<()> {
    ensure!(
        args.len() == 3 || args.len() == 4,
        "Usage: --verify-receiver ADDRESS DATA_DIR SECONDS [usb]"
    );
    let address = protocol::parse_address(&args[0])?.to_string();
    let root = PathBuf::from(&args[1]);
    let seconds = args[2].parse::<u64>()?;
    let usb = args.get(3).is_some_and(|value| value == "usb");
    let state = App::new(root)?;
    let paired = state
        .0
        .prefs
        .lock()
        .unwrap()
        .peers
        .iter()
        .any(|peer| peer.address == address && peer.usb == usb);
    let code = if paired {
        None
    } else {
        eprintln!("Enter the phone pairing code on stdin, then approve on the phone.");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        Some(line)
    };
    state.launch_link(address, "Android phone".into(), usb, code, None, None)?;
    let start = std::time::Instant::now();
    let mut started = false;
    let mut pausing = false;
    let mut status = String::new();
    let mut peak = 0.0f32;
    let mut recording_start = None;
    loop {
        let info = state.snapshot();
        peak = peak.max(info.status.input);
        let current = format!("{} · {}", info.status.stage, info.status.problem);
        if current != status {
            println!("{current}");
            status = current;
        }
        if !started {
            if let Some(format) = info.status.format {
                println!("Negotiated: {}", serde_json::to_string(&format)?);
                state.start_recording(recording::Container::Wav, false)?;
                state.mark("Verification start".into())?;
                recording_start = Some(std::time::Instant::now());
                started = true;
            } else if start.elapsed() > Duration::from_secs(45) || info.status.stage == "Error" {
                bail!("No authenticated stream: {}", info.status.problem);
            }
        }
        if let Some(beginning) = recording_start {
            let elapsed = beginning.elapsed().as_secs();
            if !pausing && elapsed >= 2 {
                session::pause_recording(&state)?;
                std::thread::sleep(Duration::from_millis(400));
                session::pause_recording(&state)?;
                pausing = true;
            }
            if elapsed >= seconds {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    state.mark("Verification end".into())?;
    state.stop_recording()?;
    while *state.0.saving.lock().unwrap() {
        std::thread::sleep(Duration::from_millis(100));
    }
    let info = state.snapshot();
    println!(
        "Input peak {peak:.6}, output {}, underruns {}",
        info.output_device.format, info.output_device.underruns
    );
    ensure!(
        info.recording_problem.is_empty(),
        "{}",
        info.recording_problem
    );
    let takes = recording::library(&state.0.recordings)?;
    let take = takes.first().context("No finalized take")?;
    println!(
        "Recorded {} frames, {} markers, {} bytes",
        take.frames,
        take.markers.len(),
        take.size
    );
    Ok(())
}
