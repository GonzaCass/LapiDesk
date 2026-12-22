<p align="center">
  <img src="crates/lapidesk/assets/icon.png" alt="LapiDesk Icon" width="84" />
</p>

<h1 align="center">LapiDesk</h1>

<p align="center">
  <strong>Lightweight, fast, self-hosted remote desktop in Rust for Windows — with E2E encryption, GPU capture, multi-tab sessions, and a built-in Web Viewer.</strong>
</p>

<p align="center">
  <strong>English</strong> · <a href="README.es.md">Español</a>
</p>

<p align="center">
  <img src="docs/screenshot-hub.png" alt="Sharing this PC in LapiDesk" width="820" />
</p>

<p align="center">
  <img src="docs/screenshot-connect.png" alt="Connecting to another PC" width="820" />
</p>

---

## Features

- **Single portable Windows executable (`lapidesk.exe`)**: acts as both Host and Viewer with dark and light themes (React + Tailwind on WebView2, included in Windows 11), with zero installers.
- **GPU Screen Capture (DXGI Desktop Duplication)**: low-CPU hardware capture with automatic 4K→1080p downscaling, dirty-tile delta compression, and automatic GDI fallback.
- **Multi-Tab Sessions**: open multiple remote PCs side by side in browser-style tabs (`Home`, active sessions, `+` new connection) without closing existing sessions.
- **End-to-End Encrypted**: ephemeral **X25519** key exchange + **ChaCha20-Poly1305** authenticated encryption + **BLAKE3** password proof + automatic password rotation on disconnect.
- **First-Time Connection Approval & Trusted Devices**: prompts on incoming connections from unknown viewers (*Allow & always trust*, *Allow once*, or *Reject*), skipping confirmation for trusted devices and unattended service mode.
- **Online / Offline Presence**: live green/gray status indicators next to your saved Recent Connections (with custom aliases).
- **Quick Connect QR & Built-in Web Viewer**: scan the QR code or open the link from any phone, tablet, or desktop browser to control the remote PC with no client app installed.
- **Full Bidirectional Copy-Paste & 3-Zone File Drop**:
  - Automatic sync for **text**, **images**, and **files** (`Ctrl+C` / `Ctrl+V` via `CF_HDROP`).
  - Drag & drop files directly to **Downloads**, **Desktop**, or **Clipboard** on the remote PC.
- **Multi-Monitor Support**: switch between individual monitors (`M1`, `M2`, `All`) with accurate virtual-desktop cursor mapping.
- **OS Shortcut Redirection & Integrated Session Chat**: low-level keyboard hook forwards `Win+R`, `Win+Tab`, `Alt+Tab`, `Win+E`, `Win+D`, `Ctrl+Shift+Esc`, plus a 1-click **Shortcuts** palette and encrypted in-session chat.
- **System Audio & Bidirectional Mic**: optional WASAPI loopback system audio and voice microphone (both OFF by default) using pure-Rust IMA-ADPCM.
- **UAC Detection & Optional Permanent Windows Service**: notifies the viewer immediately when a UAC Secure Desktop prompt appears; optionally install `LapiDeskService` (`LocalSystem`) with a fixed password for unattended access across reboots and UAC prompts.
- **System Tray & Automatic GitHub Updates**: runs quietly in the tray and checks GitHub Releases for updates with 1-click self-update.

## Self-Hosting the Relay Server

The relay server (`lapidesk-relay`) is a single lightweight binary that multiplexes native TLS/binary clients and the HTML5/WebSocket **Web Viewer** on port `7878`.

```bash
# Build the relay on Linux or Windows
cargo build --release -p lapidesk-relay

# Run on port 7878 (place behind a reverse proxy with TLS such as Traefik, Caddy, or Nginx)
./target/release/lapidesk-relay --bind 0.0.0.0:7878
```

The interface is built with React and Tailwind in `web/`. Its output is committed in `crates/lapidesk/ui` and `crates/lapidesk-relay/ui`, so you only need Node to change it: run `npm install` and `npm run build` inside `web/`, then `cargo build`.

Then set your relay domain in **LapiDesk → Settings → Relay Server** (e.g. `relay.yourdomain.com`).

> **Note:** If you put `lapidesk-relay` behind a TLS TCP proxy (like Traefik `HostSNI`), restrict ALPN to `http/1.1` so both Web Viewer browsers and native binary clients share port `443` seamlessly.

## Building from Source

```powershell
# Run protocol & relay tests
cargo test -p lapidesk-protocol -p lapidesk-relay

# Build Windows client (release)
cargo build --release -p lapidesk

# Optional: bake your own default relay domain into your personal binary
$env:LAPIDESK_DEFAULT_RELAY = "relay.yourdomain.com"
cargo build --release -p lapidesk

# Build relay server
cargo build --release -p lapidesk-relay
```

## Workspace Structure

- `crates/lapidesk-protocol`: binary framing, TLS/SNI transport (`rustls`), X25519 + ChaCha20-Poly1305 E2E encryption, and session messages.
- `crates/lapidesk-relay`: async Tokio relay server with online presence, built-in HTTP/WebSocket Web Viewer, and per-IP brute-force rate limiting.
- `crates/lapidesk`: Windows app (`tao` + `wry` WebView2 window), DXGI/GDI dirty-tile capture, `SendInput`, OS key hook, clipboard/file sync, WASAPI audio, system tray, auto-updater, and Windows Service support.

## License

Licensed under the [MIT License](LICENSE).
