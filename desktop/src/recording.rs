use crate::{
    containers::{self, Marker},
    protocol::{Format, Sample},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PART_LIMIT: u64 = 3_500_000_000;

pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut temporary =
        tempfile::NamedTempFile::new_in(path.parent().context("Missing parent directory")?)?;
    serde_json::to_writer(&mut temporary, value)?;
    temporary.flush()?;
    temporary.as_file().sync_all()?;
    temporary.persist(path)?;
    Ok(())
}

pub fn identifier() -> Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(hex::encode(bytes))
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    Wav,
    Flac,
}
impl Container {
    fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Flac => "flac",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Take {
    pub id: String,
    pub name: String,
    pub created: u64,
    pub format: Format,
    pub container: Container,
    pub frames: u64,
    pub markers: Vec<Marker>,
    pub processed: bool,
    #[serde(default)]
    pub size: u64,
}

impl Take {
    pub fn path(&self, root: &Path) -> PathBuf {
        root.join(format!("{}.{}", self.id, self.container.extension()))
    }
    fn metadata(&self, root: &Path) -> PathBuf {
        root.join(format!("{}.json", self.id))
    }
}

struct Part {
    take: Take,
    pcm: BufWriter<File>,
    path: PathBuf,
    checkpoint: Instant,
    syncing: Option<std::thread::JoinHandle<()>>,
}

impl Part {
    fn open(
        root: &Path,
        name: String,
        format: Format,
        container: Container,
        processed: bool,
    ) -> Result<Self> {
        let id = identifier()?;
        let path = root.join(format!("{id}.pcm.partial"));
        let take = Take {
            id,
            name,
            created: SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs(),
            format,
            container,
            frames: 0,
            markers: Vec::new(),
            processed,
            size: 0,
        };
        let pcm = OpenOptions::new()
            .write(true)
            .read(true)
            .create_new(true)
            .open(&path)?;
        let mut part = Self {
            take,
            pcm: BufWriter::new(pcm),
            path,
            checkpoint: Instant::now(),
            syncing: None,
        };
        part.commit(root)?;
        Ok(part)
    }

    fn wait_checkpoint(&mut self) {
        if let Some(handle) = self.syncing.take() {
            let _ = handle.join();
        }
    }

    fn commit(&mut self, root: &Path) -> Result<()> {
        self.wait_checkpoint();
        self.pcm.flush()?;
        self.pcm.get_ref().sync_data()?;
        save_json(&root.join(format!("{}.journal", self.take.id)), &self.take)?;
        self.checkpoint = Instant::now();
        Ok(())
    }

    fn append(&mut self, root: &Path, bytes: &[u8]) -> Result<()> {
        ensure!(
            bytes.len() % self.take.format.frame_bytes() == 0,
            "Incomplete PCM frame"
        );
        self.pcm.write_all(bytes)?;
        self.take.frames += (bytes.len() / self.take.format.frame_bytes()) as u64;
        if self.checkpoint.elapsed() >= Duration::from_secs(1) && self.syncing.is_none() {
            // Keep fsync and journal writes off the audio task. Ordering is kept
            // because every later commit waits for this checkpoint first.
            self.pcm.flush()?;
            if let Ok(file) = self.pcm.get_ref().try_clone() {
                let take = self.take.clone();
                let journal = root.join(format!("{}.journal", take.id));
                self.checkpoint = Instant::now();
                self.syncing = Some(std::thread::spawn(move || {
                    if file.sync_data().is_ok() {
                        let _ = save_json(&journal, &take);
                    }
                }));
            }
        }
        Ok(())
    }

