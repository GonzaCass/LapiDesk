# Security Policy

## Architecture & Encryption

- **End-to-End Encryption (E2E):** All native LapiDesk sessions perform an ephemeral **X25519** key exchange followed by directional **ChaCha20-Poly1305** authenticated encryption. Session passwords are verified via **BLAKE3** challenge-response inside the encrypted tunnel.
- **Transport Security:** Connections to domain relays automatically use **TLS 1.3** (`rustls`) over port 443.
- **Session Password Rotation:** Temporary session passwords automatically rotate after every remote disconnect.
- **Brute-Force Protection:** The relay enforces per-IP failed attempt rate limiting.
- **Zero Telemetry:** LapiDesk collects no analytics, telemetry, or personal data.

## Reporting a Vulnerability

If you discover a security vulnerability, please open a private security advisory on GitHub (`GonzaCass/LapiDesk`) or contact the maintainer directly before public disclosure.
