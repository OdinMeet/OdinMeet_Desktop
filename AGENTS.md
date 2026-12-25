# AGENTS.md — OdinMeet Desktop Guide for AI Agents

This file gives AI coding agents the architecture, CI coupling, pinned dependency constraints, and safety rules for **`OdinMeet_Desktop`** (public repo).

---

## 1. Platform Repo Map & Coupling

| Repository | Visibility | Role |
|---|---|---|
| `OdinMeet/OdinMeet-Backend` | Private | Rust control plane & WS API (`https://odinmeet-api.sauritlab.xyz`) |
| `OdinMeet/OdinMeet_Web` | **Private** | React 19 + TypeScript + Vite 6 + TipTap + Yjs frontend (single source of truth for UI!) |
| `OdinMeet/OdinMeet_Desktop` *(this repo)* | **Public** | Tauri v2 + Rust Linux `.deb` shell wrapping `OdinMeet_Web` with native WebRTC |
| `OdinMeet/Odinmeet_Admin` | Private | Platform admin dashboard (Vercel) |

**Do NOT copy frontend source code into this repo.** `.github/workflows/build-deb.yml` checks out `OdinMeet/OdinMeet_Web` (`ref: main`) into `frontend/` using the read-only Deploy Key secret `FRONTEND_DEPLOY_KEY` (`persist-credentials: false`), runs `npm ci && npm run build`, and bundles `../frontend/dist` into the `.deb`.

All UI/feature/API changes belong in `OdinMeet_Web` (and `OdinMeet-Backend`). Keep this repo strictly focused on the Tauri v2 shell, native LiveKit media bridge, permissions/tray/deep-link plugins, CSP, and Linux packaging.

---

## 2. Key Files

- `.github/workflows/build-deb.yml` — Ubuntu 22.04 CI workflow building the `.deb` artifact (and GitHub Release on `v*` tags)
- `src-tauri/Cargo.toml` — Rust dependencies, including **pinned LiveKit crates** (see Section 3)
- `src-tauri/tauri.conf.json` — Tauri v2 config (`identifier: xyz.sauritlab.odinmeet`, `frontendDist: "../frontend/dist"`, CSP, `odinmeet://` deep links, Linux `.deb` runtime dependencies)
- `src-tauri/src/main.rs` — binary entry point
- `src-tauri/src/lib.rs` — Tauri app setup (tray icon, single-instance focus, notifications, deep links, WebKitGTK settings, IPC command registration)
- `src-tauri/src/livekit_bridge.rs` — **native Rust LiveKit WebRTC bridge** (handles camera, mic, audio output via `cpal`, screen share, participant video frames) because Linux WebKitGTK WebView does not reliably support LiveKit WebRTC or media constraints

---

## 3. Critical Constraints (Do Not Break)

1. **Pinned `livekit` crate versions (`src-tauri/Cargo.toml`):**
   Upstream `livekit` `0.15` bumps pull `livekit-protocol 0.13.0` alongside `livekit 0.14.0`'s `0.12.0`, breaking compilation. Keep all 9 exact pins synchronized unless intentionally migrating the entire LiveKit SDK together:
   - `livekit = "=0.14.0"`
   - `livekit-api = "=0.12.2"`
   - `livekit-common = "=0.2.3"`
   - `livekit-data-stream = "=0.3.3"`
   - `livekit-datatrack = "=0.4.0"`
   - `livekit-protocol = "=0.12.0"`
   - `livekit-rpc = "=0.4.3"`
   - `livekit-signaling = "=0.4.2"`
   - `livekit-token = "=0.6.2"`
2. **Clang 21 in CI:** `libwebrtc`'s hermetic `libc++` requires `clang-21` / `lld-21` (`CC=clang-21`, `CXX=clang++-21`). Do not remove the LLVM 21 step in `build-deb.yml`.
3. **Linux `.deb` runtime dependencies (`src-tauri/tauri.conf.json`):** Keep `libwebkit2gtk-4.1-0`, `gstreamer1.0-plugins-good`, `gstreamer1.0-plugins-bad`, `gstreamer1.0-libav`, and `gstreamer1.0-nice`.
4. **CSP alignment:** Keep `app.security.csp` in `src-tauri/tauri.conf.json` aligned with `OdinMeet_Web/customHttp.yml` while preserving `ipc: http://ipc.localhost` for Tauri IPC.
5. **Public repo hygiene:** This repository is **public**. Never commit private tokens, deploy keys, `.env` files, or private `OdinMeet_Web` source code.
6. **Pre-existing dirty files:** Leave any user-opened `README.md` or `.~lock.README.md#` untouched unless explicitly asked.

---

## 4. Build & Verification

CI runs on push/PR to `main`, `v*` tags, and manual dispatch:
- Checks out `OdinMeet_Desktop` and private `OdinMeet/OdinMeet_Web` `main` (`frontend/`).
- Builds frontend with `Node 22` (`npm ci && npm run build`) using `VITE_API_BASE` and `VITE_LIVEKIT_URL` (and optional `VITE_GIPHY_API_KEY`).
- Builds `npx --yes @tauri-apps/cli@^2 build --bundles deb`.
- Uploads `OdinMeet-Linux-deb` artifact from `src-tauri/target/release/bundle/deb/*.deb`.

Local note: Full native `.deb` builds require Ubuntu/Linux WebKitGTK 4.1 + GStreamer + Clang 21 dev libraries; rely on GitHub Actions (`gh run watch`) if unavailable locally.

---

## 5. Checklist Before Finishing Any Change

1. Verify `src-tauri/Cargo.toml` pins and `tauri.conf.json` CSP/depends remain intact.
2. Never stage unrelated dirty files (`README.md`, `.~lock.README.md#`).
3. Confirm no secrets or private frontend files are included in git diff (this repo is public).
4. Push changes and watch `.github/workflows/build-deb.yml` complete green.