    fn close(mut self, root: &Path) -> Result<String> {
        self.commit(root)?;
        drop(self.pcm);
        finish(root, self.take, &self.path)
    }
}

fn finish(root: &Path, mut take: Take, raw: &Path) -> Result<String> {
    let mut pcm = BufReader::new(File::open(raw)?);
    let mut temporary = tempfile::NamedTempFile::new_in(root)?;
    {
        let mut output = BufWriter::new(temporary.as_file_mut());
        match take.container {
            Container::Wav => containers::write_wav(
                &mut output,
                &mut pcm,
                &take.format,
                take.frames,
                &take.markers,
            )?,
            Container::Flac => {
                containers::write_flac(&mut output, &mut pcm, &take.format, take.frames)?
            }
        }
        output.flush()?;
    }
    temporary.as_file().sync_all()?;
    take.size = temporary.as_file().metadata()?.len();
    temporary.persist(take.path(root))?;
    save_json(&take.metadata(root), &take)?;
    fs::remove_file(root.join(format!("{}.journal", take.id)))?;
    fs::remove_file(raw)?;
    Ok(take.id)
}

pub fn recover(root: &Path) -> Result<()> {
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path
            .extension()
            .is_none_or(|extension| extension != "journal")
        {
            continue;
        }
        let mut take: Take = serde_json::from_reader(File::open(&path)?)?;
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .context("Invalid journal name")?;
        ensure!(
            take.id == name && valid_id(name),
            "Invalid recording journal"
        );
        let raw = root.join(format!("{name}.pcm.partial"));
        let bytes = fs::metadata(&raw)?.len();
        take.format.validate()?;
        take.frames = take.frames.min(bytes / take.format.frame_bytes() as u64);
        take.markers.retain(|marker| marker.frame <= take.frames);
        take.markers.push(Marker {
            frame: take.frames,
            label: "Recovered checkpoint".into(),
        });
        finish(root, take, &raw)?;
    }
    Ok(())
}

pub struct Recording {
    root: PathBuf,
    part: Option<Part>,
    selected: Container,
    name: String,
    index: u32,
    pub processed: bool,
    pub paused: bool,
    gap: Option<Instant>,
    last_sample: Option<Instant>,
}

impl Recording {
    pub fn new(
        root: PathBuf,
        format: Format,
        selected: Container,
        processed: bool,
    ) -> Result<Self> {
        ensure!(
            !matches!((selected, format.sample), (Container::Flac, Sample::F32)),
            "Floating-point audio requires WAV"
        );
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let name = format!("Recording {timestamp}");
        let part = Part::open(&root, name.clone(), format, selected, processed)?;
        Ok(Self {
            root,
            part: Some(part),
            selected,
            name,
            index: 1,
            processed,
            paused: false,
            gap: None,
            last_sample: None,
        })
    }

    pub fn status(&self) -> (f64, bool) {
        (
            self.part.as_ref().map_or(0.0, |part| {
                part.take.frames as f64 / part.take.format.rate as f64
            }),
            self.paused,
        )
    }

    pub fn marker(&mut self, label: String) -> Result<()> {
        let part = self.part.as_mut().context("Recording has stopped")?;
        ensure!(part.take.markers.len() < 8192, "Marker limit reached");
        part.take.markers.push(Marker {
            frame: part.take.frames,
            label: label.chars().take(100).filter(|c| *c != '\0').collect(),
        });
        part.commit(&self.root)
    }

    pub fn disconnected(&mut self) {
        if !self.paused {
            self.gap
                .get_or_insert_with(|| self.last_sample.unwrap_or_else(Instant::now));
        }
    }

    pub fn pause(&mut self, paused: bool) -> Result<()> {
        if paused && !self.paused {
            self.fill_gap()?;
        }
        if self.paused != paused {
            self.marker(if paused {
                "Paused".into()
            } else {
                "Resumed".into()
            })?;
            self.paused = paused;
            self.last_sample = None;
        }
        Ok(())
    }

    fn fill_gap(&mut self) -> Result<()> {
        if let Some(start) = self.gap.take() {
            let part = self.part.as_ref().context("Recording has stopped")?;
            let seconds = start.elapsed().as_secs_f64();
            let bytes_per_frame = part.take.format.frame_bytes();
            let frames = (seconds * part.take.format.rate as f64).round() as u64;
            self.marker(format!("Connection gap ({seconds:.2} s)"))?;
            let zeros = vec![0; 4096 * bytes_per_frame];
            let mut remaining = frames;
            while remaining > 0 {
                let chunk = remaining.min(4096) as usize;
                self.append_current(&zeros[..chunk * bytes_per_frame])?;
                remaining -= chunk as u64;
            }
        }
        Ok(())
    }

