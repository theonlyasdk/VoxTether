#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

#[cfg(target_os = "macos")]
mod accessory_mac;
mod audio;
mod containers;
mod discovery;
mod noise;
mod pairing;
mod protocol;
mod recording;
mod session;
mod shortcuts;
mod voice;
#[cfg(target_os = "linux")]
mod wayland;

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use session::App;
use std::{path::PathBuf, time::Duration};
use tauri::{
    Manager, State, WebviewWindowBuilder, WindowEvent,
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
};

type Reply<T> = std::result::Result<T, String>;
fn reply<T>(value: Result<T>) -> Reply<T> {
    value.map_err(|error| format!("{error:#}"))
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

#[tauri::command]
fn live_waveform(app: State<App>) -> Vec<f32> {
    app.0.status.lock().unwrap().waveform.to_vec()
}

#[tauri::command]
fn set_close_to_tray(app: State<App>, enabled: bool) -> Reply<()> {
    reply(app.persist(|prefs| prefs.close_to_tray = enabled))
}

#[tauri::command]
fn pairing_mode(app: State<App>, usb: bool) {
    let switching = {
        let status = app.0.status.lock().unwrap();
        status.usb != usb && matches!(status.stage, "Connecting" | "Reconnecting" | "Pairing")
    };
    if switching {
        let _ = app.close_link(true);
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
    if !*app.0.auto_usb.lock().unwrap() {
        return Ok("Select USB again to resume automatic pairing.".into());
    }
    let result = tauri::async_runtime::spawn_blocking(pairing::probe)
        .await
        .map_err(|e| e.to_string())?;
    let (address, code) = reply(result)?;
    if *app.0.cancel.borrow() != generation || !idle() || !*app.0.auto_usb.lock().unwrap() {
        return Ok(String::new());
    }
    let (pin, _) = reply(protocol::pairing_code(&code))?;
    let known = app
        .0
        .prefs
        .lock()
        .unwrap()
        .peers
        .iter()
        .any(|p| p.usb && p.address == address && p.pin == pin);
    *app.0.auto_usb.lock().unwrap() = false;
    reply(app.launch_link(address, "USB phone".into(), true, (!known).then_some(code)))?;
    Ok(String::new())
}

#[tauri::command]
fn connect(
    app: State<App>,
    address: String,
    name: String,
    usb: bool,
    code: Option<String>,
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
    ))
}

#[tauri::command]
fn disconnect(app: State<App>) -> Reply<()> {
    reply(app.close_link(true))
}

#[tauri::command]
fn forget(app: State<App>, address: String, usb: bool) -> Reply<()> {
    let active = app.0.status.lock().unwrap().address == address;
    if active {
        reply(app.close_link(true))?;
    }
    reply(app.persist(|prefs| {
        prefs
            .peers
            .retain(|peer| peer.address != address || peer.usb != usb)
    }))
}

#[tauri::command]
fn mute(app: State<App>) {
    app.toggle_mute();
}

#[tauri::command]
fn set_audio(app: State<App>, mut settings: audio::Settings) -> Reply<()> {
    settings.clamp();
    let changed = app.0.prefs.lock().unwrap().audio.mode != settings.mode;
    if changed {
        *app.0.ptt_held.lock().unwrap() = false;
        *app.0.manual_mute.lock().unwrap() = false;
    }
    reply(app.persist(|prefs| prefs.audio = settings))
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
fn set_autostart(app: State<App>, enabled: bool) -> Reply<()> {
    reply(configure_autostart(enabled))?;
    reply(app.persist(|prefs| prefs.autostart = enabled))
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
fn delete_take(app: State<App>, id: String) -> Reply<()> {
    reply(recording::delete(&app.0.recordings, &id))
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

fn quit_app(handle: &tauri::AppHandle) {
    let state = handle.state::<App>();
    let _ = state.close_link(false);
    if let Some(writer) = state.0.recording.lock().unwrap().take() {
        let _ = writer.stop();
    }
    while *state.0.saving.lock().unwrap() {
        std::thread::sleep(Duration::from_millis(50));
    }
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
        .invoke_handler(tauri::generate_handler![
            snapshot,
            pairing_mode,
            pairing_poll,
            set_close_to_tray,
            set_visualization,
            live_waveform,
            connect,
            disconnect,
            forget,
            mute,
            set_audio,
            set_hotkeys,
            choose_output,
            refresh_outputs,
            audio_setup,
            open_link,
            usb_accessory,
            set_autostart,
            record_start,
            record_pause,
            record_stop,
            record_marker,
            library,
            playback,
            rename_take,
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
            builder.build()?;
            app.manage(state.clone());
            let open = MenuItem::with_id(app, "open", "Open VoxTether", true, None::<&str>)?;
            let mute =
                MenuItem::with_id(app, "mute", "Toggle microphone mute", true, None::<&str>)?;
            let stop =
                MenuItem::with_id(app, "disconnect", "Disconnect phone", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit VoxTether", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &mute, &stop, &quit])?;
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
                        "open" => {
                            if let Some(window) = handle.get_webview_window("main") {
                                let _ = window.show();
                                let _ = window.set_focus();
                            }
                        }
                        "mute" => state.toggle_mute(),
                        "disconnect" => {
                            let _ = state.close_link(true);
                        }
                        "quit" => quit_app(handle),
                        _ => {}
                    }
                })
                .build(app)?;
            let tray_state = state.clone();
            std::thread::spawn(move || {
                loop {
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
            state.resume_last();
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<App>();
                if state.0.prefs.lock().unwrap().close_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                } else {
                    quit_app(window.app_handle());
                }
            }
        })
        .run(tauri::generate_context!())?;
    Ok(())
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
    state.launch_link(address, "Android phone".into(), usb, code)?;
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
