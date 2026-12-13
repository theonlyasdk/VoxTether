use super::Endpoint;
use crate::protocol::Format;
use anyhow::{Context, Result, bail, ensure};
use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::RPC_E_CHANGED_MODE,
        Media::Audio::*,
        System::Com::{
            CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
            CoUninitialize, STGM_READ,
            StructuredStorage::{PropVariantClear, PropVariantToStringAlloc},
        },
    },
    core::{GUID, HSTRING},
};

const FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

struct Com {
    uninitialize: bool,
}
impl Com {
    fn start() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == RPC_E_CHANGED_MODE {
            return Ok(Self {
                uninitialize: false,
            });
        }
        hr.ok()?;
        Ok(Self { uninitialize: true })
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        if self.uninitialize {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    Ok(unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? })
}

fn name(device: &IMMDevice) -> Result<String> {
    unsafe {
        let properties = device.OpenPropertyStore(STGM_READ)?;
        let mut value = properties.GetValue(&PKEY_Device_FriendlyName)?;
        let text = PropVariantToStringAlloc(&value);
        PropVariantClear(&mut value)?;
        let text = text?;
        let result = text.to_string();
        CoTaskMemFree(Some(text.0.cast()));
        Ok(result?)
    }
}

fn devices(direction: EDataFlow) -> Result<Vec<Endpoint>> {
    let _com = Com::start()?;
    let list = unsafe { enumerator()?.EnumAudioEndpoints(direction, DEVICE_STATE_ACTIVE)? };
    let mut result = Vec::new();
    for index in 0..unsafe { list.GetCount()? } {
        unsafe {
            let device = list.Item(index)?;
            let title = name(&device)?;
            let id = device.GetId()?;
            let text = id.to_string();
            CoTaskMemFree(Some(id.0.cast()));
            result.push(Endpoint {
                id: text?,
                name: title,
            });
        }
    }
    Ok(result)
}

pub fn endpoints() -> Result<Vec<Endpoint>> {
    let mut outputs: Vec<_> = devices(eRender)?
        .into_iter()
        .filter(|device| {
            let name = device.name.to_ascii_lowercase();
            name.contains("vb-audio")
                || name.contains("virtual cable")
                || name.contains("virtual audio")
        })
        .collect();
    outputs.sort_by_key(|endpoint| {
        (
            !endpoint.name.starts_with("CABLE Input ("),
            endpoint.name.clone(),
        )
    });
    Ok(outputs)
}

pub fn default_capture_name() -> &'static str {
    "CABLE Output (VB-Audio Virtual Cable)"
}

pub fn setup() -> Result<()> {
    open::that("https://vb-audio.com/Cable/")
        .context("Could not open the official VB-CABLE installer page")
}

pub struct Output {
    audio: IAudioClient,
    renderer: IAudioRenderClient,
    capacity: u32,
    rate: u32,
    channels: u16,
    bits: u16,
    valid_bits: u16,
    float: bool,
    random: u64,
    _com: Com,
}

