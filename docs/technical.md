# VoxTether Technical Documentation

## Connecting the devices

```mermaid
sequenceDiagram
    participant Phone as Android Phone
    participant Desktop as Desktop App

    Note over Phone,Desktop: Discovery
    Phone->>Desktop: Announce via mDNS (Wi-Fi / USB tethering) or manual IP

    Note over Phone,Desktop: Pairing
    alt QR code (Wi-Fi)
        Phone->>Desktop: Pairing code in AES-GCM encrypted UDP packet
    else USB debugging
        Desktop->>Phone: Read code and forward temporary port via ADB
    end
    Desktop->>Phone: Verify certificate & single-use secret
    Phone-->>Desktop: User approves & issues revocable credential

    Note over Phone,Desktop: Streaming
    Phone->>Desktop: Uncompressed PCM audio over TLS 1.3 (TCP 41873 / USB bulk on macOS)
```

## Protocol details

Each version 1 frame begins with a one-byte type and a big-endian 32-bit payload length.

| Frame | Payload |
| --- | --- |
| Control | JSON for authentication, format negotiation, heartbeat and desktop status |
| Audio | Big-endian 64-bit sample position and 64-bit phone timestamp, followed by little-endian PCM |

The apps show the stream format and, when available, the hardware format Android reports. Android may expose an entire microphone array as one input.

## Noise cancellation

On desktop, open **Settings → Noise cancellation** and turn on **Reduce background noise**. Start at 60% and lower the strength if soft consonants sound dull. All three built-in options run locally on the CPU.

| Engine | Best for | Added delay |
| --- | --- | --- |
| DeepFilterNet3 | Speech in noisy rooms | 30 ms |
| RNNoise | Voice calls on slower computers | 10 ms |
| Spectral | Steady background noise | 20 ms |

The AI models only work with 48 kHz mono or stereo audio, and audio passes through unprocessed while the model loads. If the format isn't supported, the model runs into an error, or your CPU gets overloaded, VoxTether automatically falls back to spectral filtering—you can check which engine is active in Settings.

Filtering can change how your voice sounds, so leave **Record processed output** off if you want to keep the original microphone signal in recordings.

For RTX acceleration on Windows, turn off VoxTether filtering and use [NVIDIA Broadcast](https://www.nvidia.com/en-us/geforce/guides/broadcast-app-setup-guide/) with **CABLE Output** as its input. Enable Noise Removal and choose the Broadcast microphone in your call app. This runs separately and does not affect VoxTether recordings.

## App data

| Platform | Folder |
| --- | --- |
| Windows | `%LOCALAPPDATA%\ASDK\VoxTether` |
| macOS | `~/Library/Application Support/ASDK/VoxTether` |
| Linux | `$XDG_DATA_HOME/ASDK/VoxTether`, defaulting to `~/.local/share/ASDK/VoxTether` |

- Recordings are saved inside the `Recordings` subfolder, and exports go to whichever location you choose.
- Enabling start at login registers VoxTether with your platform’s login items.
- On Android, device identity and preferences are stored in private app storage.
