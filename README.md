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

| Connection | On the computer | On the phone |
| --- | --- | --- |
| Wi-Fi | Open **Connection → Wi-Fi**. | Join the same network, tap **Scan PC QR code**, and scan the code on the computer. |
| USB debugging | Install Android SDK Platform-Tools, make `adb` available on your PATH, and choose **USB**. | Connect one phone by data cable, authorize debugging for this computer, choose **USB**, and tap **Start hosting**. |
| Manual | Choose the discovered phone or open **Pair manually**. Enter the phone’s code and click **Connect**. | Tap **Pair manually** for Wi-Fi. For USB tethering, enable tethering, select **USB**, and tap **Start hosting**. |

Approve the first connection on the phone. Choose the virtual output in VoxTether and the corresponding microphone in your call or recording app.

> [!NOTE]
> QR codes refresh every two minutes. If your network blocks discovery, use manual pairing. On compatible Macs, **Set up USB accessory** is another option.
>
> **Settings → Desktop → Close to tray** keeps VoxTether running when you close the window. Turn it off to quit on close.

| Desktop | What VoxTether uses | What to select in other apps |
| --- | --- | --- |
| Windows | WASAPI playback to signed VB-CABLE. **Set up virtual microphone** opens the official installer instructions. VB-CABLE is a separate donationware download. | **CABLE Output (VB-Audio Virtual Cable)** |
| macOS | Core Audio playback to BlackHole. Follow the official BlackHole 2ch installer instructions from VoxTether. Tethering depends on CDC-NCM or Android Open Accessory support. | **BlackHole 2ch** |
| Linux | A PipeWire/PulseAudio-compatible loopback sink and remapped source created for the active stream. | **VoxTether_Microphone** |

Choose **Bars**, **Dots**, or **Ribbon** in Settings on each device. Both views show the phone input before desktop processing or mute. Each mark represents the peak of about 30 ms of audio. The ends taper for readability.

Global shortcuts default to **F8** for mute, **F9** for push-to-talk, and **F10** for a recording marker. Change them in Settings. macOS requires Input Monitoring for shortcuts. Wayland requires a compositor with the Global Shortcuts portal and may show its own binding prompt. Secure desktops, protected applications, and some games may intercept shortcuts.

## How it works

![An Android phone sending a microphone signal to a laptop](android/app/src/main/res/drawable-nodpi/connection_guide.png)

### Connecting the devices

1. **Discovery.** On Wi-Fi, the phone announces itself using mDNS. You can also enter its address manually. USB tethering carries the same traffic over a cable.
2. **Pairing.** A QR scan sends the phone’s pairing code in an AES-GCM encrypted UDP packet to the desktop. With USB debugging, the authorized ADB shell reads the code and forwards a temporary local port. The code lets the desktop verify the phone’s certificate and prove it has the single-use secret. Approving the desktop gives it a credential you can revoke in Settings.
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

**Live audio.** The desktop buffers incoming samples to smooth out network timing changes. It resamples when the output device runs at a different rate or its clock drifts. The phone and desktop share the visualization style while connected. The phone estimates network delay to keep the two displays in step.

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

### Noise cancellation

On desktop, open **Settings → Noise cancellation** and turn on **Reduce background noise**. Start at 60% and lower the strength if soft consonants sound dull. All three built-in options run locally on the CPU.

| Engine | Best for | Added delay |
| --- | --- | --- |
| DeepFilterNet3 | Speech in noisy rooms | 30 ms |
| RNNoise | Voice calls on slower computers | 10 ms |
| Spectral | Steady background noise | 20 ms |

AI requires 48 kHz mono or stereo. Audio passes through while the model loads. Other formats, model errors and sustained CPU overload switch to spectral filtering. Check the active engine in Settings.

> [!NOTE]
> Filtering can change speech. Leave **Record processed output** off to keep the original microphone signal in recordings.

For RTX acceleration on Windows, turn off VoxTether filtering and use [NVIDIA Broadcast](https://www.nvidia.com/en-us/geforce/guides/broadcast-app-setup-guide/) with **CABLE Output** as its input. Enable Noise Removal and choose the Broadcast microphone in your call app. This runs separately and does not affect VoxTether recordings.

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
- QR scanning uses [ZXing Android Embedded](https://github.com/journeyapps/zxing-android-embedded).
- Desktop icons by [Lucide](https://lucide.dev/).
- Typography by Instrument, using Instrument Sans and Instrument Serif.

## License

| Component | License |
| --- | --- |
| VoxTether | [GPL-3.0-only](LICENSE) |
| DeepFilterNet3 and deep-filter-rt | [MIT](desktop/ui/LICENSE-DeepFilterNet.txt) · [Model attribution](desktop/ui/NOTICE-DeepFilterNet.txt) |
| RNNoise via nnnoiseless | [BSD license](desktop/ui/LICENSE-RNNoise.txt) |
| Spectral noise suppressor | Also available under [MIT](desktop/LICENSE-NOISE) |
| Lucide icons | [ISC and Feather MIT notices](desktop/ui/LICENSE-lucide.txt) |
| Instrument Sans and Instrument Serif | [SIL Open Font License](shared/OFL.txt) |
| [libusb](https://github.com/libusb/libusb) on macOS | LGPL-2.1-or-later, loaded as a separate shared library |

> [!NOTE]
> Use the upstream driver installers on Windows and macOS. For macOS distribution, include the libusb notices and corresponding source for the bundled version, then sign and notarize the app.