    pub fn append(&mut self, format: &Format, bytes: &[u8]) -> Result<()> {
        self.fill_gap()?;
        if let Some(part) = self.part.as_mut() {
            let current = &part.take.format;
            if current.rate != format.rate
                || current.channels != format.channels
                || current.sample != format.sample
            {
                self.new_part(format.clone())?;
            } else if current != format {
                part.take.format = format.clone();
            }
        }
        if !self.paused {
            self.append_current(bytes)?;
            self.last_sample = Some(Instant::now());
        }
        Ok(())
    }

    fn append_current(&mut self, bytes: &[u8]) -> Result<()> {
        let part = self.part.as_ref().context("Recording has stopped")?;
        if part.take.frames * part.take.format.frame_bytes() as u64 + bytes.len() as u64
            > PART_LIMIT
        {
            self.new_part(part.take.format.clone())?;
        }
        self.part
            .as_mut()
            .context("Recording has stopped")?
            .append(&self.root, bytes)
    }

    fn new_part(&mut self, format: Format) -> Result<()> {
        let container = if format.sample == Sample::F32 {
            Container::Wav
        } else {
            self.selected
        };
        let index = self.index + 1;
        let next = Part::open(
            &self.root,
            format!("{} (part {index})", self.name),
            format,
            container,
            self.processed,
        )?;
        if let Some(part) = self.part.replace(next) {
            part.close(&self.root)?;
        }
        self.index = index;
        Ok(())
    }

    pub fn stop(mut self) -> Result<String> {
        self.fill_gap()?;
        self.part
            .take()
            .context("Recording has stopped")?
            .close(&self.root)
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub fn get(root: &Path, id: &str) -> Result<Take> {
    ensure!(valid_id(id), "Invalid recording ID");
    let take: Take = serde_json::from_reader(File::open(root.join(format!("{id}.json")))?)?;
    ensure!(take.id == id, "Recording metadata does not match");
    take.format.validate()?;
    Ok(take)
}

pub fn library(root: &Path) -> Result<Vec<Take>> {
    let mut takes = Vec::new();
    for entry in fs::read_dir(root)? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            if let Some(id) = path.file_stem().and_then(|name| name.to_str()) {
                if let Ok(take) = get(root, id) {
                    takes.push(take);
                }
            }
        }
    }
    takes.sort_by(|a, b| b.created.cmp(&a.created).then(a.name.cmp(&b.name)));
    Ok(takes)
}

pub fn rename(root: &Path, id: &str, name: String) -> Result<()> {
    let name = name.trim();
    ensure!(
        !name.is_empty() && name.chars().count() <= 120,
        "Enter a name between 1 and 120 characters"
    );
    let mut take = get(root, id)?;
    take.name = name.into();
    save_json(&take.metadata(root), &take)
}

pub fn rename_marker(root: &Path, id: &str, index: usize, label: String) -> Result<()> {
    let label: String = label.trim().chars().take(100).filter(|c| *c != '\0').collect();
    ensure!(
        !label.is_empty(),
        "Enter a marker label between 1 and 100 characters"
    );
    let mut take = get(root, id)?;
    let marker = take.markers.get_mut(index).context("Marker not found")?;
    marker.label = label;
    save_json(&take.metadata(root), &take)
}

pub fn delete(root: &Path, id: &str) -> Result<()> {
    let take = get(root, id)?;
    fs::remove_file(take.path(root))?;
    fs::remove_file(take.metadata(root))?;
    Ok(())
}

