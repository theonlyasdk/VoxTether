use crate::protocol::{Format, Sample};
use anyhow::{Result, ensure};
use std::io::{Read, Write};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Marker {
    pub frame: u64,
    pub label: String,
}

pub fn write_wav(
    mut output: impl Write,
    mut pcm: impl Read,
    format: &Format,
    frames: u64,
    markers: &[Marker],
) -> Result<()> {
    let len = u32::try_from(frames * format.frame_bytes() as u64)?;
    let mut metadata = Vec::new();
    let float = format.sample == Sample::F32;
    let bits = (format.sample.bytes() * 8) as u16;
    metadata.extend(b"fmt ");
    metadata.extend(40u32.to_le_bytes());
    metadata.extend(0xfffeu16.to_le_bytes());
    metadata.extend(format.channels.to_le_bytes());
    metadata.extend(format.rate.to_le_bytes());
    metadata.extend((format.rate * format.frame_bytes() as u32).to_le_bytes());
    metadata.extend((format.frame_bytes() as u16).to_le_bytes());
    metadata.extend(bits.to_le_bytes());
    metadata.extend(22u16.to_le_bytes());
    metadata.extend(bits.to_le_bytes());
    metadata.extend(0u32.to_le_bytes());
    metadata.extend([
        if float { 3 } else { 1 },
        0,
        0,
        0,
        0,
        0,
        16,
        0,
        128,
        0,
        0,
        170,
        0,
        56,
        155,
        113,
    ]);
    if float {
        metadata.extend(b"fact");
        metadata.extend(4u32.to_le_bytes());
        metadata.extend((frames as u32).to_le_bytes());
    }
    let mut cues = Vec::new();
    if !markers.is_empty() {
        cues.extend(b"cue ");
        cues.extend((4 + markers.len() as u32 * 24).to_le_bytes());
        cues.extend((markers.len() as u32).to_le_bytes());
        let mut labels = b"adtl".to_vec();
        for (index, marker) in markers.iter().enumerate() {
            let index = index as u32 + 1;
            let offset = marker.frame.min(frames.saturating_sub(1)) as u32;
            cues.extend(index.to_le_bytes());
            cues.extend(offset.to_le_bytes());
            cues.extend(b"data");
            cues.extend([0; 8]);
            cues.extend(offset.to_le_bytes());
            let label = marker.label.as_bytes();
            let length = 5 + label.len();
            labels.extend(b"labl");
            labels.extend((length as u32).to_le_bytes());
            labels.extend(index.to_le_bytes());
            labels.extend(label);
            labels.push(0);
            if length % 2 != 0 {
                labels.push(0);
            }
        }
        cues.extend(b"LIST");
        cues.extend((labels.len() as u32).to_le_bytes());
        cues.extend(labels);
    }
    let riff_size = u32::try_from(
        12 + metadata.len() as u64 + len as u64 + (len % 2) as u64 + cues.len() as u64,
    )?;
    output.write_all(b"RIFF")?;
    output.write_all(&riff_size.to_le_bytes())?;
    output.write_all(b"WAVE")?;
    output.write_all(&metadata)?;
    output.write_all(b"data")?;
    output.write_all(&len.to_le_bytes())?;
    ensure!(
        std::io::copy(&mut pcm.by_ref().take(len as u64), &mut output)? == len as u64,
        "Incomplete take"
    );
    if len % 2 != 0 {
        output.write_all(&[0])?;
    }
    output.write_all(&cues)?;
    Ok(())
}

const BLOCK: usize = 4096;

