use crate::{
    audio::{self, Endpoint, Mode, OutputStatus, Playout, Processor},
    discovery::{self, Device, Discovered, Wired},
    protocol::{self, Format, Frame, Peer, Sample},
    recording::{self, Container, Recording},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    net::SocketAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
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
    pub visualization: Visualization,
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
            visualization: Visualization::Bars,
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Visualization {
    Bars,
    Dots,
    Ribbon,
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
    pub problem: String,
    pub dsp_ms: u32,
    pub compute_ms: f32,
    pub denoiser: &'static str,
    pub jitter_ms: f64,
    pub rtt_ms: Option<u64>,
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
            problem: String::new(),
            dsp_ms: 0,
            compute_ms: 0.,
            denoiser: "",
            jitter_ms: 0.0,
            rtt_ms: None,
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
    pub status: Mutex<Status>,
    pub device_output: Mutex<Arc<Mutex<OutputStatus>>>,
    pub endpoints: Mutex<Vec<Endpoint>>,
    pub discovered: Discovered,
    pub wired: Mutex<Vec<Wired>>,
    pub recording: Mutex<Option<Recording>>,
    pub saving: Mutex<bool>,
    pub recording_problem: Mutex<String>,
    pub manual_mute: Mutex<bool>,
    pub ptt_held: Mutex<bool>,
    pub invite: Mutex<Option<crate::pairing::Invite>>,
    pub auto_usb: Mutex<bool>,
    pub style_changed: tokio::sync::Notify,
    pub cancel: watch::Sender<u64>,
}

#[derive(Serialize)]
pub struct Snapshot {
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
    pub visualization: Visualization,
    pub recording: Option<(f64, bool)>,
    pub saving: bool,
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
        if prefs.id.is_empty() {
            prefs.id = recording::identifier()?;
            recording::save_json(&path, &prefs)?;
        }
        let recovery = recording::recover(&recordings)
            .err()
            .map(|error| format!("Recording recovery: {error:#}"))
            .unwrap_or_default();
        let endpoints = audio::endpoints().unwrap_or_default();
        let app = Self(Arc::new(Inner {
            _lock: lock,
            root,
            recordings,
            prefs: Mutex::new(prefs),
            status: Mutex::new(Status::default()),
            device_output: Mutex::new(Arc::default()),
            endpoints: Mutex::new(endpoints),
            discovered: discovery::browse(),
            wired: Mutex::new(discovery::wired()),
            recording: Mutex::default(),
            saving: Mutex::default(),
            recording_problem: Mutex::new(recovery),
            manual_mute: Mutex::default(),
            ptt_held: Mutex::default(),
            invite: Mutex::default(),
            auto_usb: Mutex::default(),
            style_changed: tokio::sync::Notify::new(),
            cancel: watch::channel(0).0,
        }));
        let weak = Arc::downgrade(&app.0);
        std::thread::spawn(move || {
            while let Some(inner) = weak.upgrade() {
                let wired = discovery::wired();
                *inner.wired.lock().unwrap() = wired;
                drop(inner);
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        Ok(app)
    }

    pub fn persist(&self, update: impl FnOnce(&mut Preferences)) -> Result<()> {
        let mut prefs = self.0.prefs.lock().unwrap();
        let mut next = prefs.clone();
        update(&mut next);
        recording::save_json(&self.0.root.join("settings.json"), &next)?;
        *prefs = next;
        Ok(())
    }

    pub fn snapshot(&self) -> Snapshot {
        let devices = discovery::list(&self.0.discovered, &self.0.wired.lock().unwrap());
        let prefs = self.0.prefs.lock().unwrap().clone();
        let peers = prefs
            .peers
            .iter()
            .map(|peer| Device {
                name: peer.name.clone(),
                address: peer.address.clone(),
                usb: peer.usb,
            })
            .collect();
        let endpoints = self.0.endpoints.lock().unwrap().clone();
        let output_device = self.0.device_output.lock().unwrap().lock().unwrap().clone();
        let mut status = self.0.status.lock().unwrap().clone();
        status.muted = self.muted(prefs.audio.mode);
        Snapshot {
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
            visualization: prefs.visualization,
            recording: self
                .0
                .recording
                .lock()
                .unwrap()
                .as_ref()
                .map(Recording::status),
            saving: *self.0.saving.lock().unwrap(),
            recording_problem: self.0.recording_problem.lock().unwrap().clone(),
            capture_name: audio::default_capture_name(),
        }
    }

    pub fn muted(&self, mode: Mode) -> bool {
        *self.0.manual_mute.lock().unwrap()
            || (mode == Mode::PushToTalk && !*self.0.ptt_held.lock().unwrap())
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
            if let Err(error) = writer.stop() {
                *state.0.recording_problem.lock().unwrap() =
                    format!("Recording retained for recovery: {error:#}");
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
        if forget_resume {
            *self.0.auto_usb.lock().unwrap() = false;
        }
        self.0.cancel.send_modify(|generation| *generation += 1);
        *self.0.status.lock().unwrap() = Status::default();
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
    ) -> Result<()> {
        let endpoint = protocol::parse_address(&address)?;
        let prefs = self.0.prefs.lock().unwrap().clone();
        let saved = prefs
            .peers
            .iter()
            .find(|peer| peer.address == address && peer.usb == usb)
            .cloned();
        let credentials = if let Some(code) = code.filter(|code| !code.trim().is_empty()) {
            let (pin, proof) = protocol::pairing_code(&code)?;
            Credentials {
                pin,
                proof,
                pairing: true,
            }
        } else {
            let peer = saved.context("Enter the pairing code shown on the phone")?;
            Credentials {
                pin: peer.pin,
                proof: peer.token,
                pairing: false,
            }
        };
        self.close_link(false)?;
        *self.0.invite.lock().unwrap() = None;
        let state = self.clone();
        let mut cancel = self.0.cancel.subscribe();
        cancel.borrow_and_update();
        tauri::async_runtime::spawn(async move {
            tokio::select! {
                _ = cancel.changed() => {},
                _ = state.run_link(endpoint, name, usb, credentials) => {},
            }
        });
        Ok(())
    }

    pub fn resume_last(&self) {
        let prefs = self.0.prefs.lock().unwrap().clone();
        if let Some(peer) = prefs
            .peers
            .iter()
            .find(|peer| Some(peer.address.as_str()) == prefs.last_peer.as_deref())
        {
            if peer.address == crate::pairing::USB {
                *self.0.auto_usb.lock().unwrap() = true;
                return;
            }
            let _ = self.launch_link(peer.address.clone(), peer.name.clone(), peer.usb, None);
        }
    }

    fn mark_disconnected(&self) {
        if let Some(writer) = self.0.recording.lock().unwrap().as_mut() {
            writer.disconnected();
        }
    }

    async fn run_link(
        &self,
        original: SocketAddr,
        name: String,
        usb: bool,
        mut credential: Credentials,
    ) {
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
            let targets = self.targets(original, usb, !credential.pairing, &name);
            let mut error = anyhow::anyhow!(if usb {
                "Connect a data cable and enable USB tethering."
            } else {
                "The phone is unavailable. Check Wi-Fi and hosting on the phone."
            });
            for (endpoint, bind) in targets {
                #[cfg(target_os = "macos")]
                let relay = if usb && endpoint == crate::accessory_mac::ADDRESS {
                    match crate::accessory_mac::relay() {
                        Ok(relay) => Some(relay),
                        Err(failure) => {
                            error = failure;
                            continue;
                        }
                    }
                } else {
                    None
                };
                #[cfg(target_os = "macos")]
                let actual = relay.as_ref().map_or(endpoint, |relay| relay.address);
                #[cfg(not(target_os = "macos"))]
                let actual = endpoint;
                let forward = if usb && endpoint.to_string() == crate::pairing::USB {
                    match tauri::async_runtime::spawn_blocking(crate::pairing::Forward::open).await
                    {
                        Ok(Ok(tunnel)) => Some(tunnel),
                        _ => {
                            error = anyhow::anyhow!("Reconnect your authorized USB phone.");
                            break;
                        }
                    }
                } else {
                    None
                };
                let actual = forward.as_ref().map_or(actual, |tunnel| tunnel.0);
                match protocol::connect(actual, bind, credential.pin).await {
                    Ok(mut stream) => {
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
                            Ok(token) => {
                                if let Some(token) = token {
                                    credential.proof = token;
                                    credential.pairing = false;
                                }
                                let address = endpoint.to_string();
                                let peer = Peer {
                                    name: name.clone(),
                                    address: address.clone(),
                                    pin: credential.pin,
                                    token: credential.proof.clone(),
                                    usb,
                                };
                                if let Err(failure) = self.persist(|prefs| {
                                    prefs.peers.retain(|stored| {
                                        stored.usb != peer.usb
                                            || (stored.pin != peer.pin
                                                && stored.address != peer.address)
                                    });
                                    for stored in prefs
                                        .peers
                                        .iter_mut()
                                        .filter(|stored| stored.pin == peer.pin)
                                    {
                                        stored.token.clone_from(&peer.token);
                                    }
                                    prefs.peers.push(peer);
                                    prefs.last_peer = Some(address);
                                }) {
                                    error = failure;
                                    break;
                                }
                                backoff = 500;
                                if let Err(failure) =
                                    self.stream(stream, endpoint, name.clone(), usb).await
                                {
                                    error = failure;
                                }
                                break;
                            }
                            Err(failure) => {
                                if endpoint.to_string() == crate::pairing::USB
                                    && !credential.pairing
                                {
                                    *self.0.status.lock().unwrap() = Status {
                                        stage: "Error", usb, address: endpoint.to_string(),
                                        problem: "USB authentication failed. Forget the phone in Settings, then select USB again.".into(),
                                        ..Status::default()
                                    };
                                    return;
                                }
                                error = failure;
                            }
                        }
                    }
                    Err(failure) => {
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
        let mut addresses = vec![(original, None)];
        if resume {
            for device in discovery::list(&self.0.discovered, &[])
                .into_iter()
                .filter(|device| device.name == name)
            {
                if let Ok(found) = protocol::parse_address(&device.address) {
                    if found != original {
                        addresses.push((found, None));
                    }
                }
            }
        }
        addresses
    }

    async fn stream(
        &self,
        stream: tokio_rustls::client::TlsStream<tokio::net::TcpStream>,
        endpoint: SocketAddr,
        name: String,
        usb: bool,
    ) -> Result<()> {
        let (mut reader, mut writer) = tokio::io::split(stream);
        let clock = Instant::now();
        let status_updates = async {
            loop {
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
                protocol::control(
                    &mut writer,
                    json!({"status":status, "ping": clock.elapsed().as_millis() as u64,
                    "rtt_ms": rtt_ms, "visualization": style}),
                )
                .await?;
                tokio::select! {
                    _ = sleep(Duration::from_millis(500)) => {},
                    _ = self.0.style_changed.notified() => {},
                }
            }
            #[allow(unreachable_code)]
            Ok(())
        };
        let receive = async {
            let mut format: Option<Format> = None;
            let mut expected_frame = 0;
            let mut wave_frames = 0;
            let mut wave_peak = 0f32;
            let mut previous = None::<(u64, Instant)>;
            let mut jitter_ms = 0.0;
            let mut stem = None::<Playout>;
            let mut processor = Processor::default();
            let mut current_output = String::new();
            loop {
                let next = timeout(Duration::from_secs(2), protocol::read_frame(&mut reader))
                    .await
                    .context("Audio timed out. Reconnecting to the phone.")??;
                match next {
                    Frame::Control(value) => {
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
                            let current = format
                                .as_ref()
                                .context("Device details arrived before format")?;
                            ensure!(
                                current.rate == updated.rate
                                    && current.channels == updated.channels
                                    && current.sample == updated.sample,
                                "PCM format changed without a format announcement"
                            );
                            self.0.status.lock().unwrap().format = Some(updated.clone());
                            format = Some(updated);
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
                        format = Some(new.clone());
                        *self.0.status.lock().unwrap() = Status {
                            stage: "Streaming",
                            address: endpoint.to_string(),
                            name: name.clone(),
                            usb,
                            format: Some(new),
                            ..Status::default()
                        };
                    }
                    Frame::Audio {
                        first,
                        phone_time_ns,
                        pcm,
                    } => {
                        let format = format.as_ref().context("Audio arrived before its format")?;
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
                        let (settings, selected_output) = {
                            let prefs = self.0.prefs.lock().unwrap();
                            (prefs.audio.clone(), prefs.output.clone())
                        };
                        let mut samples: Vec<_> = pcm
                            .chunks_exact(format.sample.bytes())
                            .map(|sample| format.sample.unpack(sample))
                            .collect();
                        let input_peak = audio::peak(&samples);
                        let muted = self.muted(settings.mode);
                        let compute_start = Instant::now();
                        processor.process(&mut samples, format, &settings, muted);
                        let compute_ms = compute_start.elapsed().as_secs_f32() * 1000.;
                        let output_peak = audio::peak(&samples);
                        {
                            let mut writer = self.0.recording.lock().unwrap();
                            if let Some(recording) = writer.as_mut() {
                                let processed = recording.processed;
                                let data;
                                let input = if processed {
                                    data = samples
                                        .iter()
                                        .flat_map(|sample| sample.to_le_bytes())
                                        .collect::<Vec<_>>();
                                    data.as_slice()
                                } else {
                                    pcm.as_slice()
                                };
                                if let Err(error) =
                                    recording.append(&recording_format(format, processed), input)
                                {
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
                        // Same three capture blocks per bar as Android, before DSP.
                        wave_frames += frames;
                        wave_peak = wave_peak.max(input_peak);
                        if wave_frames >= (format.rate as usize / 100) * 3 {
                            status.waveform.rotate_left(1);
                            status.waveform[47] = wave_peak;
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
            Ok(())
        };
        tokio::select! {
            result = status_updates => result,
            result = receive => result,
        }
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
