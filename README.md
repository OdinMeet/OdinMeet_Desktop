# OdinMeet Desktop (Linux — Tauri v2 + Rust)

Lightweight native Linux desktop client for **OdinMeet**, built with **Tauri v2 (Rust)** and powered directly by the existing [`OdinMeet_Frontend_Web`](https://github.com/OdinMeet/OdinMeet_Frontend_Web) UI and [`OdinMeet-Backend`](https://github.com/OdinMeet/OdinMeet-Backend) production API.

## Features
- **100% Web Feature Parity**: Built directly from `OdinMeet/OdinMeet_Frontend_Web` (`main`) in CI — every chat, meeting, calendar, GIF, attachment preview, media sync, quality/caption, and scheduling feature stays automatically in sync.
- **Native Rust Desktop Shell (Tauri v2)**:
  - Lightweight `.deb` binary using system `WebKitGTK 4.1` and `GStreamer`.
  - **System Tray** with quick navigation (`Open OdinMeet`, `Chats`, `Meetings`, `Calendar`, `Quit OdinMeet`).
  - **Close-to-Tray** so incoming calls stay reachable (automatically falls back to normal close if no tray daemon is running).
  - **Single-instance** window focus.
  - **`odinmeet://` deep link** support (e.g., `odinmeet://join/CODE`).
  - **Native desktop notifications** and external browser link opening.
- **Same Backend As-Is**: Connects directly to `https://odinmeet-api.sauritlab.xyz` and `wss://odinmeet-zhitytki.livekit.cloud` (overridable via GitHub Actions repo variables `VITE_API_BASE` / `VITE_LIVEKIT_URL`).

## Installing the `.deb` Package
Download `OdinMeet-Linux-deb` from the **Actions** tab (or **Releases** when tagged), unzip it, and install:

```bash
sudo apt install ./OdinMeet_*.deb
```

Launch **OdinMeet** from your application menu or run `odinmeet-desktop` in a terminal.

## Building Releases Automatically
- Every push to `main` builds the `.deb` package and uploads it as a GitHub Actions artifact.
- Pushing a version tag creates a GitHub Release with the `.deb` attached:
  ```bash
  git tag v1.0.0
  git push origin v1.0.0
  ```

## Local Development
```bash
# Link or clone OdinMeet_Frontend_Web as ./frontend
ln -s ../OdinMeet_Frontend_Web ./frontend
npm --prefix frontend run build

npm install
npm run build:deb
```
https://github.com/OdinMeet/OdinMeet_Desktop/releases/download/v1.0.0/OdinMeet_1.0.0_amd64.deb