fn samples(root: &Path, take: &Take, mut consume: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
    let mut input = BufReader::new(File::open(take.path(root))?);
    if let Container::Flac = take.container {
        return containers::read_flac(input, &take.format, take.frames, consume);
    }
    let mut riff = [0; 12];
    input.read_exact(&mut riff)?;
    ensure!(
        &riff[..4] == b"RIFF" && &riff[8..] == b"WAVE",
        "Invalid WAV"
    );
    let mut header = [0; 8];
    loop {
        input.read_exact(&mut header)?;
        let len = u32::from_le_bytes(header[4..].try_into()?) as u64;
        if &header[..4] == b"data" {
            let mut scratch = vec![0; 4096 * take.format.frame_bytes()];
            let mut remaining = take.frames * take.format.frame_bytes() as u64;
            ensure!(len >= remaining, "Incomplete WAV");
            while remaining > 0 {
                let count = remaining.min(scratch.len() as u64) as usize;
                input.read_exact(&mut scratch[..count])?;
                consume(&scratch[..count])?;
                remaining -= count as u64;
            }
            return Ok(());
        }
        input.seek(SeekFrom::Current((len + len % 2) as i64))?;
    }
}

pub fn waveform(root: &Path, take: &Take) -> Result<Vec<f32>> {
    let mut peaks = vec![0.0f32; 256];
    let mut frame = 0;
    samples(root, take, |block| {
        for data in block.chunks_exact(take.format.frame_bytes()) {
            let bin = ((frame * 256 / take.frames.max(1)) as usize).min(255);
            for sample in data.chunks_exact(take.format.sample.bytes()) {
                peaks[bin] = peaks[bin].max(take.format.sample.unpack(sample).abs());
            }
            frame += 1;
        }
        Ok(())
    })?;
    Ok(peaks)
}

