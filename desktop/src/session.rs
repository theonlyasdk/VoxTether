use crate::{
    audio::{self, Endpoint, Mode, OutputStatus, Playout, Processor},
    discovery::{self, Browser, Device, Discovered, Wired},
    protocol::{self, Format, Frame, Peer, Sample},
    recording::{self, Container, Recording},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashSet, VecDeque},
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub id: String,
    pub peers: Vec<Peer>,
    pub last_peer: Option<String>,
    pub output: Option<String>,
    pub audio: audio::Settings,
    pub hotkeys: crate::shortcuts::Hotkeys,
    pub autostart: bool,
    pub close_to_tray: bool,
    pub tray_notice_shown: bool,
    pub visualization: Visualization,
    pub theme: Theme,
    pub suppress_version_warning: bool,
    pub auto_update: bool,
    pub last_update_check_ms: u64,
    pub last_update_check_version: String,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            id: String::new(),
            peers: Vec::new(),
            last_peer: None,
            output: None,
            audio: audio::Settings::default(),
            hotkeys: crate::shortcuts::Hotkeys::default(),
            autostart: false,
            close_to_tray: true,
            tray_notice_shown: false,
            visualization: Visualization::Bars,
            theme: Theme::System,
            suppress_version_warning: false,
            auto_update: true,
            last_update_check_ms: 0,
            last_update_check_version: String::new(),
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Visualization {
    Bars,
    Dots,
    Ribbon,
    Equalizer,
    Horizon,
    Pulse,
}

#[derive(Clone, Serialize)]
pub struct Status {
    pub stage: &'static str,
    pub address: String,
    pub name: String,
    pub usb: bool,
    pub format: Option<Format>,
    #[serde(skip)]
    pub waveform: [f32; 48],
    pub input: f32,
    pub output: f32,
    pub muted: bool,
    pub manual_mute: bool,
    pub problem: String,
    pub dsp_ms: u32,
    pub compute_ms: f32,
    pub denoiser: &'static str,
    pub jitter_ms: f64,
    pub rtt_ms: Option<u64>,
    pub peer_version: Option<String>,
    pub version_mismatch: bool,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            stage: "Idle",
            address: String::new(),
            name: String::new(),
            usb: false,
            format: None,
            waveform: [0.0; 48],
            input: 0.0,
            output: 0.0,
            muted: false,
            manual_mute: false,
            problem: String::new(),
            dsp_ms: 0,
            compute_ms: 0.,
            denoiser: "",
            jitter_ms: 0.0,
            rtt_ms: None,
            peer_version: None,
            version_mismatch: false,
        }
    }
}

#[derive(Clone)]
pub struct App(pub Arc<Inner>);

pub struct Inner {
    _lock: std::fs::File,
    pub root: PathBuf,
    pub recordings: PathBuf,
    pub prefs: Mutex<Preferences>,
    saving_prefs: Mutex<()>,
    pub audio_preview: Mutex<Option<audio::Settings>>,
    pub meter: crate::effects::meter::Meter,
    pub status: Mutex<Status>,
    pub device_output: Mutex<Arc<Mutex<OutputStatus>>>,
    pub endpoints: Mutex<Vec<Endpoint>>,
    pub browser: Browser,
    pub discovered: Discovered,
    pub wired: Mutex<Vec<Wired>>,
    pub recording: Mutex<Option<Recording>>,
    pub saving: Mutex<bool>,
    pub last_take_id: Mutex<Option<String>>,
    pub recording_problem: Mutex<String>,
    pub manual_mute: Mutex<bool>,
    pub hold_mute: Mutex<bool>,
    pub ptt_held: Mutex<bool>,
    pub invite: Mutex<Option<crate::pairing::Invite>>,
    pub auto_usb: Mutex<bool>,
    pub active_peer_id: Mutex<Option<String>>,
    pub suppressed_peers: Mutex<HashSet<String>>,
    pub style_changed: tokio::sync::Notify,
    pub cancel: watch::Sender<u64>,
    pub update: Mutex<crate::updater::UpdateState>,
    pub shutdown: AtomicBool,
}

#[derive(Serialize)]
pub struct Snapshot {
    pub app_version: &'static str,
    pub resume_usb: bool,
    pub devices: Vec<Device>,
    pub peers: Vec<Device>,
    pub endpoints: Vec<Endpoint>,
    pub selected_output: Option<String>,
    pub output_device: OutputStatus,
    pub status: Status,
    pub audio: audio::Settings,
    pub hotkeys: crate::shortcuts::Hotkeys,
    pub shortcut_problem: String,
    pub autostart: bool,
    pub close_to_tray: bool,
    pub suppress_version_warning: bool,
    pub auto_update: bool,
    pub update: crate::updater::UpdateState,
    pub visualization: Visualization,
    pub theme: Theme,
    pub recording: Option<(f64, bool)>,
    pub saving: bool,
    pub last_take_id: Option<String>,
    pub recording_problem: String,
    pub capture_name: &'static str,
}

