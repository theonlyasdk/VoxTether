# VoxTether

VoxTether streams audio from the microphone of an Android device over a local network or USB to a desktop through a virtual microphone driver (such as VB-CABLE on Windows, BlackHole on macOS, or PipeWire on Linux). It supports noise cancelling, adding chain effects to the audio, and recording to WAV or FLAC.

## How to connect?

| Connection | On Your PC | On your Phone |
| --- | --- | --- |
| Wi-Fi | Open **Connection → Wi-Fi**. | Join the same network, then tap **Scan PC QR code**, and scan the code shown on your PC.. |
| USB debugging | Install Android SDK Platform-Tools, check if `adb` is available on your PATH, and choose **USB**. | Connect your phone with data cable, authorize debugging for this computer, choose **USB**, then tap **Start hosting**. |
| Manual |  Open **Pair manually** and enter the phone’s code and click **Connect**. | Tap **Pair manually** for Wi-Fi. For USB tethering, enable tethering, select **USB**, and tap **Start hosting**. |

You will need to approve the first connection on the phone. After that, your phone should auto-connect when you open VoxTether on your PC and phone. Don't forget to choose the virtual output device in VoxTether (make sure it's VB-Cable input) and the corresponding microphone in your call or recording app (VB-Cable output)

## Virtual Device Guide

| Platform | What VoxTether uses | What to select in other apps |
| --- | --- | --- |
| Windows | WASAPI playback to signed VB-CABLE. **Set up virtual microphone** opens the official installer instructions. VB-CABLE is a separate download. | **CABLE Output (VB-Audio Virtual Cable)** |
| macOS | Core Audio playback to BlackHole. Follow the official BlackHole 2ch installer instructions from VoxTether. Tethering depends on CDC-NCM or Android Open Accessory support. | **BlackHole 2ch** |
| Linux | A PipeWire/PulseAudio-compatible loopback sink and remapped source created for the active stream. | **VoxTether_Microphone** |

## How it works

```mermaid
flowchart TD
    A[Android microphone] -->|Encrypted PCM| B[Desktop receiver]
    B -->|Original audio| C[Local recording]
    B --> D[Gain, gate and noise suppression]
    D -->|Processed audio| C
    D --> E[Virtual microphone]
    E --> F[Call or recording app]
```

For connection details, wire protocol, noise cancellation engine spec, etc. read the [technical documentation](docs/technical.md).

## Building and running

### Android

1. Open `android/` in Android Studio with Android SDK 37 installed.
2. Select a device running Android 10 or later and click **Run**.

To build a debug APK from the command line inside `android/`, run `./gradlew :app:assembleDebug` (or `.\gradlew.bat :app:assembleDebug` on Windows). (TODO: Use `android-cli`)

### Desktop

Install Rust, Node.js 24 or later, and the [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/). On macOS you also need `libusb` for packaging, and on Linux you need PipeWire with PulseAudio compatibility, `pactl`, and `pacat`.

```sh
cd desktop
node prepare-ui.mjs
cargo run --locked
```

Run `cargo test --locked` to run the test suite. With the Tauri CLI installed, use `cargo tauri build` to package the app, or `cargo tauri build --debug --bundles nsis` for a Windows debug installer.

## FAQ

1. **What are the default global shortcuts?**
   Global shortcuts default to **F8** for mute, **F9** for push-to-talk, and **F10** for a recording marker, and you can change them in Settings. macOS requires Input Monitoring for shortcuts, and Wayland requires a compositor with the Global Shortcuts portal (which may show its own binding prompt). Secure desktops, protected applications, and some games may intercept shortcuts.

2. **Why did my QR code stop working?**
   QR codes refresh every two minutes. If it expired or your network blocks device discovery, use manual pairing instead. On compatible Macs, you can also select **Set up USB accessory**.

3. **How do I keep VoxTether running in the background?**
   Turn on **Settings → Desktop → Close to tray** to keep VoxTether running when you close the window. Turn it off if you want closing the window to quit the app.

4. **Where should I get the virtual microphone drivers?**
   Use the official upstream installers on Windows and macOS. See the links below for driver information.

5. **What do I need to include when distributing the macOS build?**
   Include the `libusb` notices and corresponding source for the bundled version, then sign and notarize the app.

## Links and documentation

- [Technical documentation](docs/technical.md) — connection flow, protocol details, noise cancellation, and app data paths
- [Verification results](docs/verification.md) — tested hardware, measurements, and outstanding release checks
- [VB-Audio VB-CABLE](https://vb-audio.com/Cable/) — Windows virtual microphone driver
- [BlackHole](https://github.com/ExistentialAudio/BlackHole) — macOS virtual audio driver
- [PipeWire loopback module](https://docs.pipewire.org/devel/page_module_loopback.html) — Linux virtual audio setup

## Credits

- Created by [theonlyasdk](https://github.com/theonlyasdk).
- QR scanning uses [ZXing Android Embedded](https://github.com/journeyapps/zxing-android-embedded).
- Desktop icons by [Lucide](https://lucide.dev/).
- Typography by Instrument: Instrument Sans and Instrument Serif.

## AI Disclosure

This app has been made in assistance with AI (or what you guys call **"vibecoding"**). But that does not mean it is of low quality (it is, kind of, in some places). I have thoroughly tested it to my extent as possible on my device (though that does not mean I'm promising zero bugs or crashes, that can happen as it will be used with more devices, which I have no way of testing). You can open an issue here in this repo if you face any bugs or crashes.  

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