impl Output {
    pub fn open(endpoint: &Endpoint, _input: &Format) -> Result<Self> {
        let com = Com::start()?;
        unsafe {
            let device = enumerator()?.GetDevice(&HSTRING::from(&endpoint.id))?;
            let audio: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let mix = audio.GetMixFormat()?;
            let header = mix.read_unaligned();
            let mut encoding = if header.wFormatTag == 3 { FLOAT } else { PCM };
            let bits = header.wBitsPerSample;
            let mut valid_bits = bits;
            if header.wFormatTag == 0xfffe && header.cbSize >= 22 {
                let extended = mix.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned();
                encoding = extended.SubFormat;
                valid_bits = extended.Samples.wValidBitsPerSample;
            }
            let initialized = audio.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 200_000, 0, mix, None);
            CoTaskMemFree(Some(mix.cast()));
            initialized?;
            ensure!(
                encoding == PCM || (encoding == FLOAT && bits == 32),
                "Unsupported audio endpoint encoding"
            );
            ensure!(
                matches!(bits, 16 | 24 | 32) && (1..=bits).contains(&valid_bits),
                "Unsupported endpoint bit depth"
            );
            let renderer: IAudioRenderClient = audio.GetService()?;
            let capacity = audio.GetBufferSize()?;
            audio.Start()?;
            Ok(Self {
                audio,
                renderer,
                capacity,
                rate: header.nSamplesPerSec,
                channels: header.nChannels,
                bits,
                valid_bits,
                float: encoding == FLOAT,
                random: 0xe23840c9396159e9,
                _com: com,
            })
        }
    }

    pub fn format(&self) -> (u32, u16, String) {
        (
            self.rate,
            self.channels,
            format!(
                "{} Hz · {}-bit {} · {} ch",
                self.rate,
                self.valid_bits,
                if self.float { "float" } else { "PCM" },
                self.channels
            ),
        )
    }

    pub fn available(&self) -> Result<usize> {
        Ok(self
            .capacity
            .saturating_sub(unsafe { self.audio.GetCurrentPadding()? }) as usize)
    }

    fn noise(&mut self) -> f64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random >> 40) as f64 / (1u64 << 24) as f64
    }

    pub fn write(&mut self, samples: &[f32]) -> Result<()> {
        let frames = (samples.len() / self.channels as usize) as u32;
        let bytes = (self.bits / 8) as usize;
        unsafe {
            let buffer = self.renderer.GetBuffer(frames)?;
            if buffer.is_null() {
                bail!("WASAPI did not return a playback buffer");
            }
            let output = std::slice::from_raw_parts_mut(buffer, samples.len() * bytes);
            for (target, &source) in output.chunks_exact_mut(bytes).zip(samples) {
                if self.float {
                    target.copy_from_slice(&source.clamp(-1.0, 1.0).to_le_bytes());
                } else {
                    let scale = (1u64 << (self.valid_bits - 1)) as f64;
                    let scaled = source as f64 * scale;
                    let dither = if scaled.fract() == 0.0 || self.valid_bits >= 32 {
                        0.0
                    } else {
                        self.noise() - self.noise()
                    };
                    let quantized = (scaled + dither).round().clamp(-scale, scale - 1.0) as i32;
                    let bytes_i32 = (quantized << (self.bits - self.valid_bits)).to_le_bytes();
                    target.copy_from_slice(&bytes_i32[..bytes]);
                }
            }
            self.renderer.ReleaseBuffer(frames, 0)?;
        }
        Ok(())
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        let _ = unsafe { self.audio.Stop() };
    }
}

pub fn capture_rms(milliseconds: u32) -> Result<(usize, f64)> {
    let _com = Com::start().context("Initialize Windows audio")?;
    let device = devices(eCapture)
        .context("Enumerate Windows microphone endpoints")?
        .into_iter()
        .find(|device| device.name.starts_with("CABLE Output ("))
        .context("CABLE Output is missing")?;
    unsafe {
        let device = enumerator()?.GetDevice(&HSTRING::from(device.id))?;
        let audio: IAudioClient = device
            .Activate(CLSCTX_ALL, None)
            .context("Open CABLE Output audio client")?;
        let mix = audio.GetMixFormat()?;
        let header = mix.read_unaligned();
        let encoding = if header.wFormatTag == 0xfffe && header.cbSize >= 22 {
            mix.cast::<WAVEFORMATEXTENSIBLE>()
                .read_unaligned()
                .SubFormat
        } else {
            PCM
        };
        let float = header.wFormatTag == 3 || encoding == FLOAT;
        let initialized = audio.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 300_000, 0, mix, None);
        CoTaskMemFree(Some(mix.cast()));
        initialized.context("Initialize CABLE Output in shared capture mode")?;
        let capture: IAudioCaptureClient = audio.GetService()?;
        audio.Start()?;
        let stop =
            std::time::Instant::now() + std::time::Duration::from_millis(milliseconds as u64);
        let mut samples = 0;
        let mut plus_squares = 0.0f64;
        while std::time::Instant::now() < stop {
            while capture.GetNextPacketSize()? != 0 {
                let mut data = std::ptr::null_mut();
                let mut count = 0;
                let mut flags = 0;
                capture.GetBuffer(&mut data, &mut count, &mut flags, None, None)?;
                let len = count as usize * header.nChannels as usize;
                if flags & 2 == 0 && !data.is_null() {
                    let width = (header.wBitsPerSample / 8) as usize;
                    for bytes in std::slice::from_raw_parts(data, len * width).chunks_exact(width) {
                        let sample = match (float, width) {
                            (true, 4) => f32::from_le_bytes(bytes.try_into()?) as f64,
                            (_, 2) => i16::from_le_bytes(bytes.try_into()?) as f64 / 32768.0,
                            (_, 3) => {
                                i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) as f64
                                    / 2147483648.0
                            }
                            (_, 4) => i32::from_le_bytes(bytes.try_into()?) as f64 / 2147483648.0,
                            _ => 0.0,
                        };
                        if sample.is_finite() {
                            plus_squares += sample * sample;
                        }
                    }
                }
                samples += len;
                capture.ReleaseBuffer(count)?;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        audio.Stop()?;
        Ok((
            samples,
            if samples == 0 {
                0.0
            } else {
                (plus_squares / samples as f64).sqrt()
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;

    #[test]
    fn endpoints_work_on_sta_thread() {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let list = endpoints().expect("endpoints should succeed on an STA thread");
        let _ = list;
    }
}