impl App {
    pub fn new(root: PathBuf) -> Result<Self> {
        let recordings = root.join("Recordings");
        std::fs::create_dir_all(&recordings)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
        }
        std::fs::create_dir_all(root.join("Helpers"))?;
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("session.lock"))?;
        lock.try_lock()
            .context("VoxTether is already using this data folder")?;
        let path = root.join("settings.json");
        let mut prefs: Preferences = if path.exists() {
            serde_json::from_reader(std::fs::File::open(&path)?)?
        } else {
            Preferences::default()
        };
        prefs.audio.clamp();
        if prefs.id.is_empty() {
            prefs.id = recording::identifier()?;
            recording::save_json(&path, &prefs)?;
        }
        let recovery = recording::recover(&recordings)
            .err()
            .map(|error| format!("Recording recovery: {error:#}"))
            .unwrap_or_default();
        let endpoints = audio::endpoints().unwrap_or_default();
        let browser = discovery::browse();
        let discovered = browser.discovered.clone();
        let app = Self(Arc::new(Inner {
            _lock: lock,
            root,
            recordings,
            prefs: Mutex::new(prefs),
            saving_prefs: Mutex::default(),
            audio_preview: Mutex::default(),
            meter: crate::effects::meter::Meter::default(),
            status: Mutex::new(Status::default()),
            device_output: Mutex::new(Arc::default()),
            endpoints: Mutex::new(endpoints),
            browser,
            discovered,
            wired: Mutex::new(discovery::wired()),
            recording: Mutex::default(),
            saving: Mutex::default(),
            last_take_id: Mutex::default(),
            recording_problem: Mutex::new(recovery),
            manual_mute: Mutex::default(),
            hold_mute: Mutex::default(),
            ptt_held: Mutex::default(),
            invite: Mutex::default(),
            auto_usb: Mutex::default(),
            active_peer_id: Mutex::default(),
            suppressed_peers: Mutex::default(),
            style_changed: tokio::sync::Notify::new(),
            cancel: watch::channel(0).0,
            update: Mutex::default(),
            shutdown: AtomicBool::new(false),
        }));
        let weak = Arc::downgrade(&app.0);
        std::thread::spawn(move || {
            while let Some(inner) = weak.upgrade() {
                if inner.shutdown.load(Ordering::Acquire) {
                    break;
                }
                let wired = discovery::wired();
                *inner.wired.lock().unwrap() = wired;
                drop(inner);
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        Ok(app)
    }

    pub fn persist(&self, update: impl FnOnce(&mut Preferences)) -> Result<()> {
        // Serialize writers but keep the audio reader free during fsync.
        let _writer = self.0.saving_prefs.lock().unwrap();
        let mut next = self.0.prefs.lock().unwrap().clone();
        update(&mut next);
        recording::save_json(&self.0.root.join("settings.json"), &next)?;
        *self.0.prefs.lock().unwrap() = next;
        Ok(())
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut devices = discovery::list(&self.0.discovered, &self.0.wired.lock().unwrap());
        let prefs = self.0.prefs.lock().unwrap().clone();
        for device in &mut devices {
            if let Some(peer) = find_peer(
                &prefs.peers,
                &device.address,
                device.usb,
                device.service.as_deref(),
                &device.name,
                None,
            ) {
                device.paired = true;
                device.peer_id = Some(peer.id());
            }
        }
        let peers = prefs
            .peers
            .iter()
            .map(|peer| Device {
                name: peer.name.clone(),
                address: peer.address.clone(),
                usb: peer.usb,
                service: peer.service.clone(),
                paired: true,
                peer_id: Some(peer.id()),
            })
            .collect();
        let endpoints = self.0.endpoints.lock().unwrap().clone();
        let output_device = self.0.device_output.lock().unwrap().lock().unwrap().clone();
        let mut status = self.0.status.lock().unwrap().clone();
        status.manual_mute = *self.0.manual_mute.lock().unwrap();
        status.muted = status.manual_mute
            || *self.0.hold_mute.lock().unwrap()
            || (prefs.audio.mode == Mode::PushToTalk && !*self.0.ptt_held.lock().unwrap())
            || (prefs.audio.mode == Mode::PushToMute && *self.0.ptt_held.lock().unwrap());
        Snapshot {
            app_version: crate::updater::APP_VERSION,
            resume_usb: *self.0.auto_usb.lock().unwrap(),
            devices,
            peers,
            endpoints,
            output_device,
            status,
            selected_output: prefs.output,
            audio: prefs.audio,
            hotkeys: prefs.hotkeys,
            shortcut_problem: crate::shortcuts::limitation(),
            autostart: prefs.autostart,
            close_to_tray: prefs.close_to_tray,
            suppress_version_warning: prefs.suppress_version_warning,
            auto_update: prefs.auto_update,
            update: self.0.update.lock().unwrap().clone(),
            visualization: prefs.visualization,
            theme: prefs.theme,
            recording: self
                .0
                .recording
                .lock()
                .unwrap()
                .as_ref()
                .map(Recording::status),
            saving: *self.0.saving.lock().unwrap(),
            last_take_id: self.0.last_take_id.lock().unwrap().clone(),
            recording_problem: self.0.recording_problem.lock().unwrap().clone(),
            capture_name: audio::default_capture_name(),
        }
    }

    pub fn muted(&self, mode: Mode) -> bool {
        *self.0.manual_mute.lock().unwrap()
            || *self.0.hold_mute.lock().unwrap()
            || (mode == Mode::PushToTalk && !*self.0.ptt_held.lock().unwrap())
            || (mode == Mode::PushToMute && *self.0.ptt_held.lock().unwrap())
    }

    pub fn toggle_mute(&self) {
        let mut mute = self.0.manual_mute.lock().unwrap();
        *mute = !*mute;
    }

    pub fn start_recording(&self, container: Container, processed: bool) -> Result<()> {
        let mut writer = self.0.recording.lock().unwrap();
        ensure!(
            !*self.0.saving.lock().unwrap() && writer.is_none(),
            "A recording is already active or saving"
        );
        let format = self
            .0
            .status
            .lock()
            .unwrap()
            .format
            .clone()
            .context("Connect a phone before recording")?;
        *writer = Some(Recording::new(
            self.0.recordings.clone(),
            recording_format(&format, processed),
            container,
            processed,
        )?);
        self.0.recording_problem.lock().unwrap().clear();
        Ok(())
    }

    pub fn stop_recording(&self) -> Result<()> {
        let mut writer = self.0.recording.lock().unwrap();
        let writer = writer.take().context("No recording is active")?;
        *self.0.saving.lock().unwrap() = true;
        let state = self.clone();
        std::thread::spawn(move || {
            match writer.stop() {
                Ok(id) => {
                    *state.0.last_take_id.lock().unwrap() = Some(id);
                }
                Err(error) => {
                    *state.0.recording_problem.lock().unwrap() =
                        format!("Recording retained for recovery: {error:#}");
                }
            }
            *state.0.saving.lock().unwrap() = false;
        });
        Ok(())
    }

    pub fn mark(&self, label: String) -> Result<()> {
        self.0
            .recording
            .lock()
            .unwrap()
            .as_mut()
            .context("No recording is active")?
            .marker(if label.trim().is_empty() {
                "Marker".into()
            } else {
                label
            })
    }

    pub fn close_link(&self, forget_resume: bool) -> Result<()> {
        self.close_link_ex(forget_resume, forget_resume)
    }

    pub fn close_link_ex(&self, forget_resume: bool, suppress_active: bool) -> Result<()> {
        if forget_resume {
            *self.0.auto_usb.lock().unwrap() = false;
        }
        let active_id = self.0.active_peer_id.lock().unwrap().take();
        if suppress_active && let Some(id) = active_id {
            self.0.suppressed_peers.lock().unwrap().insert(id);
        }
        self.0.cancel.send_modify(|generation| *generation += 1);
        *self.0.status.lock().unwrap() = Status::default();
        *self.0.hold_mute.lock().unwrap() = false;
        *self.0.device_output.lock().unwrap() = Arc::default();
        self.mark_disconnected();
        if forget_resume {
            self.persist(|prefs| prefs.last_peer = None)?;
        }
        Ok(())
    }

    pub fn launch_link(
        &self,
        address: String,
        name: String,
        usb: bool,
        code: Option<String>,
        service: Option<String>,
        peer_id: Option<String>,
    ) -> Result<()> {
        let endpoint = protocol::parse_address(&address)?;
        let prefs = self.0.prefs.lock().unwrap().clone();
        let saved = find_peer(
            &prefs.peers,
            &address,
            usb,
            service.as_deref(),
            &name,
            peer_id.as_deref(),
        )
        .cloned();
        let effective_name = if is_generic_name(&name) {
            saved
                .as_ref()
                .map(|peer| peer.name.clone())
                .unwrap_or(name)
        } else {
            name
        };
        let effective_service = service.or_else(|| saved.as_ref().and_then(|peer| peer.service.clone()));
        let credentials = if let Some(code) = code.filter(|code| !code.trim().is_empty()) {
            let (pin, proof) = protocol::pairing_code(&code)?;
            Credentials {
                pin,
                proof,
                pairing: true,
                service: effective_service,
            }
        } else {
            let peer = saved.context("Enter the pairing code shown on the phone")?;
            Credentials {
                pin: peer.pin,
                proof: peer.token,
                pairing: false,
                service: effective_service,
            }
        };
        let target_id = pin_id(&credentials.pin);
        {
            let mut suppressed = self.0.suppressed_peers.lock().unwrap();
            suppressed.remove(&target_id);
            if let Some(id) = peer_id.as_deref() {
                suppressed.remove(id);
            }
        }
        self.close_link(false)?;
        *self.0.invite.lock().unwrap() = None;
        *self.0.active_peer_id.lock().unwrap() = Some(target_id);
        let state = self.clone();
        let mut cancel = self.0.cancel.subscribe();
        cancel.borrow_and_update();
        tauri::async_runtime::spawn(async move {
            tokio::select! {
                _ = cancel.changed() => {},
                _ = state.run_link(endpoint, effective_name, usb, credentials) => {},
            }
        });
        Ok(())
    }

    pub fn start_autoconnect(&self) {
        let prefs = self.0.prefs.lock().unwrap().clone();
        if prefs.peers.iter().any(|peer| {
            Some(peer.address.as_str()) == prefs.last_peer.as_deref() && peer.usb
        }) {
            *self.0.auto_usb.lock().unwrap() = true;
        }
        let weak = Arc::downgrade(&self.0);
        tauri::async_runtime::spawn(async move {
            let mut tick = 0u64;
            let mut adb_missing = false;
            loop {
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                if inner.shutdown.load(Ordering::Acquire) {
                    break;
                }
                let app = App(inner);
                let stage_idle = app.0.status.lock().unwrap().stage == "Idle";
                let has_peers = !app.0.prefs.lock().unwrap().peers.is_empty();
                if stage_idle && has_peers {
                    if tick > 0 && tick % 24 == 0 {
                        app.0.browser.refresh();
                    }
                    let adb_interval = if adb_missing { 10 } else { 4 };
                    let check_adb = tick % adb_interval == 0;
                    let check_suppressed = tick % 2 == 0;
                    let (_, missing) = app.autoconnect_once_internal(check_adb, check_suppressed).await;
                    if check_adb {
                        adb_missing = missing;
                    }
                }
                drop(app);
                tick = tick.wrapping_add(1);
                sleep(Duration::from_millis(1500)).await;
            }
        });
    }

    #[cfg(test)]
    pub async fn autoconnect_once(&self, check_adb: bool, check_suppressed: bool) -> bool {
        self.autoconnect_once_internal(check_adb, check_suppressed).await.0
    }

    async fn autoconnect_once_internal(&self, check_adb: bool, check_suppressed: bool) -> (bool, bool) {
        let mut adb_missing = false;
        if self.0.status.lock().unwrap().stage != "Idle" {
            return (false, adb_missing);
        }
        let prefs = self.0.prefs.lock().unwrap().clone();
        if prefs.peers.is_empty() {
            return (false, adb_missing);
        }
        let suppressed = self.0.suppressed_peers.lock().unwrap().clone();
        let mut seen_online = HashSet::new();
        let mut cancel = self.0.cancel.subscribe();
        cancel.borrow_and_update();

        // 1. macOS USB accessory
        #[cfg(target_os = "macos")]
        if crate::accessory_mac::available() {
            let peer = find_peer(
                &prefs.peers,
                &crate::accessory_mac::ADDRESS.to_string(),
                true,
                None,
                "USB accessory",
                None,
            )
            .cloned()
            .or_else(|| single_unique_peer(&prefs.peers));
            if let Some(peer) = peer {
                let id = peer.id();
                seen_online.insert(id.clone());
                if !suppressed.contains(&id) {
                    let mut creds = Credentials::from_peer(&peer);
                    let mut name = peer.name.clone();
                    match self
                        .dial_and_authenticate(
                            crate::accessory_mac::ADDRESS,
                            None,
                            true,
                            &mut creds,
                            Duration::from_millis(900),
                        )
                        .await
                    {
                        Ok(established) => {
                            if self.commit_autoconnect(established, true, &mut name, creds) {
                                return (true, adb_missing);
                            }
                        }
                        Err(DialError::AuthRejected(err)) => {
                            self.fail_autoconnect_auth(id, crate::accessory_mac::ADDRESS, true, err);
                            return (false, adb_missing);
                        }
                        Err(_) => {}
                    }
                }
            }
        }

        // 2. USB tethering adapters
        let wired = self.0.wired.lock().unwrap().clone();
        for adapter in wired {
            if cancel.has_changed().unwrap_or(true) || self.0.status.lock().unwrap().stage != "Idle" {
                return (false, adb_missing);
            }
            let endpoint = SocketAddr::from((adapter.phone, protocol::PORT));
            let bind = Some(SocketAddr::from((adapter.local, 0)));
            let addr_str = endpoint.to_string();
            let mut candidates: Vec<Peer> = Vec::new();
            if let Some(matched) = find_peer(&prefs.peers, &addr_str, true, None, "USB tethered phone", None) {
                candidates.push(matched.clone());
            } else {
                candidates.extend(unique_pin_peers(&prefs.peers, true));
            }
            for peer in candidates {
                let id = peer.id();
                if suppressed.contains(&id) {
                    if check_suppressed && tcp_reachable(endpoint, bind, Duration::from_millis(700)).await == Some(true) {
                        seen_online.insert(id);
                    }
                    continue;
                }
                let mut creds = Credentials::from_peer(&peer);
                let mut name = peer.name.clone();
                match self
                    .dial_and_authenticate(endpoint, bind, true, &mut creds, Duration::from_millis(800))
                    .await
                {
                    Ok(established) => {
                        if self.commit_autoconnect(established, true, &mut name, creds) {
                            return (true, adb_missing);
                        }
                    }
                    Err(DialError::AuthRejected(err)) => {
                        self.fail_autoconnect_auth(id, endpoint, true, err);
                        return (false, adb_missing);
                    }
                    Err(_) => {}
                }
            }
        }

        // 3. USB debugging (ADB)
        if check_adb {
            match tokio::task::spawn_blocking(crate::pairing::probe).await {
                Ok(Ok((address, code))) => {
                    if let Ok((pin, _)) = protocol::pairing_code(&code)
                        && let Some(peer) = prefs
                            .peers
                            .iter()
                            .find(|p| p.usb && p.pin == pin)
                            .or_else(|| prefs.peers.iter().find(|p| p.pin == pin))
                            .cloned()
                    {
                        let id = peer.id();
                        seen_online.insert(id.clone());
                        if !suppressed.contains(&id)
                            && let Ok(endpoint) = protocol::parse_address(&address)
                        {
                            let mut creds = Credentials::from_peer(&peer);
                            let mut name = if is_generic_name(&peer.name) {
                                "USB phone".into()
                            } else {
                                peer.name.clone()
                            };
                            match self
                                .dial_and_authenticate(endpoint, None, true, &mut creds, Duration::from_millis(1200))
                                .await
                            {
                                Ok(established) => {
                                    if self.commit_autoconnect(established, true, &mut name, creds) {
                                        return (true, adb_missing);
                                    }
                                }
                                Err(DialError::AuthRejected(err)) => {
                                    self.fail_autoconnect_auth(id, endpoint, true, err);
                                    return (false, adb_missing);
                                }
                                Err(_) => {}
                            }
                        }
                    }
                }
                Ok(Err(err)) => {
                    adb_missing = crate::pairing::adb_missing(&err);
                }
                Err(_) => {}
            }
        }

        if cancel.has_changed().unwrap_or(true) || self.0.status.lock().unwrap().stage != "Idle" {
            return (false, adb_missing);
        }

        // 4. Wi-Fi candidates (mDNS first, then saved Wi-Fi peer IPs)
        let discovered = discovery::list(&self.0.discovered, &[]);
        let mut wifi_candidates: Vec<(SocketAddr, Peer, bool)> = Vec::new();
        let mut seen_keys: HashSet<(SocketAddr, [u8; 32])> = HashSet::new();

        let mut mdns_matched: Vec<(SocketAddr, Peer)> = Vec::new();
        for device in &discovered {
            if device.usb {
                continue;
            }
            if let Some(peer) = find_peer(
                &prefs.peers,
                &device.address,
                false,
                device.service.as_deref(),
                &device.name,
                None,
            ) && let Ok(addr) = protocol::parse_address(&device.address)
            {
                mdns_matched.push((addr, peer.clone()));
            }
        }
        mdns_matched.sort_by_key(|(addr, peer)| {
            !(Some(addr.to_string().as_str()) == prefs.last_peer.as_deref()
                || Some(peer.address.as_str()) == prefs.last_peer.as_deref())
        });
        for (addr, peer) in mdns_matched {
            if seen_keys.insert((addr, peer.pin)) {
                wifi_candidates.push((addr, peer, true));
            }
        }

        let mut saved_wifi: Vec<&Peer> = prefs.peers.iter().filter(|peer| !peer.usb).collect();
        saved_wifi.sort_by_key(|peer| Some(peer.address.as_str()) != prefs.last_peer.as_deref());
        for peer in saved_wifi {
            if let Ok(addr) = protocol::parse_address(&peer.address)
                && seen_keys.insert((addr, peer.pin))
            {
                wifi_candidates.push((addr, peer.clone(), false));
            }
        }

        let gateways = discovery::gateways();
        if !gateways.is_empty() {
            let unique_peers = unique_pin_peers(&prefs.peers, false);
            for gw in gateways {
                let addr = SocketAddr::from((gw, protocol::PORT));
                for peer in &unique_peers {
                    if seen_keys.insert((addr, peer.pin)) {
                        wifi_candidates.push((addr, peer.clone(), false));
                    }
                }
            }
        }

        let mut probe_list = Vec::new();
        for (addr, peer, from_mdns) in wifi_candidates {
            let id = peer.id();
            if suppressed.contains(&id) {
                if check_suppressed {
                    match tcp_reachable(addr, None, Duration::from_millis(700)).await {
                        Some(true) => {
                            seen_online.insert(id);
                        }
                        Some(false) if from_mdns => {
                            discovery::remove_address(&self.0.discovered, &addr.to_string());
                        }
                        _ => {}
                    }
                }
                continue;
            }
            probe_list.push((addr, peer, from_mdns));
        }

        if !probe_list.is_empty() {
            let (tx, mut rx) = tokio::sync::mpsc::channel(probe_list.len());
            let mut handles = Vec::with_capacity(probe_list.len());
            for (addr, peer, from_mdns) in probe_list.into_iter().take(12) {
                let state = self.clone();
                let tx = tx.clone();
                handles.push(tokio::spawn(async move {
                    let mut creds = Credentials::from_peer(&peer);
                    let result = state
                        .dial_and_authenticate(
                            addr,
                            None,
                            false,
                            &mut creds,
                            Duration::from_millis(900),
                        )
                        .await;
                    let _ = tx.send((addr, peer, from_mdns, creds, result)).await;
                }));
            }
            drop(tx);

            let mut auth_error: Option<(String, SocketAddr, anyhow::Error)> = None;
            loop {
                let msg = tokio::select! {
                    _ = cancel.changed() => None,
                    recv = rx.recv() => recv,
                };
                let Some((addr, peer, from_mdns, creds, result)) = msg else {
                    break;
                };
                match result {
                    Ok(established) => {
                        for handle in handles {
                            handle.abort();
                        }
                        let mut name = peer.name.clone();
                        if !cancel.has_changed().unwrap_or(true)
                            && self.commit_autoconnect(established, false, &mut name, creds)
                        {
                            return (true, adb_missing);
                        }
                        return (false, adb_missing);
                    }
                    Err(DialError::Refused(_)) if from_mdns => {
                        discovery::remove_address(&self.0.discovered, &addr.to_string());
                    }
                    Err(DialError::AuthRejected(err)) => {
                        if auth_error.is_none() {
                            auth_error = Some((peer.id(), addr, err));
                        }
                    }
                    Err(_) => {}
                }
            }
            for handle in handles {
                handle.abort();
            }
            if let Some((id, addr, err)) = auth_error
                && !cancel.has_changed().unwrap_or(true)
            {
                self.fail_autoconnect_auth(id, addr, false, err);
                return (false, adb_missing);
            }
        }

        if check_suppressed && !suppressed.is_empty() {
            let mut guard = self.0.suppressed_peers.lock().unwrap();
            for id in suppressed {
                if !seen_online.contains(&id) {
                    guard.remove(&id);
                }
            }
        }
        (false, adb_missing)
    }

    fn commit_autoconnect(
        &self,
        established: Established,
        usb: bool,
        name: &mut String,
        mut credential: Credentials,
    ) -> bool {
        let auth = protocol::AuthInfo {
            token: None,
            name: established.auth_name.clone(),
            service: established.auth_service.clone(),
            app_version: established.auth_version.clone(),
            protocol_version: established.auth_protocol_version,
        };
        let peer_version = established.auth_version.clone();
        let version_mismatch =
            is_version_mismatch(peer_version.as_deref(), established.auth_protocol_version);
        let Ok((peer_name, _)) =
            self.persist_authenticated(established.endpoint, usb, name, &mut credential, auth)
        else {
            return false;
        };
        if self.close_link(false).is_err() {
            return false;
        }
        *self.0.invite.lock().unwrap() = None;
        *self.0.active_peer_id.lock().unwrap() = Some(pin_id(&credential.pin));
        *self.0.status.lock().unwrap() = Status {
            stage: "Connected",
            address: established.endpoint.to_string(),
            name: peer_name.clone(),
            usb,
            peer_version,
            version_mismatch,
            ..Status::default()
        };
        let state = self.clone();
        let mut cancel = self.0.cancel.subscribe();
        cancel.borrow_and_update();
        tokio::spawn(async move {
            tokio::select! {
                _ = cancel.changed() => {},
                _ = state.run_established(established, peer_name, usb, credential) => {},
            }
        });
        true
    }

    fn fail_autoconnect_auth(&self, id: String, endpoint: SocketAddr, usb: bool, error: anyhow::Error) {
        self.0.suppressed_peers.lock().unwrap().insert(id);
        let _ = error;
        *self.0.active_peer_id.lock().unwrap() = None;
        *self.0.status.lock().unwrap() = Status {
            stage: "Error",
            usb,
            address: endpoint.to_string(),
            problem: if usb && endpoint.to_string() == crate::pairing::USB {
                "USB authentication failed. Forget the phone in Settings, then select USB again."
                    .into()
            } else {
                "Authentication failed. Forget this phone in Settings and pair again.".into()
            },
            ..Status::default()
        };
    }

    fn mark_disconnected(&self) {
        if let Some(writer) = self.0.recording.lock().unwrap().as_mut() {
            writer.disconnected();
        }
    }

    async fn dial_and_authenticate(
        &self,
        endpoint: SocketAddr,
        bind: Option<SocketAddr>,
        usb: bool,
        credential: &mut Credentials,
        tcp_timeout: Duration,
    ) -> std::result::Result<Established, DialError> {
        #[cfg(target_os = "macos")]
        let relay = if usb && endpoint == crate::accessory_mac::ADDRESS {
            Some(crate::accessory_mac::relay().map_err(DialError::Transport)?)
        } else {
            None
        };
        #[cfg(target_os = "macos")]
        let actual = relay.as_ref().map_or(endpoint, |relay| relay.address);
        #[cfg(not(target_os = "macos"))]
        let actual = endpoint;
        let forward = if usb && endpoint.to_string() == crate::pairing::USB {
            match tokio::task::spawn_blocking(crate::pairing::Forward::open).await {
                Ok(Ok(tunnel)) => Some(tunnel),
                _ => {
                    return Err(DialError::Transport(anyhow::anyhow!(
                        "Reconnect your authorized USB phone."
                    )));
                }
            }
        } else {
            None
        };
        let actual = forward.as_ref().map_or(actual, |tunnel| tunnel.0);
        let mut stream = match protocol::connect_within(actual, bind, credential.pin, tcp_timeout).await {
            Ok(stream) => stream,
            Err(failure) => {
                if is_connection_refused(&failure) {
                    return Err(DialError::Refused(failure));
                }
                return Err(DialError::Transport(failure));
            }
        };
        let id = self.0.prefs.lock().unwrap().id.clone();
        match protocol::authenticate(
            &mut stream,
            &id,
            &computer_name(),
            &credential.proof,
            credential.pairing,
        )
        .await
        {
            Ok(auth) => Ok(Established {
                stream,
                endpoint,
                auth_token: auth.token,
                auth_name: auth.name,
                auth_service: auth.service,
                auth_version: auth.app_version,
                auth_protocol_version: auth.protocol_version,
                _forward: forward,
                #[cfg(target_os = "macos")]
                _relay: relay,
            }),
            Err(failure) => {
                if !credential.pairing
                    && (endpoint.to_string() == crate::pairing::USB || is_auth_rejection(&failure))
                {
                    Err(DialError::AuthRejected(failure))
                } else {
                    Err(DialError::Transport(failure))
                }
            }
        }
    }

    fn persist_authenticated(
        &self,
        endpoint: SocketAddr,
        usb: bool,
        name: &mut String,
        credential: &mut Credentials,
        auth: protocol::AuthInfo,
    ) -> Result<(String, Peer)> {
        if let Some(token) = auth.token {
            credential.proof = token;
            credential.pairing = false;
        }
        let discovered = (!usb)
            .then(|| {
                discovery::list(&self.0.discovered, &[])
                    .into_iter()
                    .find(|d| protocol::parse_address(&d.address).ok() == Some(endpoint))
            })
            .flatten();
        let peer_name = auth
            .name
            .or_else(|| discovered.as_ref().map(|d| d.name.clone()))
            .filter(|candidate| !is_generic_name(candidate))
            .unwrap_or_else(|| name.clone());
        let peer_service = auth
            .service
            .or_else(|| discovered.as_ref().and_then(|d| d.service.clone()))
            .or_else(|| credential.service.clone());
        name.clone_from(&peer_name);
        credential.service.clone_from(&peer_service);
        let address = endpoint.to_string();
        let peer = Peer {
            name: peer_name.clone(),
            address: address.clone(),
            service: peer_service,
            pin: credential.pin,
            token: credential.proof.clone(),
            usb,
        };
        let saved_peer = peer.clone();
        self.persist(|prefs| {
            prefs.peers.retain(|stored| {
                stored.usb != peer.usb
                    || (stored.pin != peer.pin && stored.address != peer.address)
            });
            for stored in prefs
                .peers
                .iter_mut()
                .filter(|stored| stored.pin == peer.pin)
            {
                stored.token.clone_from(&peer.token);
                if !is_generic_name(&peer.name) {
                    stored.name.clone_from(&peer.name);
                }
                if peer.service.is_some() {
                    stored.service.clone_from(&peer.service);
                }
            }
            prefs.peers.push(peer);
            prefs.last_peer = Some(address);
        })?;
        Ok((peer_name, saved_peer))
    }

    async fn run_established(
        &self,
        established: Established,
        peer_name: String,
        usb: bool,
        credential: Credentials,
    ) {
        let Established {
            stream,
            endpoint,
            auth_version,
            auth_protocol_version,
            _forward,
            #[cfg(target_os = "macos")]
            _relay,
            ..
        } = established;
        let version_mismatch =
            is_version_mismatch(auth_version.as_deref(), auth_protocol_version);
        let result = self
            .stream(stream, endpoint, peer_name.clone(), usb, auth_version, version_mismatch)
            .await;
        drop(_forward);
        #[cfg(target_os = "macos")]
        drop(_relay);
        match result {
            Ok(StreamEnd::RemoteDisconnect) => {
                let _ = self.close_link(true);
                return;
            }
            Ok(StreamEnd::Closed) => {}
            Err(_) => {}
        }
        self.mark_disconnected();
        *self.0.status.lock().unwrap() = Status {
            stage: "Reconnecting",
            address: endpoint.to_string(),
            name: peer_name.clone(),
            usb,
            problem: "Connection lost. Reconnecting to the phone.".into(),
            ..Status::default()
        };
        sleep(Duration::from_millis(500)).await;
        self.run_link(endpoint, peer_name, usb, credential).await;
    }

    async fn run_link(
        &self,
        original: SocketAddr,
        mut name: String,
        usb: bool,
        mut credential: Credentials,
    ) {
        *self.0.active_peer_id.lock().unwrap() = Some(pin_id(&credential.pin));
        let mut backoff = 500;
        loop {
            *self.0.status.lock().unwrap() = Status {
                stage: if credential.pairing {
                    "Pairing"
                } else {
                    "Connecting"
                },
                address: original.to_string(),
                name: name.clone(),
                usb,
                ..Status::default()
            };
            let targets = self.targets(
                original,
                usb,
                !credential.pairing,
                &name,
                credential.service.as_deref(),
            );
            let mut error = anyhow::anyhow!(if usb {
                "Connect a data cable and enable USB tethering."
            } else {
                "The phone is unavailable. Check Wi-Fi and hosting on the phone."
            });
            for (endpoint, bind) in targets {
                match self
                    .dial_and_authenticate(endpoint, bind, usb, &mut credential, Duration::from_secs(4))
                    .await
                {
                    Ok(mut established) => {
                        let auth = protocol::AuthInfo {
                            token: established.auth_token.take(),
                            name: established.auth_name.clone(),
                            service: established.auth_service.clone(),
                            app_version: established.auth_version.clone(),
                            protocol_version: established.auth_protocol_version,
                        };
                        let peer_name = match self.persist_authenticated(
                            endpoint,
                            usb,
                            &mut name,
                            &mut credential,
                            auth,
                        ) {
                            Ok((peer_name, _)) => peer_name,
                            Err(failure) => {
                                error = failure;
                                break;
                            }
                        };
                        backoff = 500;
                        let Established {
                            stream,
                            auth_version,
                            auth_protocol_version,
                            _forward,
                            #[cfg(target_os = "macos")]
                            _relay,
                            ..
                        } = established;
                        let version_mismatch =
                            is_version_mismatch(auth_version.as_deref(), auth_protocol_version);
                        let stream_result = self
                            .stream(stream, endpoint, peer_name, usb, auth_version, version_mismatch)
                            .await;
                        drop(_forward);
                        #[cfg(target_os = "macos")]
                        drop(_relay);
                        match stream_result {
                            Ok(StreamEnd::RemoteDisconnect) => {
                                let _ = self.close_link(true);
                                return;
                            }
                            Ok(StreamEnd::Closed) => {}
                            Err(failure) => {
                                error = failure;
                            }
                        }
                        break;
                    }
                    Err(DialError::AuthRejected(failure)) => {
                        self.fail_autoconnect_auth(pin_id(&credential.pin), endpoint, usb, failure);
                        return;
                    }
                    Err(DialError::Transport(failure) | DialError::Refused(failure)) => {
                        error = failure;
                    }
                }
            }
            self.mark_disconnected();
            *self.0.status.lock().unwrap() = Status {
                stage: if credential.pairing {
                    "Error"
                } else {
                    "Reconnecting"
                },
                address: original.to_string(),
                name: name.clone(),
                usb,
                problem: error.to_string(),
                ..Status::default()
            };
            if credential.pairing {
                *self.0.active_peer_id.lock().unwrap() = None;
                break;
            }
            sleep(Duration::from_millis(backoff)).await;
            backoff = (backoff * 2).min(6000);
        }
    }

    fn targets(
        &self,
        original: SocketAddr,
        usb: bool,
        resume: bool,
        name: &str,
        service: Option<&str>,
    ) -> Vec<(SocketAddr, Option<SocketAddr>)> {
        if usb {
            if original.to_string() == crate::pairing::USB {
                return vec![(original, None)];
            }
            #[cfg(target_os = "macos")]
            if original == crate::accessory_mac::ADDRESS {
                return vec![(original, None)];
            }
            return self
                .0
                .wired
                .lock()
                .unwrap()
                .iter()
                .filter(|adapter| resume || original.ip() == adapter.phone)
                .map(|adapter| {
                    (
                        SocketAddr::from((adapter.phone, original.port())),
                        Some(SocketAddr::from((adapter.local, 0))),
                    )
                })
                .collect();
        }
        let discovered = if resume {
            discovery::list(&self.0.discovered, &[])
        } else {
            Vec::new()
        };
        wifi_targets(original, resume, name, service, &discovered)
            .into_iter()
            .map(|addr| (addr, None))
            .collect()
    }

    async fn stream(
        &self,
        stream: tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
        endpoint: SocketAddr,
        name: String,
        usb: bool,
        peer_version: Option<String>,
        version_mismatch: bool,
    ) -> Result<StreamEnd> {
        let (mut reader, mut writer) = tokio::io::split(stream);
        let (wave_tx, mut wave_rx) = tokio::sync::mpsc::channel::<f32>(64);
        let wave_queue = Mutex::new(VecDeque::<f32>::with_capacity(48));
        let wave_notify = tokio::sync::Notify::new();
        let clock = Instant::now();
        let status_updates = async {
            let mut status_tick = tokio::time::interval(Duration::from_millis(500));
            status_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                let send_peak = tokio::select! {
                    _ = status_tick.tick() => None,
                    _ = self.0.style_changed.notified() => None,
                    Some(peak) = wave_rx.recv() => Some(peak),
                };
                let message = if let Some(peak) = send_peak {
                    json!({"peak": peak})
                } else {
                    let (mode, style) = {
                        let prefs = self.0.prefs.lock().unwrap();
                        (prefs.audio.mode, prefs.visualization)
                    };
                    let muted = self.muted(mode);
                    let recording = self
                        .0
                        .recording
                        .lock()
                        .unwrap()
                        .as_ref()
                        .map(Recording::status);
                    let status = match (recording, muted) {
                        (Some((_, false)), true) => "Recording on PC · Muted",
                        (Some((_, false)), false) => "Recording on PC",
                        (Some((_, true)), _) => "Recording paused on PC",
                        (None, true) => "Muted on PC",
                        (None, false) => "Streaming",
                    };
                    let rtt_ms = self.0.status.lock().unwrap().rtt_ms;
                    json!({"status":status, "ping": clock.elapsed().as_millis() as u64,
                    "rtt_ms": rtt_ms, "visualization": style})
                };
                if let Err(error) = protocol::control(&mut writer, message).await {
                    // Allow `receive` to drain a trailing control frame (e.g. `disconnect` or `error`)
                    // before tearing down the stream on a write error.
                    sleep(Duration::from_millis(150)).await;
                    return Err(error);
                }
            }
            #[allow(unreachable_code)]
            Ok(StreamEnd::Closed)
        };
        let receive = async {
            let mut formats: Option<(Format, Format)> = None;
            let mut frame_buffer = Vec::new();
            let mut processed_bytes = Vec::new();
            let mut selected_output: Option<String> = None;
            let mut expected_frame = 0;
            let mut wave_frames = 0;
            let mut wave_peak = 0f32;
            let mut previous = None::<(u64, Instant)>;
            let mut jitter_ms = 0.0;
            let mut stem = None::<Playout>;
            let mut processor = Processor::default();
            let mut current_output = String::new();
            loop {
                let next = timeout(
                    Duration::from_secs(2),
                    protocol::read_frame(&mut reader, &mut frame_buffer),
                )
                .await
                .context("Audio timed out. Reconnecting to the phone.")??;
                match next {
                    Frame::Control(value) => {
                        if value.get("disconnect").and_then(serde_json::Value::as_bool)
                            == Some(true)
                        {
                            return Ok(StreamEnd::RemoteDisconnect);
                        }
                        if let Some(ping) = value.get("pong").and_then(serde_json::Value::as_u64) {
                            if let Some(style) = value.get("visualization").and_then(|v| {
                                serde_json::from_value::<Visualization>(v.clone()).ok()
                            }) {
                                if self.0.prefs.lock().unwrap().visualization != style {
                                    self.persist(|prefs| prefs.visualization = style)?;
                                    self.0.style_changed.notify_one();
                                }
                            }
                            self.0.status.lock().unwrap().rtt_ms =
                                (clock.elapsed().as_millis() as u64).checked_sub(ping);
                            continue;
                        }
                        if let Some(details) = value.get("details") {
                            let updated: Format = serde_json::from_value(details.clone())?;
                            let (current, _) = formats
                                .as_ref()
                                .context("Device details arrived before format")?;
                            ensure!(
                                current.rate == updated.rate
                                    && current.channels == updated.channels
                                    && current.sample == updated.sample,
                                "PCM format changed without a format announcement"
                            );
                            formats = Some((updated.clone(), recording_format(&updated, true)));
                            self.0.status.lock().unwrap().format = Some(updated);
                            continue;
                        }
                        let new: Format = serde_json::from_value(
                            value
                                .get("format")
                                .cloned()
                                .context("A format announcement was expected")?,
                        )?;
                        new.validate()?;
                        expected_frame = 0;
                        wave_frames = 0;
                        wave_peak = 0.0;
                        previous = None;
                        current_output.clear();
                        stem = None;
                        processor = Processor::default();
                        self.0.meter.reset();
                        formats = Some((new.clone(), recording_format(&new, true)));
                        *self.0.status.lock().unwrap() = Status {
                            stage: "Streaming",
                            address: endpoint.to_string(),
                            name: name.clone(),
                            usb,
                            format: Some(new),
                            peer_version: peer_version.clone(),
                            version_mismatch,
                            ..Status::default()
                        };
                    }
                    Frame::Audio {
                        first,
                        phone_time_ns,
                        pcm,
                    } => {
                        let (format, processed_format) = formats
                            .as_ref()
                            .context("Audio arrived before its format")?;
                        let frames = pcm.len() / format.frame_bytes();
                        ensure!(
                            frames > 0
                                && pcm.len() % format.frame_bytes() == 0
                                && first == expected_frame,
                            "Invalid or missing PCM frames"
                        );
                        expected_frame += frames as u64;
                        let now = Instant::now();
                        if let Some((last_phone, last_pc)) = previous {
                            let difference = now.duration_since(last_pc).as_secs_f64() * 1000.0
                                - phone_time_ns.saturating_sub(last_phone) as f64 / 1_000_000.0;
                            jitter_ms = jitter_ms * 0.94 + difference.abs() * 0.06;
                        }
                        previous = Some((phone_time_ns, now));
                        let settings = {
                            let prefs = self.0.prefs.lock().unwrap();
                            selected_output.clone_from(&prefs.output);
                            self.0.audio_preview.lock().unwrap().as_ref()
                                .unwrap_or(&prefs.audio).clone()
                        };
                        let mut samples: Vec<_> = pcm
                            .chunks_exact(format.sample.bytes())
                            .map(|sample| format.sample.unpack(sample))
                            .collect();
                        let input_peak = audio::peak(&samples);
                        let muted = self.muted(settings.mode);
                        let compute_start = Instant::now();
                        let output_peak = processor.process(&mut samples, format, &settings, muted);
                        let compute_ms = compute_start.elapsed().as_secs_f32() * 1000.;
                        self.0.meter.push(
                            input_peak, output_peak, processor.levels, &samples,
                            format.channels as usize, format.rate,
                        );
                        {
                            let mut writer = self.0.recording.lock().unwrap();
                            if let Some(recording) = writer.as_mut() {
                                let result = if recording.processed {
                                    processed_bytes.clear();
                                    processed_bytes.reserve(samples.len() * 4);
                                    for sample in &samples {
                                        processed_bytes.extend_from_slice(&sample.to_le_bytes());
                                    }
                                    recording.append(processed_format, &processed_bytes)
                                } else {
                                    recording.append(format, pcm)
                                };
                                if let Err(error) = result {
                                    *self.0.recording_problem.lock().unwrap() =
                                        format!("Recording retained for recovery: {error:#}");
                                    *writer = None;
                                }
                            }
                        }
                        let endpoints = self.0.endpoints.lock().unwrap();
                        let output = endpoints
                            .iter()
                            .find(|endpoint| Some(&endpoint.id) == selected_output.as_ref())
                            .or_else(|| endpoints.first());
                        if let Some(output) = output {
                            if current_output != output.id {
                                current_output.clone_from(&output.id);
                                let state = Arc::new(Mutex::new(OutputStatus::default()));
                                *self.0.device_output.lock().unwrap() = state.clone();
                                stem = Some(Playout::begin(
                                    output.clone(),
                                    format.clone(),
                                    usb,
                                    state,
                                ));
                            }
                        } else if !current_output.is_empty() {
                            stem = None;
                            current_output.clear();
                        }
                        drop(endpoints);
                        if let Some(playout) = &stem {
                            let _ = playout.send.try_send(samples);
                        }
                        let mut status = self.0.status.lock().unwrap();
                        // Same three capture blocks per bar as Android, after DSP output.
                        wave_frames += frames;
                        wave_peak = wave_peak.max(output_peak);
                        if wave_frames >= (format.rate as usize / 100) * 3 {
                            {
                                let mut queue = wave_queue.lock().unwrap();
                                if queue.len() >= 48 {
                                    queue.pop_front();
                                }
                                queue.push_back(wave_peak);
                            }
                            wave_notify.notify_one();
                            let _ = wave_tx.try_send(wave_peak);
                            wave_frames = 0;
                            wave_peak = 0.0;
                        }
                        status.input = input_peak;
                        status.output = output_peak;
                        status.muted = muted;
                        status.jitter_ms = jitter_ms;
                        status.compute_ms += 0.08 * (compute_ms - status.compute_ms);
                        status.dsp_ms = processor.added_ms();
                        status.denoiser = processor.denoiser();
                    }
                }
            }
            #[allow(unreachable_code)]
            Ok(StreamEnd::Closed)
        };
        let wave_pacer = async {
            loop {
                let next = {
                    let mut queue = wave_queue.lock().unwrap();
                    queue.pop_front().map(|peak| (peak, queue.len()))
                };
                let Some((peak, remaining)) = next else {
                    wave_notify.notified().await;
                    continue;
                };
                {
                    let mut status = self.0.status.lock().unwrap();
                    status.waveform.rotate_left(1);
                    status.waveform[47] = peak;
                }
                let delay_ms = if remaining > 12 {
                    10
                } else if remaining > 4 {
                    16
                } else if remaining > 0 {
                    22
                } else {
                    28
                };
                sleep(Duration::from_millis(delay_ms)).await;
            }
            #[allow(unreachable_code)]
            Ok(StreamEnd::Closed)
        };
        tokio::select! {
            result = status_updates => result,
            result = receive => result,
            result = wave_pacer => result,
        }
    }
}