pub fn trim(root: &Path, take: &Take, start: u64, end: u64, replace: bool) -> Result<()> {
    ensure!(
        start < end && end <= take.frames,
        "Select a valid trim range"
    );
    let mut result = take.clone();
    if !replace {
        result.id = identifier()?;
        result.name = format!("{} (trimmed)", take.name);
        result.created = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    }
    result.frames = end - start;
    result
        .markers
        .retain(|marker| marker.frame >= start && marker.frame < end);
    for marker in &mut result.markers {
        marker.frame -= start;
    }
    let path = root.join(format!("{}.pcm.partial", identifier()?));
    let mut raw = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    let mut frame = 0;
    let frame_bytes = take.format.frame_bytes();
    let trimmed = samples(root, take, |block| {
        let next = frame + (block.len() / frame_bytes) as u64;
        if next > start && frame < end {
            let from = (start.saturating_sub(frame) as usize) * frame_bytes;
            let to = ((end.min(next) - frame) as usize) * frame_bytes;
            raw.write_all(&block[from..to])?;
        }
        frame = next;
        Ok(())
    });
    let trimmed = trimmed.and_then(|_| raw.sync_data().map_err(Into::into));
    drop(raw);
    let completion = trimmed.and_then(|_| {
        let durable = root.join(format!("{}.pcm.partial", result.id));
        fs::rename(&path, &durable)?;
        save_json(&root.join(format!("{}.journal", result.id)), &result)?;
        finish(root, result, &durable).map(|_| ())
    });
    if path.exists() {
        let _ = fs::remove_file(&path);
    }
    completion
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format() -> Format {
        Format {
            rate: 48000,
            channels: 2,
            sample: Sample::S16,
            source: "fixture".into(),
            raw: true,
            route: "fixture".into(),
            profile: "Maximum".into(),
            mono_playout: false,
            device_rate: Some(48000),
            device_channels: Some(2),
            device_encoding: Some(Sample::S16),
            effects: String::new(),
        }
    }

    #[test]
    fn recording_keeps_a_gap_and_trims_without_changing_pcm() -> Result<()> {
        let fixture = format();
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let mut take = Recording::new(root.into(), fixture.clone(), Container::Wav, false)?;
        let left = vec![71; 2048];
        let right = vec![39; 3072];
        take.append(&fixture, &left)?;
        take.pause(true)?;
        take.append(&fixture, &[255; 16])?;
        take.pause(false)?;
        take.append(&fixture, &left)?;
        take.gap = Some(Instant::now() - Duration::from_millis(12));
        take.append(&fixture, &right)?;
        take.stop()?;

        let takes = library(root)?;
        let saved = &takes[0];
        assert_eq!(saved.markers.len(), 3);
        assert!(saved.markers[2].label.starts_with("Connection gap"));
        let gap_offset = saved.markers[2].frame as usize * fixture.frame_bytes();
        let mut pcm = Vec::new();
        samples(root, saved, |block| {
            pcm.extend_from_slice(block);
            Ok(())
        })?;
        assert_eq!(gap_offset, left.len() * 2);
        assert_eq!(
            &pcm[..gap_offset],
            [left.as_slice(), left.as_slice()].concat()
        );
        assert!(
            pcm[gap_offset..pcm.len() - right.len()]
                .iter()
                .all(|byte| *byte == 0)
        );
        assert!(pcm.ends_with(&right));

        let right_frames = (right.len() / fixture.frame_bytes()) as u64;
        trim(
            root,
            saved,
            saved.frames - right_frames,
            saved.frames,
            false,
        )?;
        let takes = library(root)?;
        let result = takes
            .iter()
            .find(|candidate| candidate.id != saved.id)
            .unwrap();
        let mut trimmed = Vec::new();
        samples(root, result, |block| {
            trimmed.extend_from_slice(block);
            Ok(())
        })?;
        assert_eq!(trimmed, right);
        assert_eq!(waveform(root, result)?.len(), 256);
        assert!(saved.path(root).exists());

        rename_marker(root, &saved.id, 0, "  Intro note  ".into())?;
        assert_eq!(get(root, &saved.id)?.markers[0].label, "Intro note");
        assert!(rename_marker(root, &saved.id, 99, "Missing".into()).is_err());
        Ok(())
    }

    #[test]
    fn recovery_stops_at_the_last_durable_checkpoint() -> Result<()> {
        let fixture = format();
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        let mut part = Part::open(
            root,
            "Crash fixture".into(),
            fixture,
            Container::Flac,
            false,
        )?;
        let durable = [32; 4096];
        part.append(root, &durable)?;
        part.commit(root)?;
        part.append(root, &[55; 16])?;
        drop(part);
        recover(root)?;
        let takes = library(root)?;
        let mut decoded = Vec::new();
        samples(root, &takes[0], |block| {
            decoded.extend_from_slice(block);
            Ok(())
        })?;
        assert_eq!(decoded, durable);
        assert_eq!(takes[0].markers[0].label, "Recovered checkpoint");
        Ok(())
    }

    #[test]
    fn reference_files_preserve_integer_samples() -> Result<()> {
        let fixture = format();
        let pcm: Vec<u8> = (0..45009i32)
            .flat_map(|index| {
                let amplitude = if index < 4000 {
                    0
                } else {
                    (index * 1559 % 32000 - 16000) as i16
                };
                [amplitude.to_le_bytes(), (-amplitude).to_le_bytes()].concat()
            })
            .collect();
        let frames = (pcm.len() / fixture.frame_bytes()) as u64;
        let mut wav = Vec::new();
        let mut flac = Vec::new();
        containers::write_wav(
            &mut wav,
            pcm.as_slice(),
            &fixture,
            frames,
            &[Marker {
                frame: 16000,
                label: "Reference marker".into(),
            }],
        )?;
        containers::write_flac(&mut flac, pcm.as_slice(), &fixture, frames)?;
        let mut output = Vec::new();
        containers::read_flac(flac.as_slice(), &fixture, frames, |block| {
            output.extend_from_slice(block);
            Ok(())
        })?;
        assert_eq!(output, pcm);
        if let Some(path) = std::env::var_os("VOXTETHER_FIXTURES") {
            let dir = PathBuf::from(path);
            fs::create_dir_all(&dir)?;
            fs::write(dir.join("reference-s16le.pcm"), pcm)?;
            fs::write(dir.join("reference.wav"), wav)?;
            fs::write(dir.join("reference.flac"), flac)?;
        }
        Ok(())
    }
}