fn crc_tables() -> &'static ([u16; 256], [u16; 256]) {
    use std::sync::OnceLock;
    static TABLES: OnceLock<([u16; 256], [u16; 256])> = OnceLock::new();
    TABLES.get_or_init(|| {
        let build = |poly: u16, top: u16, high: bool, mask: u16| {
            let mut table = [0u16; 256];
            for (index, entry) in table.iter_mut().enumerate() {
                let mut value = if high {
                    (index as u16) << 8
                } else {
                    index as u16
                };
                for _ in 0..8 {
                    value = if value & top != 0 {
                        (value << 1) ^ poly
                    } else {
                        value << 1
                    };
                }
                *entry = value & mask;
            }
            table
        };
        (
            build(0x07, 0x80, false, 0xff),
            build(0x8005, 0x8000, true, 0xffff),
        )
    })
}

fn crc(data: &[u8], mut value: u16, _poly: u16, top: u16, mask: u16) -> u16 {
    let (low, high) = crc_tables();
    if top == 0x80 {
        value &= mask;
        for &byte in data {
            value = low[((value as u8) ^ byte) as usize];
        }
    } else {
        for &byte in data {
            value = (value << 8) ^ high[((value >> 8) as u8 ^ byte) as usize];
        }
    }
    value & mask
}

fn flac_number(value: u64, output: &mut Vec<u8>) {
    if value < 128 {
        output.push(value as u8);
        return;
    }
    let width = if value < (1 << 11) {
        2
    } else if value < (1 << 16) {
        3
    } else if value < (1 << 21) {
        4
    } else if value < (1 << 26) {
        5
    } else {
        6
    };
    output.push((0xffu8 << (8 - width)) | ((value >> (6 * (width - 1))) as u8));
    for index in (0..width - 1).rev() {
        output.push(0x80 | ((value >> (6 * index)) as u8 & 0x3f));
    }
}

/// FLAC fixed-block frames with constant or verbatim subframes. These preserve all integer samples.
pub fn write_flac(
    mut output: impl Write,
    mut pcm: impl Read,
    format: &Format,
    frames: u64,
) -> Result<()> {
    ensure!(
        format.sample != Sample::F32,
        "Floating-point audio requires WAV"
    );
    ensure!(frames < (1 << 36), "Take is too long for FLAC");
    let bytes = format.sample.bytes();
    let frame_bytes = format.frame_bytes();
    let bits = bytes * 8;
    output.write_all(b"fLaC\x80\x00\x00\x22")?;
    output.write_all(&(BLOCK as u16).to_be_bytes())?;
    output.write_all(&(BLOCK as u16).to_be_bytes())?;
    output.write_all(&[0; 6])?;
    let streaminfo = ((format.rate as u64) << 44)
        | (((format.channels - 1) as u64) << 41)
        | (((bits - 1) as u64) << 36)
        | frames;
    output.write_all(&streaminfo.to_be_bytes())?;
    output.write_all(&[0; 16])?;

    let mut scratch = vec![0; BLOCK * frame_bytes];
    let mut frame = Vec::with_capacity(scratch.len() + 40);
    let mut remaining = frames;
    let mut number = 0;
    while remaining > 0 {
        let count = remaining.min(BLOCK as u64) as usize;
        let input = &mut scratch[..count * frame_bytes];
        pcm.read_exact(input)?;
        frame.clear();
        frame.extend([0xff, 0xf8, 0x70, ((format.channels - 1) << 4) as u8]);
        flac_number(number, &mut frame);
        frame.extend((count as u16 - 1).to_be_bytes());
        frame.push(crc(&frame, 0, 0x07, 0x80, 0xff) as u8);
        for channel in 0..format.channels as usize {
            let start = channel * bytes;
            let first = &input[start..start + bytes];
            let samples = input
                .chunks_exact(frame_bytes)
                .map(|chunk| &chunk[start..start + bytes]);
            let constant = samples.clone().all(|sample| sample == first);
            frame.push(if constant { 0 } else { 2 });
            if constant {
                frame.extend(first.iter().rev());
            } else {
                for sample in samples {
                    frame.extend(sample.iter().rev());
                }
            }
        }
        frame.extend(crc(&frame, 0, 0x8005, 0x8000, 0xffff).to_be_bytes());
        output.write_all(&frame)?;
        number += 1;
        remaining -= count as u64;
    }
    Ok(())
}