enum StreamEnd {
    Closed,
    RemoteDisconnect,
}

pub fn is_generic_name(name: &str) -> bool {
    matches!(
        name.trim(),
        "" | "Android phone" | "USB phone" | "USB tethered phone" | "USB accessory"
    )
}

pub fn pin_id(pin: &[u8; 32]) -> String {
    hex::encode(Sha256::digest(pin))
}

fn is_connection_refused(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::ConnectionRefused)
    })
}

fn is_auth_rejection(error: &anyhow::Error) -> bool {
    let msg = error.to_string().to_ascii_lowercase();
    msg.contains("refused")
        || msg.contains("declined")
        || msg.contains("not paired")
        || msg.contains("check failed")
}

async fn tcp_reachable(
    endpoint: SocketAddr,
    bind: Option<SocketAddr>,
    tcp_timeout: Duration,
) -> Option<bool> {
    let socket = tokio::net::TcpSocket::new_v4().ok()?;
    if let Some(local) = bind {
        socket.bind(local).ok()?;
    }
    match timeout(tcp_timeout, socket.connect(endpoint)).await {
        Ok(Ok(_stream)) => Some(true),
        Ok(Err(_)) | Err(_) => Some(false),
    }
}

fn unique_pin_peers(peers: &[Peer], prefer_usb: bool) -> Vec<Peer> {
    let mut ordered: Vec<&Peer> = peers.iter().collect();
    ordered.sort_by_key(|peer| peer.usb != prefer_usb);
    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    for peer in ordered {
        if seen.insert(peer.pin) {
            unique.push(peer.clone());
        }
    }
    unique
}

