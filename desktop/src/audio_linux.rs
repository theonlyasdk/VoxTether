use super::Endpoint;
use crate::protocol::Format;
use anyhow::{Context, Result, ensure};
use std::{
    io::Write,
    process::{Child, ChildStdin, Command, Stdio},
    time::{Duration, Instant},
};

const SINK: &str = "voxtether_feed";
const SOURCE: &str = "voxtether_microphone";

fn pactl(args: &[&str]) -> Result<String> {
    let result = Command::new("pactl")
        .args(args)
        .output()
        .context("Install PipeWire PulseAudio compatibility and pactl")?;
    ensure!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr).trim()
    );
    Ok(String::from_utf8(result.stdout)?)
}

pub fn endpoints() -> Result<Vec<Endpoint>> {
    pactl(&["info"])?;
    Ok(vec![Endpoint {
        id: SINK.into(),
        name: "VoxTether Microphone".into(),
    }])
}
pub fn default_capture_name() -> &'static str {
    "VoxTether_Microphone"
}
pub fn setup() -> Result<()> {
    pactl(&["info"]).map(drop)
}

struct Modules(Vec<String>);
impl Drop for Modules {
    fn drop(&mut self) {
        for module in self.0.iter().rev() {
            let _ = pactl(&["unload-module", module]);
        }
    }
}

pub struct Output {
    child: Child,
    input: Option<ChildStdin>,
    rate: u32,
    channels: u16,
    next: Instant,
    _modules: Modules,
}

impl Output {
    pub fn open(_: &Endpoint, format: &Format) -> Result<Self> {
        let mut modules = Modules(Vec::new());
        let sink = pactl(&[
            "load-module",
            "module-null-sink",
            &format!("sink_name={SINK}"),
            "sink_properties=device.description=VoxTether_Feed",
            &format!("rate={}", format.rate),
            &format!("channels={}", format.channels.max(2)),
        ])?;
        modules.0.push(sink.trim().into());
        let source = pactl(&[
            "load-module",
            "module-remap-source",
            &format!("master={SINK}.monitor"),
            &format!("source_name={SOURCE}"),
            "source_properties=device.description=VoxTether_Microphone",
        ])?;
        modules.0.push(source.trim().into());
        let channels = format.channels.max(2);
        let mut child = Command::new("pacat")
            .args([
                "--playback",
                "--raw",
                "--format=float32le",
                "--latency-msec=18",
                &format!("--device={SINK}"),
                &format!("--rate={}", format.rate),
                &format!("--channels={channels}"),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("Install pacat to feed the PipeWire virtual microphone")?;
        let input = child.stdin.take();
        Ok(Self {
            child,
            input,
            rate: format.rate,
            channels,
            next: Instant::now(),
            _modules: modules,
        })
    }
    pub fn format(&self) -> (u32, u16, String) {
        (
            self.rate,
            self.channels,
            format!("{} Hz · 32-bit float · {} ch", self.rate, self.channels),
        )
    }
    pub fn available(&self) -> Result<usize> {
        Ok(if Instant::now() >= self.next {
            self.rate as usize / 100
        } else {
            0
        })
    }
    pub fn write(&mut self, samples: &[f32]) -> Result<()> {
        let input = self
            .input
            .as_mut()
            .context("Virtual microphone output stopped")?;
        let mut bytes = Vec::with_capacity(samples.len() * 4);
        for sample in samples {
            bytes.extend(sample.to_le_bytes());
        }
        input.write_all(&bytes)?;
        self.next = self.next.max(Instant::now() - Duration::from_millis(30))
            + Duration::from_secs_f64(
                samples.len() as f64 / self.channels as f64 / self.rate as f64,
            );
        Ok(())
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
