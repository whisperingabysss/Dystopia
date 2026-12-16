<p align="center">
  <img src="assets/dystopia.svg" width="112" height="112" alt="Dystopia Icon" />
</p>

<h1 align="center">Dystopia</h1>

> **Note:** Dystopia is a **vibecoded** project — designed and built iteratively with AI in Rust.

A fast, dark-glass lossless & multi-format music player written in **Rust** for **Linux**, **Windows**, and **Android** — pairing an Apple Music-inspired blurred album-art aesthetic with Spotify-style click-to-seek synced `.lrc` lyrics, OS media controls (MPRIS2 / Quickshell / Windows SMTC), and a real-time 10-band parametric equalizer.

## Features

- **Lossless & Multi-Quality Audio Engine (`Symphonia` + `Rodio`)**: Native playback for **FLAC** (16-bit / 24-bit Hi-Res), **MP3** (128 / 192 / 320 kbps CBR & VBR), **OGG Vorbis**, **AAC / M4A**, and **WAV** with live bitrate/sample-rate quality pills and instant binary-search seeking even on FLAC files without seektables.
- **OS Media Controls & Top-Bar Integration**: Native **MPRIS2** on Linux (works out of the box with Quickshell, Waybar, Hyprlock, `playerctl`, and media keys with live album art) and **Windows SMTC** (volume flyout & lock screen controls).
- **Synced `.lrc` Lyrics**: Smooth spring auto-scroll, glowing active line, animated instrumental breaks, and **click/tap any lyric line** to jump straight to that moment in the song.
- **Real-Time 10-Band Parametric Equalizer**: Stereo biquad filters (`32 Hz` – `16 kHz`), preamp control, transparent soft-limiter, and 6 presets (`Flat`, `Rock / Metal`, `Bass Boost`, `Shoegaze / Air`, `Vocal Focus`, `Late Night`).
- **Dark-Glass × Dynamic Album Art UI**: Antialiased rounded album covers on every song, Gaussian-blurred ambient backdrop, dynamic accent blending, and audio-reactive equalizer bars.
- **Favorites, Custom Playlists & Multi-Folder Library**: Like songs (`F`), create & manage playlists, add multiple music folders (native folder picker on Linux & Windows, manual/quick folders on Android), and live background rescanning.
- **Cross-Platform**:
  - **Linux**: Native Wayland/X11 binary with automatic Matugen/Quickshell color integration.
  - **Windows**: Native Win32/WASAPI executable (`Dystopia-windows-x86_64.exe`, zero console window).
  - **Android**: Native Rust + Oboe APK (`Dystopia-android-arm64.apk`) with responsive portrait/mobile UI.

## Download

Grab the latest prebuilt binaries for **Linux**, **Windows**, and **Android** from the [Releases](https://github.com/whisperingabysss/Dystopia/releases) page.

## Keyboard Shortcuts (Desktop)

| Key | Action |
| --- | --- |
| `Space` | Play / Pause |
| `Left` / `Right` | Seek ±5s |
| `Shift + Left/Right` or `P` / `N` | Previous / Next track |
| `Up` / `Down` | Volume up / down |
| `L` | Toggle Immersive Lyrics Focus Mode |
| `E` | Toggle 10-Band Equalizer |
| `F` | Favorite / Unfavorite current track |
| `S` | Toggle Shuffle |
| `R` | Cycle Repeat (Off / All / One) |

## Building from Source

```bash
# Linux / Windows
cargo build --release --bin dystopia
```

For Android (`arm64-v8a`), install `cargo-ndk` and the Android NDK, build `libdystopia.so` into `android/app/src/main/jniLibs/arm64-v8a`, and run `gradle assembleRelease` inside `android/`.