#[cfg(target_os = "macos")]
fn single_unique_peer(peers: &[Peer]) -> Option<Peer> {
    let unique = unique_pin_peers(peers, true);
    (unique.len() == 1).then(|| unique.into_iter().next().unwrap())
}

pub fn find_peer<'a>(
    peers: &'a [Peer],
    address: &str,
    usb: bool,
    service: Option<&str>,
    name: &str,
    peer_id: Option<&str>,
) -> Option<&'a Peer> {
    let find_matching = |same_transport: bool| -> Option<&'a Peer> {
        let transport_matches = |peer: &Peer| !same_transport || peer.usb == usb;
        if let Some(id) = peer_id.filter(|value| !value.is_empty())
            && let Some(peer) = peers
                .iter()
                .find(|peer| transport_matches(peer) && peer.id() == id)
        {
            return Some(peer);
        }
        if same_transport
            && let Some(peer) = peers
                .iter()
                .find(|peer| peer.usb == usb && peer.address == address)
        {
            return Some(peer);
        }
        if let Some(svc) = service.filter(|value| !value.is_empty())
            && let Some(peer) = peers
                .iter()
                .find(|peer| transport_matches(peer) && peer.service.as_deref() == Some(svc))
        {
            return Some(peer);
        }
        if !is_generic_name(name)
            && let Some(peer) = peers
                .iter()
                .find(|peer| transport_matches(peer) && peer.name == name)
        {
            return Some(peer);
        }
        None
    };

    if let Some(peer) = find_matching(true) {
        return Some(peer);
    }
    if usb && address != crate::pairing::USB && name == "USB tethered phone" {
        let mut tethered = peers
            .iter()
            .filter(|peer| peer.usb && peer.address != crate::pairing::USB);
        if let (Some(only), None) = (tethered.next(), tethered.next()) {
            return Some(only);
        }
    }
    if let Some(peer) = find_matching(false) {
        return Some(peer);
    }
    if usb && address != crate::pairing::USB && name == "USB tethered phone" {
        let unique = unique_pin_peers(peers, true);
        if unique.len() == 1 {
            return peers.first();
        }
    }
    None
}

