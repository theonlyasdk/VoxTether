# VoxTether

VoxTether streams an Android microphone over a local network or USB to a desktop virtual microphone. The desktop can also record the original PCM stream to WAV or FLAC with pause, markers, recovery, playback, and trim.

## Build and run

### Android

1. Open `android/` in Android Studio and install Android SDK 37.
2. Select a device running Android 10 or later and click **Run**.

> [!NOTE]
> To build a debug APK from the `android/` directory, run `./gradlew :app:assembleDebug`. On Windows, run `.\gradlew.bat :app:assembleDebug`.

### Desktop

Install Rust, Node.js 24 or later, and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your system.

> [!NOTE]
> **macOS** needs `libusb` for packaging.
>
> **Linux** needs PipeWire with PulseAudio compatibility, `pactl`, and `pacat`.

```sh
cd desktop
node prepare-ui.mjs
cargo run --locked
```

> [!NOTE]
> Run `cargo test --locked` to test the desktop app. With the Tauri CLI installed, use `cargo tauri build` to package it. For a Windows debug installer, use `cargo tauri build --debug --bundles nsis`.

## Connect and choose the microphone

1. Open the phone app, choose Wi-Fi or USB, and tap **Start hosting**. Use the same local network for Wi-Fi. For USB, connect a data cable and enable Android USB tethering. On macOS, use the desktop’s **Set up USB accessory** action with compatible phones when native tethering is unavailable.
2. On the computer, choose the discovered phone or enter its address. Enter the phone’s pairing code, tap **Connect**, and approve the request on the phone. Keep hosting enabled for automatic reconnect.
3. Choose the virtual output in VoxTether and the corresponding microphone in your call or recording app.

| Desktop | What VoxTether uses | What to select in other apps |
| --- | --- | --- |
| Windows | WASAPI playback to signed VB-CABLE. **Set up virtual microphone** opens the official installer instructions. VB-CABLE is a separate donationware download. | **CABLE Output (VB-Audio Virtual Cable)** |
| macOS | Core Audio playback to BlackHole. Follow the official BlackHole 2ch installer instructions from VoxTether. Tethering depends on CDC-NCM or Android Open Accessory support. | **BlackHole 2ch** |
| Linux | A PipeWire/PulseAudio-compatible loopback sink and remapped source created for the active stream. | **VoxTether_Microphone** |

Global shortcuts default to **F8** for mute, **F9** for push-to-talk, and **F10** for a recording marker. Change them in Settings. macOS requires Input Monitoring for shortcuts. Wayland requires a compositor with the Global Shortcuts portal and may show its own binding prompt. Secure desktops, protected applications, and some games may intercept shortcuts.

## How it works

![An Android phone sending a microphone signal to a laptop](android/app/src/main/res/drawable-nodpi/connection_guide.png)

### Connecting the devices

1. **Discovery.** On Wi-Fi, the phone announces itself using mDNS. You can also enter its address manually. USB tethering carries the same traffic over a cable.
2. **Pairing.** The code lets the desktop verify the phone’s certificate and prove it has the single-use secret. Approving the desktop gives it a credential you can revoke in Settings.
3. **Streaming.** The phone sends uncompressed audio samples (PCM) over TLS 1.3 on TCP port `41873`. On compatible Macs, USB accessory mode carries the encrypted stream over USB bulk endpoints.

### Where the audio goes

```mermaid
flowchart TD
    A[Android microphone] -->|Encrypted PCM| B[Desktop receiver]
    B -->|Original audio| C[Local recording]
    B --> D[Gain, gate and noise suppression]
    D -->|Processed audio| C
    D --> E[Virtual microphone]
    E --> F[Call or recording app]
```

**Live audio.** The desktop buffers incoming samples to smooth out network timing changes. It resamples when the output device runs at a different rate or its clock drifts. Optional noise suppression adds 20 ms of processing delay.

**Recording.** Choose the original signal or the processed output. An original recording can capture your voice while the virtual microphone is muted. WAV supports integer and floating-point audio. FLAC supports integer audio. Markers are saved in a separate JSON file.

**Recovery.** The recorder saves a checkpoint about once a second. After an interruption it can recover the last saved checkpoint. It marks gaps with silence and starts a new file if the sample layout changes.

<details>
<summary>Protocol details for developers</summary>

Each version 1 frame begins with a one-byte type and a big-endian 32-bit payload length.

| Frame | Payload |
| --- | --- |
| Control | JSON for authentication, format negotiation, heartbeat and desktop status |
| Audio | Big-endian 64-bit sample position and 64-bit phone timestamp, followed by little-endian PCM |

The apps show the stream format and, when available, the hardware format Android reports. Android may expose an entire microphone array as one input.

</details>

### App data

| Platform | Folder |
| --- | --- |
| Windows | `%LOCALAPPDATA%\ASDK\VoxTether` |
| macOS | `~/Library/Application Support/ASDK/VoxTether` |
| Linux | `$XDG_DATA_HOME/ASDK/VoxTether`, defaulting to `~/.local/share/ASDK/VoxTether` |

Recordings are under `Recordings`. Export writes to the location you choose. VoxTether uses the platform’s login registration when you enable start at login. Android stores its identity and preferences in private app storage.

See [verification results](docs/verification.md) for the tested hardware, measurements, and outstanding release checks. Driver information is available from [VB-Audio](https://vb-audio.com/Cable/), [BlackHole](https://github.com/ExistentialAudio/BlackHole), and [PipeWire](https://docs.pipewire.org/devel/page_module_loopback.html).

## Credits

- Created by [theonlyasdk](https://github.com/theonlyasdk).
- Desktop icons by [Lucide](https://lucide.dev/).
- Typography by Instrument, using Instrument Sans and Instrument Serif.

## License

| Component | License |
| --- | --- |
| VoxTether | [GPL-3.0-only](LICENSE) |
| Spectral noise suppressor | Also available under [MIT](desktop/LICENSE-NOISE) |
| Lucide icons | [ISC and Feather MIT notices](desktop/ui/LICENSE-lucide.txt) |
| Instrument Sans and Instrument Serif | [SIL Open Font License](shared/OFL.txt) |
| [libusb](https://github.com/libusb/libusb) on macOS | LGPL-2.1-or-later, loaded as a separate shared library |

> [!NOTE]
> Use the upstream driver installers on Windows and macOS. For macOS distribution, include the libusb notices and corresponding source for the bundled version, then sign and notarize the app.
