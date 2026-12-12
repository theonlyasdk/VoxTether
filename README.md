# VoxTether

VoxTether streams an Android microphone over a local network or USB to a desktop virtual microphone. The desktop can also record the original PCM stream to WAV or FLAC with pause, markers, recovery, playback, and trim.

Created by [theonlyasdk](https://github.com/theonlyasdk). Desktop icons are bundled from [Lucide](https://lucide.dev/) under the [included license](desktop/ui/LICENSE-lucide.txt).

## Build and run

- **Android** — Open `android/` in Android Studio with the Android 37 SDK installed. Run the app on Android 10 or newer, or run `./gradlew :app:assembleDebug` from that directory. On Windows use `gradlew.bat`.
- **Desktop** — Install a current Rust toolchain, Node 24 or newer, and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/). On macOS, install libusb before packaging. On Linux, use a PipeWire session with PulseAudio compatibility and install `pactl` and `pacat`. From `desktop/`, run `node prepare-ui.mjs` and `cargo run --locked`. Run `cargo test --locked` from that directory for the automated tests. With the Tauri CLI installed, `cargo tauri build` builds a desktop bundle. The Windows installer used for local testing was built with `cargo tauri build --debug --bundles nsis`.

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

The phone advertises on Wi-Fi using mDNS and hosts a TLS 1.3 connection on TCP port 41873. USB tethering uses the same protocol on the wired interface. The macOS accessory path relays the encrypted byte stream over USB bulk endpoints. The pairing code binds the desktop to the phone’s certificate and includes a single-use secret. First pairing requires approval on the phone. Each paired desktop receives a revocable credential.

Version 1 frames contain a one-byte type and a big-endian 32-bit payload length. Control frames carry JSON for authentication, stream format, heartbeat, and desktop status. Audio frames carry big-endian 64-bit sample positions and phone timestamps followed by unchanged little-endian PCM. Both clients show the client format and Android’s reported device format when available. Android may expose named routes while keeping individual capsules inside an array under system control.

Untouched recording branches off before the desktop audio processor. The live output uses adaptive buffered playout and resamples when the output clock or format requires it. The optional gate and MIT-licensed spectral noise suppression run locally. Enabling suppression adds 20 ms before virtual-microphone playback. Floating-point takes use WAV. Integer takes also support FLAC, with markers in a JSON sidecar. Recording journals checkpoint about once a second. VoxTether recovers the last durable checkpoint, inserts marked silence for transport gaps, and starts a new part if the stream changes sample layout.

### App data

| Platform | Folder |
| --- | --- |
| Windows | `%LOCALAPPDATA%\ASDK\VoxTether` |
| macOS | `~/Library/Application Support/ASDK/VoxTether` |
| Linux | `$XDG_DATA_HOME/ASDK/VoxTether`, defaulting to `~/.local/share/ASDK/VoxTether` |

Recordings are under `Recordings`. Export writes to the location you choose. VoxTether uses the platform’s login registration when you enable start at login. Android stores its identity and preferences in private app storage.

See [verification results](docs/verification.md) for the tested hardware, measurements, and outstanding release checks. Driver information is available from [VB-Audio](https://vb-audio.com/Cable/), [BlackHole](https://github.com/ExistentialAudio/BlackHole), and [PipeWire](https://docs.pipewire.org/devel/page_module_loopback.html).

## License

VoxTether is GPL-3.0-only. The spectral suppressor is also available under [MIT](desktop/LICENSE-NOISE). Instrument Sans and Instrument Serif are bundled under the [SIL Open Font License](shared/OFL.txt). macOS builds use [libusb](https://github.com/libusb/libusb) as a separate LGPL-2.1-or-later shared library. Use the upstream driver installers for Windows and macOS. Before distributing a macOS bundle, include the libusb notices and corresponding library source for the version packaged and sign and notarize the app.