pub fn wifi_targets(
    original: SocketAddr,
    resume: bool,
    name: &str,
    service: Option<&str>,
    discovered: &[Device],
) -> Vec<SocketAddr> {
    if !resume {
        return vec![original];
    }
    let matching: Vec<SocketAddr> = discovered
        .iter()
        .filter(|device| {
            !device.usb
                && (service
                    .filter(|s| !s.is_empty())
                    .is_some_and(|s| device.service.as_deref() == Some(s))
                    || (!is_generic_name(name) && device.name == name))
        })
        .filter_map(|device| protocol::parse_address(&device.address).ok())
        .collect();
    if matching.is_empty() || matching.contains(&original) {
        let mut addresses = vec![original];
        for found in matching {
            if !addresses.contains(&found) {
                addresses.push(found);
            }
        }
        addresses
    } else {
        // Prefer live mDNS addresses over a stale DHCP IP so reconnect avoids a 4s timeout.
        let mut addresses = Vec::with_capacity(matching.len() + 1);
        for found in matching {
            if !addresses.contains(&found) {
                addresses.push(found);
            }
        }
        addresses.push(original);
        addresses
    }
}

fn recording_format(format: &Format, processed: bool) -> Format {
    let mut result = format.clone();
    if processed {
        result.sample = Sample::F32;
    }
    result
}