/// Decode this application's FLAC subset, validating both frame checksums.
pub fn read_flac(
    mut input: impl Read,
    format: &Format,
    frames: u64,
    mut block: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let mut header = [0; 42];
    input.read_exact(&mut header)?;
    ensure!(
        &header[..8] == b"fLaC\x80\x00\x00\x22",
        "This FLAC was not created by VoxTether"
    );
    let bytes = format.sample.bytes();
    let frame_bytes = format.frame_bytes();
    let mut encoded = Vec::new();
    let mut decoded = vec![0; BLOCK * frame_bytes];
    let mut remaining = frames;
    while remaining > 0 {
        encoded.resize(4, 0);
        input.read_exact(&mut encoded)?;
        ensure!(
            encoded[..4] == [0xff, 0xf8, 0x70, ((format.channels - 1) << 4) as u8],
            "Invalid FLAC frame"
        );
        let mut first = [0];
        input.read_exact(&mut first)?;
        let width = (first[0].leading_ones() as usize).max(1);
        ensure!(width != 1 || first[0] < 0x80, "Invalid FLAC frame number");
        ensure!(width <= 6, "Invalid FLAC frame number");
        encoded.push(first[0]);
        encoded.resize(4 + width + 3, 0);
        input.read_exact(&mut encoded[5..])?;
        let header_end = encoded.len() - 1;
        ensure!(
            crc(&encoded[..header_end], 0, 0x07, 0x80, 0xff) == encoded[header_end] as u16,
            "Invalid FLAC header checksum"
        );
        let count =
            u16::from_be_bytes(encoded[header_end - 2..header_end].try_into()?) as usize + 1;
        ensure!(
            count <= BLOCK && count as u64 <= remaining,
            "Invalid FLAC block length"
        );
        for channel in 0..format.channels as usize {
            let mut subframe = [0];
            input.read_exact(&mut subframe)?;
            ensure!(matches!(subframe[0], 0 | 2), "Unsupported FLAC subframe");
            encoded.push(subframe[0]);
            let start = encoded.len();
            let constant = subframe[0] == 0;
            encoded.resize(start + bytes * if constant { 1 } else { count }, 0);
            input.read_exact(&mut encoded[start..])?;
            for index in 0..count {
                let src = start + if constant { 0 } else { index * bytes };
                let dst = index * frame_bytes + channel * bytes;
                for offset in 0..bytes {
                    decoded[dst + offset] = encoded[src + bytes - 1 - offset];
                }
            }
        }
        let mut checksum = [0; 2];
        input.read_exact(&mut checksum)?;
        ensure!(
            crc(&encoded, 0, 0x8005, 0x8000, 0xffff) == u16::from_be_bytes(checksum),
            "Invalid FLAC frame checksum"
        );
        block(&decoded[..count * frame_bytes])?;
        remaining -= count as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flac_preserves_integer_pcm() -> Result<()> {
        for sample in [Sample::S16, Sample::S24, Sample::S32] {
            let format = Format {
                rate: 48000,
                channels: 2,
                sample,
                source: "fixture".into(),
                raw: true,
                route: "fixture".into(),
                profile: "Maximum".into(),
                mono_playout: false,
                device_rate: None,
                device_channels: None,
                device_encoding: None,
                effects: String::new(),
            };
            let frames = 8221;
            let pcm: Vec<u8> = (0..frames as usize * format.frame_bytes())
                .map(|i| {
                    if i < 4096 * format.frame_bytes() {
                        0
                    } else {
                        (i * 29) as u8
                    }
                })
                .collect();
            let mut encoded = Vec::new();
            write_flac(&mut encoded, pcm.as_slice(), &format, frames)?;
            let mut decoded = Vec::new();
            read_flac(encoded.as_slice(), &format, frames, |block| {
                decoded.extend_from_slice(block);
                Ok(())
            })?;
            assert_eq!(pcm, decoded);
        }
        Ok(())
    }
}
