# LapiDesk

Lightweight, fast, open-source remote desktop written in **Rust** for Windows, with end-to-end encryption (**X25519 + ChaCha20-Poly1305**), self-hostable relay + **Web Viewer** (connect from any browser or mobile device via QR code), and full bidirectional copy-paste.

## Features

- **Single portable Windows executable (`lapidesk.exe`)**: acts as both Host and Viewer in a compact hub UI (DirectX 12 via `wgpu`), with zero installers or external DLLs.
- **Quick Connect QR & Web Viewer**: scan the QR code or open the link from any phone, tablet, or desktop browser to control the remote PC with no client app installed.
- **End-to-End Encrypted**: ephemeral X25519 key exchange + ChaCha20-Poly1305 authenticated encryption + BLAKE3 password proof + automatic password rotation on disconnect.
- **Multi-Monitor Support**: switch between individual monitors (`M1`, `M2`, `Todos`) with accurate `MOUSEEVENTF_VIRTUALDESK` cursor mapping.
- **Full Copy-Paste & 3-Zone File Drop**:
  - Automatic bidirectional sync for **text**, **images**, and **files** (`Ctrl+C` / `Ctrl+V` via `CF_HDROP`).
  - Drag & drop files directly to **Downloads**, **Desktop**, or **Clipboard** on the remote PC.
- **OS Shortcut Redirection**: low-level keyboard hook forwards `Win+R`, `Win+Tab`, `Alt+Tab`, `Win+E`, `Win+D`, `Ctrl+Shift+Esc` directly to the remote PC, plus a 1-click **Shortcuts** palette.
- **System Audio & Voice Mic**: optional WASAPI Loopback system audio and bidirectional voice microphone (both OFF by default) using pure-Rust IMA-ADPCM.
- **Auto-Reconnect & Adaptive Quality (`Auto`)**: automatically reconnects if the network drops and adjusts quality/FPS to live latency.
- **Optional Permanent Windows Service (UAC)**: installable `LocalSystem` service with a fixed password for unattended access across reboots and UAC prompts.

## Building from Source

```powershell
# Run tests
cargo test -p lapidesk-protocol -p lapidesk-relay

# Build Windows client (release)
cargo build --release -p lapidesk

# Build relay server (Windows or Linux)
cargo build --release -p lapidesk-relay
```

## Workspace Structure

- `crates/lapidesk-protocol`: binary framing, TLS/SNI transport (`rustls`), X25519 + ChaCha20-Poly1305 E2E encryption, and session messages.
- `crates/lapidesk-relay`: async Tokio relay server with built-in HTTP/WebSocket Web Viewer and per-IP brute-force rate limiting.
- `crates/lapidesk`: Windows native GUI (`eframe`/`egui` + DirectX 12), multi-monitor dirty-tile capture, `SendInput`, OS key hook, clipboard/file sync, WASAPI audio, and Windows Service support.

## Code Signing

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org). See [CODE_SIGNING.md](CODE_SIGNING.md) for details.

## License

Licensed under the [MIT License](LICENSE).