struct Credentials {
    pin: [u8; 32],
    proof: String,
    pairing: bool,
    service: Option<String>,
}

impl Credentials {
    fn from_peer(peer: &Peer) -> Self {
        Self {
            pin: peer.pin,
            proof: peer.token.clone(),
            pairing: false,
            service: peer.service.clone(),
        }
    }
}

enum DialError {
    AuthRejected(anyhow::Error),
    Refused(anyhow::Error),
    Transport(anyhow::Error),
}

fn is_version_mismatch(
    peer_app_version: Option<&str>,
    peer_protocol_version: Option<u32>,
) -> bool {
    match peer_protocol_version {
        Some(version) => version != protocol::PROTOCOL_VERSION,
        None => peer_app_version != Some(crate::updater::APP_VERSION),
    }
}

struct Established {
    stream: tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
    endpoint: SocketAddr,
    auth_token: Option<String>,
    auth_name: Option<String>,
    auth_service: Option<String>,
    auth_version: Option<String>,
    auth_protocol_version: Option<u32>,
    _forward: Option<crate::pairing::Forward>,
    #[cfg(target_os = "macos")]
    _relay: Option<crate::accessory_mac::Relay>,
}

pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|value| value.chars().take(60).collect())
        .filter(|value: &String| !value.is_empty())
        .unwrap_or_else(|| "VoxTether desktop".into())
}

