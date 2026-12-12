# VoxTether verification

## Speech filtering and visualization

On Windows x64, a 48 kHz stereo test with seeded white noise at 75% strength measured 95th percentile processing times of 0.754 ms for DeepFilterNet3 and 0.288 ms for RNNoise per 10 ms block. Run `cargo test --locked speech_engines -- --nocapture` from `desktop/` to repeat the benchmark.

In a separate 48 kHz mono synthetic speech sample with added hum and hiss, DeepFilterNet3 at 75% reduced pause noise by 12 dB. Signal-to-noise ratio increased from 18.45 to 20.97 dB after delay alignment. Results depend on voice and noise type.

A Redmi Note 8 streamed 48 kHz stereo over Wi-Fi while switching engines. The playback counter reported one underrun during the session. Changing to Ribbon on desktop updated Android, and selecting Dots on Android updated desktop. Exact frame alignment was not measured.

## Windows and Redmi Note 8

The Windows x64 desktop built and produced an NSIS debug installer. The Android debug APK built, installed, and ran on a Redmi Note 8 with Android API 37.

| Check | Result |
| --- | --- |
| USB transport | Passed over Android RNDIS tethering using the production TLS and PCM protocol. Desktop found the USB interface, paired with the phone, and streamed. |
| Negotiated capture | Redmi Note 8 reported **Unprocessed**, **48,000 Hz**, **16-bit signed PCM**, **2 channels**. Android reported a matching device format and empty client and device effects lists. |
| Windows audio output | VoxTether opened VB-CABLE’s WASAPI playback endpoint at **48,000 Hz**, **32-bit float**, **2 channels**. Opening its separate microphone endpoint from this session returned `E_ACCESSDENIED`. FFmpeg DirectShow also could not enumerate the capture device in this session. |
| Foreground service and screen sleep | Android reported `mWakefulness=Dozing` while capture remained active and unsilenced in the microphone foreground service. The desktop completed the take. |
| Reconnect and marked silence | Disabled USB tethering mid-take and re-enabled it. The desktop moved through **Reconnecting** to **Streaming** with the saved credential. The same take included a **Connection gap (14.04 s)** marker. |
| Live recording | The shorter take contained **2,621,760 frames** (54.62 s) with start, pause, resume, and end markers. The reconnect take contained **5,260,549 frames** (109.595 s) and five markers. FFmpeg independently opened the recorded PCM. |
| Wi-Fi | A paired test client received 48 kHz, 16-bit stereo PCM over Wi-Fi. The Android waveform and streaming format were checked on the phone. |

## Reproducible audio checks

Run `node prepare-ui.mjs` and `cargo test --locked` in `desktop/`. The Rust tests verify certificate-pin rejection and bit-exact TLS frame delivery, integer FLAC preservation, recording gaps, pause, marker placement, lossless trim, crash recovery, and spectral suppression.

Set `VOXTETHER_FIXTURES` to a scratch directory and run the tests to emit a deterministic stereo PCM fixture and VoxTether’s WAV and FLAC versions. FFmpeg 9.0.2 decoded both files to raw `pcm_s16le` on Windows. The fixture and both independent decodes had the same SHA-256.

```text
4CD33C9426DAF5E601CE1E0C57E12548CFE5B376C0EA7C764D4A1DFFE825293C
```

Example comparison from PowerShell, with the fixture directory set to an existing writable location.

```powershell
node prepare-ui.mjs
$env:VOXTETHER_FIXTURES = Join-Path (Get-Location) '../.verification/fixture'
cargo test --locked
$fixtures = $env:VOXTETHER_FIXTURES
ffmpeg -y -v error -i "$fixtures/reference.wav" -c:a pcm_s16le -f s16le "$fixtures/wav-decoded.pcm"
ffmpeg -y -v error -i "$fixtures/reference.flac" -c:a pcm_s16le -f s16le "$fixtures/flac-decoded.pcm"
Get-ChildItem $fixtures -Filter '*.pcm' | Get-FileHash -Algorithm SHA256
```

The verification CLI uses the same receiver and writer as the desktop app. Use separate scratch data so verification leaves regular paired devices and recordings in their own app data folder.

```text
voxtether --verify-receiver ADDRESS DATA_DIR SECONDS [usb]
voxtether --verify-capture
```

Meter readings measure arrival jitter, application-level link round trip, and playout queue duration. Acoustic end-to-end latency and the two-hour drift target require a longer hardware run.

## Release checks still open

- Select and record the virtual microphone in a normal Windows recording or call app. Windows denied direct microphone capture in this session and the desktop automation helper was unavailable.
- Verify desktop Wi-Fi discovery and Wi-Fi drop recovery on a LAN where the phone and computer can reach one another. Exercise shortcut presses and releases with a game focused, and verify waveform playback in the desktop UI. The lossless trim and recovery logic were exercised in Rust tests.
- Build and test macOS and Linux bundles on their target platforms. Validate BlackHole, PipeWire, Wayland, and Android Open Accessory on real hardware, including cable unplug and replug, endpoint selection, and OS prompts.
