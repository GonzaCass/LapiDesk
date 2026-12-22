<p align="center">
  <img src="crates/lapidesk/assets/icon.png" alt="Ícono de LapiDesk" width="84" />
</p>

<h1 align="center">LapiDesk</h1>

<p align="center">
  <strong>Escritorio remoto liviano, rápido y autoalojable en Rust para Windows — con cifrado de extremo a extremo, captura por GPU, pestañas multi-sesión y Visor Web integrado.</strong>
</p>

<p align="center">
  <a href="README.md">English</a> · <strong>Español</strong>
</p>

<p align="center">
  <img src="docs/screenshot-hub.png" alt="Compartir esta PC con LapiDesk" width="820" />
</p>

<p align="center">
  <img src="docs/screenshot-connect.png" alt="Conectarse a otra PC" width="820" />
</p>

---

## Características

- **Un solo ejecutable portable para Windows (`lapidesk.exe`)**: funciona como Host y Viewer con tema oscuro y claro (React + Tailwind sobre WebView2, incluido en Windows 11), sin instaladores.
- **Captura por GPU (DXGI Desktop Duplication)**: captura acelerada por hardware con bajísimo uso de CPU, reescalado automático 4K→1080p, compresión diferencial por bloques y respaldo automático por GDI.
- **Interfaz con pestañas multi-sesión**: abrí varias PCs remotas en paralelo como pestañas de navegador (`Inicio`, sesiones activas y `+` para nuevas conexiones) sin cerrar las actuales.
- **Cifrado de extremo a extremo (E2E)**: intercambio efímero **X25519** + cifrado autenticado **ChaCha20-Poly1305** + prueba de contraseña **BLAKE3** + rotación automática de clave al desconectar.
- **Confirmación solo la primera vez y equipos de confianza**: cuando un equipo desconocido intenta controlar tu PC, te pide aprobación (*Aceptar y confiar siempre*, *Solo esta vez* o *Rechazar*); los equipos confiables y el modo servicio desatendido entran directo.
- **Indicador Online / Offline**: estado en vivo (en línea / desconectado) en tus **Conexiones recientes**, con soporte para alias personalizados.
- **QR Quick Connect y Visor Web integrado**: escaneá el código QR o abrí el enlace desde cualquier celular, tablet o navegador para controlar la PC remota sin instalar nada.
- **Copiar/Pegar bidireccional y envío de archivos en 3 zonas**:
  - Sincronización automática de **texto**, **imágenes** y **archivos** (`Ctrl+C` / `Ctrl+V` vía `CF_HDROP`).
  - Arrastrá y soltá archivos directo a **Descargas**, **Escritorio** o **Portapapeles** del equipo remoto.
- **Soporte multimonitor**: cambiá entre monitores individuales (`M1`, `M2`, `Todos`) con mapeo preciso del cursor en escritorio virtual.
- **Redirección de atajos de Windows y chat en sesión**: hook de teclado de bajo nivel para enviar `Win+R`, `Win+Tab`, `Alt+Tab`, `Win+E`, `Win+D`, `Ctrl+Shift+Esc`, además de una paleta de **Atajos** en 1 clic y chat cifrado integrado.
- **Audio del sistema y micrófono bidireccional**: audio de sistema por WASAPI Loopback y micrófono de voz opcionales (ambos desactivados por defecto) con compresión IMA-ADPCM en Rust puro.
- **Detección de ventanas UAC y Servicio Permanente opcional**: avisa al instante cuando Windows abre un cartel de permisos UAC en el equipo remoto; opcionalmente instalá `LapiDeskService` (`LocalSystem`) con clave fija para acceso desatendido tras reinicios y control directo de UAC.
- **Bandeja del sistema y actualizaciones automáticas**: queda corriendo en el System Tray y consulta GitHub Releases para actualizarse en 1 clic.

## Cómo alojar tu propio servidor Relay

El servidor relay (`lapidesk-relay`) es un único binario liviano que atiende tanto clientes nativos como el **Visor Web** (HTTP/WebSocket) en el puerto `7878`.

```bash
# Compilar el relay en Linux o Windows
cargo build --release -p lapidesk-relay

# Ejecutar en el puerto 7878 (detrás de un proxy inverso con TLS como Traefik, Caddy o Nginx)
./target/release/lapidesk-relay --bind 0.0.0.0:7878
```

La interfaz está hecha con React y Tailwind en `web/`. El resultado ya viene en `crates/lapidesk/ui` y `crates/lapidesk-relay/ui`, así que Node solo hace falta para cambiarla: `npm install` y `npm run build` dentro de `web/`, y después `cargo build`.

Luego configurá tu dominio en **LapiDesk → Ajustes → Servidor Relay** (por ejemplo `relay.tudominio.com`).

> **Nota:** Si usás un proxy TCP TLS (como Traefik con `HostSNI`), restringí ALPN a `http/1.1` para que tanto navegadores (Visor Web) como clientes nativos compartan el puerto `443` sin conflictos.

## Compilar desde el código fuente

```powershell
# Ejecutar tests de protocolo y relay
cargo test -p lapidesk-protocol -p lapidesk-relay

# Compilar cliente de Windows (release)
cargo build --release -p lapidesk

# Opcional: preconfigurar tu propio dominio de relay por defecto en tu binario personal
$env:LAPIDESK_DEFAULT_RELAY = "relay.tudominio.com"
cargo build --release -p lapidesk

# Compilar servidor relay
cargo build --release -p lapidesk-relay
```

## Estructura del workspace

- `crates/lapidesk-protocol`: framing binario, transporte TLS/SNI (`rustls`), cifrado E2E X25519 + ChaCha20-Poly1305 y mensajes de sesión.
- `crates/lapidesk-relay`: servidor relay asíncrono con Tokio, presencia online, Visor Web HTTP/WebSocket integrado y límite de intentos por IP.
- `crates/lapidesk`: aplicación de Windows (ventana `tao` + `wry` con WebView2), captura DXGI/GDI por bloques, `SendInput`, hook de teclas OS, sincronización de portapapeles/archivos, audio WASAPI, bandeja del sistema, actualizador automático y soporte de Servicio de Windows.

## Licencia

Distribuido bajo la [Licencia MIT](LICENSE).