pub fn pause_recording(app: &App) -> Result<()> {
    let mut guard = app.0.recording.lock().unwrap();
    let Some(recording) = guard.as_mut() else {
        bail!("No recording is active");
    };
    let paused = !recording.paused;
    recording.pause(paused)?;
    if !paused && app.0.status.lock().unwrap().format.is_none() {
        recording.disconnected();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};
    use sha2::{Digest, Sha256};
    use tokio::net::TcpListener;
    use tokio_rustls::TlsAcceptor;

    // Explicit opt-in only. Use a previously paired host and an isolated
    // receiver. No audio files, playback devices or changes to saved settings.
    #[tokio::test]
    #[ignore = "requires a paired Android host in USB mode"]
    async fn live_usb_effects() -> Result<()> {
        let path = std::env::var_os("VOXTETHER_USB_SETTINGS").context("Set VOXTETHER_USB_SETTINGS")?;
        let prefs: Preferences = serde_json::from_reader(std::fs::File::open(path)?)?;
        let (address, code) = crate::pairing::probe()?;
        ensure!(address == crate::pairing::USB, "Select USB debugging on the phone");
        let (pin, _) = protocol::pairing_code(&code)?;
        let peer = prefs.peers.iter().find(|p| p.pin == pin).context("Pair this phone first")?;
        let scratch = tempfile::tempdir()?;
        let app = App::new(scratch.path().to_owned())?;
        app.0.endpoints.lock().unwrap().clear();
        let tunnel = crate::pairing::Forward::open()?;
        let mut stream = protocol::connect(tunnel.0, None, pin).await?;
        protocol::authenticate(&mut stream, &prefs.id, &computer_name(), &peer.token, false).await?;
        let check = async {
            let mut s = audio::Settings {
                equalizer: true, compression: true, de_esser: true, drive: true,
                reverb: true, delay: true, gate: true, threshold_db: -90.,
                ..audio::Settings::default()
            };
            let mut active = 0;
            let mut peak = 0f32;
            let mut worst = 0f32;
            for i in 0..150 {
                s.bands[2].db = ((i % 25) as f32 - 12.) * 0.5;
                s.bypass = (40..60).contains(&i);
                if i == 70 { s.order.swap(2, 3); }
                *app.0.audio_preview.lock().unwrap() = Some(s.clone());
                let muted = (100..110).contains(&i);
                *app.0.manual_mute.lock().unwrap() = muted;
                sleep(Duration::from_millis(40)).await;
                let status = app.0.status.lock().unwrap().clone();
                if status.stage != "Streaming" { continue; }
                if active == 0 {
                    let f = status.format.as_ref().unwrap();
                    eprintln!("USB: {} Hz, {} channels, {:?}", f.rate, f.channels, f.sample);
                }
                let _ = app.0.meter.read(true);
                active += 1;
                peak = peak.max(status.input);
                worst = worst.max(status.compute_ms);
                ensure!(status.output.is_finite() && status.output <= 1.);
                if muted && status.muted { ensure!(status.output == 0.); }
            }
            eprintln!("{active} live checks, input peak {peak:.4}, max smoothed DSP {worst:.3} ms");
            ensure!(active >= 100 && peak > 0., "No sustained mic signal");
            ensure!(std::fs::read_dir(&app.0.recordings)?.next().is_none());
            Ok(())
        };
        tokio::select! {
            result = app.stream(stream, tunnel.0, peer.name.clone(), true, None, false) => {
                result?;
                bail!("Phone disconnected during verification")
            },
            result = check => result,
        }
    }

    fn sample_peer(name: &str, address: &str, service: Option<&str>, usb: bool, byte: u8) -> Peer {
        Peer {
            name: name.into(),
            address: address.into(),
            service: service.map(str::to_owned),
            pin: [byte; 32],
            token: format!("token-{byte}"),
            usb,
        }
    }

    #[test]
    fn peer_matching_handles_service_pin_name_and_usb_tether() {
        let wifi = sample_peer(
            "VoxTether · Pixel 8",
            "192.168.1.24:41873",
            Some("svc-1234"),
            false,
            1,
        );
        let legacy = sample_peer("VoxTether · Moto", "192.168.1.30:41873", None, false, 2);
        let tether = sample_peer(
            "VoxTether · Pixel 8",
            "192.168.42.129:41873",
            Some("svc-1234"),
            true,
            1,
        );
        let peers = vec![wifi.clone(), legacy.clone(), tether.clone()];

        // Match by mDNS service identity after DHCP IP change.
        let matched = find_peer(
            &peers,
            "192.168.1.57:41873",
            false,
            Some("svc-1234"),
            "Renamed Phone",
            None,
        )
        .unwrap();
        assert_eq!(matched.pin, [1; 32]);

        // Match by TLS pin hash (peer_id).
        let by_pin = find_peer(
            &peers,
            "192.168.1.99:41873",
            false,
            None,
            "Android phone",
            Some(&wifi.id()),
        )
        .unwrap();
        assert_eq!(by_pin.address, "192.168.1.24:41873");

        // Match by specific device name fallback when service is absent.
        let by_name = find_peer(
            &peers,
            "192.168.1.88:41873",
            false,
            None,
            "VoxTether · Moto",
            None,
        )
        .unwrap();
        assert_eq!(by_name.pin, [2; 32]);

        // Generic fallback names must never match.
        assert!(find_peer(&peers, "192.168.1.88:41873", false, None, "Android phone", None).is_none());

        // Single USB tethered peer matches across RNDIS subnet IP change.
        let by_tether = find_peer(
            &peers,
            "192.168.181.10:41873",
            true,
            None,
            "USB tethered phone",
            None,
        )
        .unwrap();
        assert_eq!(by_tether.pin, [1; 32]);
    }

    #[test]
    fn wifi_targets_prefers_live_mdns_on_dhcp_change() {
        let original: SocketAddr = "192.168.1.24:41873".parse().unwrap();
        let discovered = vec![Device {
            name: "VoxTether · Pixel 8".into(),
            address: "192.168.1.57:41873".into(),
            usb: false,
            service: Some("svc-1234".into()),
            paired: true,
            peer_id: None,
        }];
        let targets = wifi_targets(
            original,
            true,
            "VoxTether · Pixel 8",
            Some("svc-1234"),
            &discovered,
        );
        assert_eq!(
            targets,
            vec![
                "192.168.1.57:41873".parse().unwrap(),
                "192.168.1.24:41873".parse().unwrap(),
            ]
        );
        assert_eq!(
            wifi_targets(original, false, "VoxTether · Pixel 8", Some("svc-1234"), &discovered),
            vec![original]
        );
    }

    #[tokio::test]
    async fn remote_disconnect_resets_to_idle_without_reconnecting() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path().to_path_buf())?;
        let certificate = rcgen::generate_simple_self_signed(vec!["voxtether.local".into()])?;
        let pin: [u8; 32] = Sha256::digest(certificate.cert.der().as_ref()).into();
        let server = ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(
                vec![certificate.cert.der().clone()],
                PrivatePkcs8KeyDer::from(certificate.signing_key.serialize_der()).into(),
            )?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let token = base64::Engine::encode(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            [7u8; 32],
        );
        let server_task = tokio::spawn(async move {
            let acceptor = TlsAcceptor::from(Arc::new(server));
            let (tcp, _) = listener.accept().await?;
            let mut tls = acceptor.accept(tcp).await?;
            let _auth = protocol::read_frame(&mut tls, &mut Vec::new()).await?;
            protocol::control(
                &mut tls,
                json!({"accepted": true, "name": "VoxTether · Test", "service": "svc-test"}),
            )
            .await?;
            protocol::control(&mut tls, json!({"disconnect": true})).await?;
            Ok::<_, anyhow::Error>(())
        });
        let credentials = Credentials {
            pin,
            proof: token,
            pairing: false,
            service: None,
        };
        tokio::time::timeout(
            Duration::from_secs(5),
            app.run_link(address, "Android phone".into(), false, credentials),
        )
        .await?;
        server_task.await??;
        let snapshot = app.snapshot();
        assert_eq!(snapshot.status.stage, "Idle");
        assert!(app.0.prefs.lock().unwrap().last_peer.is_none());
        assert_eq!(snapshot.peers.len(), 1);
        assert_eq!(snapshot.peers[0].name, "VoxTether · Test");
        assert_eq!(snapshot.peers[0].service.as_deref(), Some("svc-test"));
        Ok(())
    }

    fn test_server_and_peer(
        address: SocketAddr,
        service: Option<&str>,
        usb: bool,
    ) -> Result<(ServerConfig, Peer)> {
        let certificate = rcgen::generate_simple_self_signed(vec!["voxtether.local".into()])?;
        let pin: [u8; 32] = Sha256::digest(certificate.cert.der().as_ref()).into();
        let server = ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.cert.der().clone()],
            PrivatePkcs8KeyDer::from(certificate.signing_key.serialize_der()).into(),
        )?;
        let token = base64::Engine::encode(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            [7u8; 32],
        );
        let peer = Peer {
            name: "VoxTether · Test".into(),
            address: address.to_string(),
            service: service.map(str::to_owned),
            pin,
            token,
            usb,
        };
        Ok((server, peer))
    }

    #[tokio::test]
    async fn autoconnect_connects_saved_wifi_peer_without_mdns_and_respects_disconnect_until_offline() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path().to_path_buf())?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let (server, peer) = test_server_and_peer(address, Some("svc-wifi"), false)?;
        let peer_id = peer.id();
        app.persist(|prefs| prefs.peers.push(peer))?;

        let acceptor = TlsAcceptor::from(Arc::new(server));
        let server_task = tokio::spawn(async move {
            // Session 1: accept auto-connect, then phone sends disconnect while keeping listener open.
            let (tcp1, _) = listener.accept().await?;
            let mut tls1 = acceptor.accept(tcp1).await?;
            let _ = protocol::read_frame(&mut tls1, &mut Vec::new()).await?;
            protocol::control(
                &mut tls1,
                json!({"accepted": true, "name": "VoxTether · Test", "service": "svc-wifi"}),
            )
            .await?;
            protocol::control(&mut tls1, json!({"disconnect": true})).await?;
            drop(tls1);

            // Accept the suppressed reachability check TCP probe (closes cleanly).
            let (tcp_probe, _) = listener.accept().await?;
            drop(tcp_probe);
            drop(listener);
            Ok::<_, anyhow::Error>(())
        });

        assert!(app.autoconnect_once(false, false).await);
        // Wait for session 1 remote disconnect to complete and return desktop to Idle.
        for _ in 0..40 {
            if app.snapshot().status.stage == "Idle" {
                break;
            }
            sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(app.snapshot().status.stage, "Idle");
        assert!(app.0.suppressed_peers.lock().unwrap().contains(&peer_id));

        // While phone is still listening, autoconnect must stay suppressed.
        assert!(!app.autoconnect_once(false, true).await);
        assert!(app.0.suppressed_peers.lock().unwrap().contains(&peer_id));

        server_task.await??;

        // Now listener is closed (phone stopped hosting): suppression clears on offline check.
        assert!(!app.autoconnect_once(false, true).await);
        assert!(!app.0.suppressed_peers.lock().unwrap().contains(&peer_id));
        Ok(())
    }

    #[tokio::test]
    async fn autoconnect_connects_via_mdns_on_dhcp_change_and_handles_auth_rejection() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path().to_path_buf())?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let new_address = listener.local_addr()?;
        // Saved peer has a stale address, while mDNS advertises new_address with matching service id.
        let (server, mut peer) = test_server_and_peer("127.0.0.1:1".parse().unwrap(), Some("svc-dhcp"), false)?;
        peer.name = "VoxTether · Pixel".into();
        let peer_id = peer.id();
        app.persist(|prefs| prefs.peers.push(peer))?;

        crate::discovery::apply_resolved(
            &app.0.discovered,
            "VoxTether · Pixel._voxtether._tcp.local.",
            vec![Device {
                name: "VoxTether · Pixel".into(),
                address: new_address.to_string(),
                usb: false,
                service: Some("svc-dhcp".into()),
                paired: false,
                peer_id: None,
            }],
        );

        let acceptor = TlsAcceptor::from(Arc::new(server));
        let server_task = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await?;
            let mut tls = acceptor.accept(tcp).await?;
            let _ = protocol::read_frame(&mut tls, &mut Vec::new()).await?;
            protocol::control(&mut tls, json!({"error": "Check failed."})).await?;
            Ok::<_, anyhow::Error>(())
        });

        assert!(!app.autoconnect_once(false, false).await);
        server_task.await??;
        let snapshot = app.snapshot();
        assert_eq!(snapshot.status.stage, "Error");
        assert!(snapshot.status.problem.contains("Authentication failed"));
        assert!(app.0.suppressed_peers.lock().unwrap().contains(&peer_id));
        Ok(())
    }

    #[test]
    fn find_peer_reuses_credentials_across_transports_by_service_or_single_phone() {
        let wifi = sample_peer(
            "VoxTether · Pixel 8",
            "192.168.1.24:41873",
            Some("svc-1234"),
            false,
            1,
        );
        let peers = vec![wifi.clone()];
        let matched = find_peer(&peers, "192.168.42.10:41873", true, None, "USB tethered phone", None).unwrap();
        assert_eq!(matched.pin, [1; 32]);
    }

    #[tokio::test]
    async fn auth_exchanges_app_version_and_flags_mismatch_without_error() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let app = App::new(temp.path().to_path_buf())?;
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let (server, peer) = test_server_and_peer(address, Some("svc-ver"), false)?;
        let acceptor = TlsAcceptor::from(Arc::new(server));

        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let server_task = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await?;
            let mut tls = acceptor.accept(tcp).await?;
            let Frame::Control(auth) = protocol::read_frame(&mut tls, &mut Vec::new()).await? else {
                panic!("expected auth control frame");
            };
            assert_eq!(
                auth.get("app_version").and_then(serde_json::Value::as_str),
                Some(crate::updater::APP_VERSION)
            );
            protocol::control(
                &mut tls,
                json!({
                    "accepted": true,
                    "name": "VoxTether · VersionTest",
                    "service": "svc-ver",
                    "app_version": "0.1.0"
                }),
            )
            .await?;
            protocol::control(
                &mut tls,
                json!({
                    "format": {
                        "rate": 48000,
                        "channels": 1,
                        "sample": "s16",
                        "source": "MIC",
                        "raw": false,
                        "route": "Built-in",
                        "profile": "Balanced",
                        "mono_playout": false,
                        "effects": ""
                    }
                }),
            )
            .await?;
            let _ = tokio::time::timeout(Duration::from_secs(5), done_rx).await;
            Ok::<_, anyhow::Error>(())
        });

        let mut creds = Credentials::from_peer(&peer);
        let established = app
            .dial_and_authenticate(address, None, false, &mut creds, Duration::from_secs(2))
            .await
            .map_err(|_| anyhow::anyhow!("dial failed"))?;
        assert_eq!(established.auth_version.as_deref(), Some("0.1.0"));
        let mut name = peer.name.clone();
        assert!(app.commit_autoconnect(established, false, &mut name, creds));

        for _ in 0..100 {
            let snap = app.snapshot();
            if snap.status.stage == "Streaming" {
                assert_eq!(snap.status.peer_version.as_deref(), Some("0.1.0"));
                assert!(snap.status.version_mismatch);
                assert!(snap.status.problem.is_empty());
                break;
            }
            sleep(Duration::from_millis(20)).await;
        }
        let snap = app.snapshot();
        assert_eq!(snap.status.stage, "Streaming");
        assert!(snap.status.version_mismatch);
        assert!(snap.status.problem.is_empty());
        let _ = done_tx.send(());
        let _ = app.close_link(true);
        server_task.await??;
        Ok(())
    }
}
