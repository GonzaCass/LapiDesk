import { ChevronDown, FolderUp, Keyboard, Maximize, MessageSquare, Mic, MicOff, MousePointerBan, MonitorX, Volume2, VolumeX, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { getState, QUALITIES, qualityOf, send, setTileHandler, type SessionTab } from "./api";
import { cn } from "./kit/lib";
import { Button, Loading, Tabs, Tag } from "./kit/ui";
import { keyToVk } from "./keys";
import { Chat } from "./shared";

const SHORTCUTS: [string, number[]][] = [["Ejecutar (Win + R)", [91, 82]], ["Explorador (Win + E)", [91, 69]], ["Escritorio (Win + D)", [91, 68]], ["Vista de tareas (Win + Tab)", [91, 9]], ["Cambiar de ventana (Alt + Tab)", [18, 9]], ["Administrador de tareas", [17, 16, 27]], ["Inicio (tecla Win)", [91]], ["Bloquear (Win + L)", [91, 76]]];
const lastThumb = new Map<string, number>();
let canvasEl: HTMLCanvasElement | null = null;
let hasFrame = false;

/** Guarda una miniatura del escritorio remoto para la lista de recientes. */
export function captureThumb(force = false) {
  const state = getState();
  const tab = state?.tabs.find(t => t.id === state.active_tab_id);
  if (!hasFrame || !canvasEl || canvasEl.width < 16 || canvasEl.height < 16 || tab?.status !== "connected" || tab.secure_desktop) return;
  const now = Date.now();
  if (!force && now - (lastThumb.get(tab.remote_code) ?? 0) < 15000) return;
  lastThumb.set(tab.remote_code, now);
  const small = document.createElement("canvas");
  small.width = 320; small.height = 180;
  small.getContext("2d")!.drawImage(canvasEl, 0, 0, 320, 180);
  const jpeg = small.toDataURL("image/jpeg", 0.72).split(",")[1];
  if (jpeg && jpeg.length > 200) send({ cmd: "save_peer_thumbnail", code: tab.remote_code, jpeg_b64: jpeg });
}

/** El lienzo vive fuera del ciclo de React: recibe los cuadros y reenvía mouse y teclado. */
function useRemoteScreen(tabId: number) {
  const ref = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const canvas = ref.current!;
    const ctx = canvas.getContext("2d")!;
    canvasEl = canvas; hasFrame = false;
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    canvas.focus();
    let alive = true;
    // Cuadro: [1u8, pestaña u32, ancho u16, alto u16, x u16, y u16, jpeg]
    setTileHandler(async data => {
      const view = new DataView(data);
      if (view.byteLength <= 13 || view.getUint8(0) !== 1 || view.getUint32(1) !== tabId || getState()?.active_tab_id !== tabId) return;
      const w = view.getUint16(5), h = view.getUint16(7);
      if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h; }
      try {
        const bmp = await createImageBitmap(new Blob([data.slice(13)], { type: "image/jpeg" }));
        if (alive) ctx.drawImage(bmp, view.getUint16(9), view.getUint16(11));
        bmp.close();
        if (!alive) return;
        if (!hasFrame) { hasFrame = true; setTimeout(() => captureThumb(true), 1800); } else captureThumb();
      } catch { /* cuadro dañado: el próximo lo reemplaza */ }
    });
    const off = new AbortController();
    const on = <K extends keyof HTMLElementEventMap>(type: K, fn: (ev: HTMLElementEventMap[K]) => void) => canvas.addEventListener(type, fn, { signal: off.signal, passive: false });
    const move = (ev: MouseEvent) => {
      const r = canvas.getBoundingClientRect();
      const clamp = (v: number) => Math.max(0, Math.min(1, v));
      send({ cmd: "viewer_mouse_move", tab_id: tabId, x: clamp((ev.clientX - r.left) / Math.max(1, r.width)), y: clamp((ev.clientY - r.top) / Math.max(1, r.height)) });
    };
    const button = (ev: MouseEvent, pressed: boolean) => { send({ cmd: "viewer_mouse_btn", tab_id: tabId, button: ["left", "middle", "right"][ev.button] ?? "left", pressed }); ev.preventDefault(); };
    let last = 0;
    on("mousemove", ev => { if (performance.now() - last >= 12) { last = performance.now(); move(ev); } });
    on("mousedown", ev => { canvas.focus(); move(ev); button(ev, true); });
    on("mouseup", ev => button(ev, false));
    on("contextmenu", ev => ev.preventDefault());
    on("wheel", ev => { send({ cmd: "viewer_mouse_wheel", tab_id: tabId, dx: Math.round(-ev.deltaX), dy: Math.round(-ev.deltaY) }); ev.preventDefault(); });
    const key = (pressed: boolean) => (ev: KeyboardEvent) => {
      const el = document.activeElement as HTMLElement | null;
      if (el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.isContentEditable)) return;
      if (document.querySelector("dialog[open]")) return;
      ev.preventDefault();
      if (ev.key.length === 1 && !ev.ctrlKey && !ev.altKey && !ev.metaKey) { if (pressed) send({ cmd: "viewer_text", tab_id: tabId, text: ev.key }); return; }
      const vk = keyToVk(ev);
      if (vk) send({ cmd: "viewer_key", tab_id: tabId, vk, pressed });
    };
    window.addEventListener("keydown", key(true), { signal: off.signal });
    window.addEventListener("keyup", key(false), { signal: off.signal });
    return () => { alive = false; off.abort(); canvasEl = null; setTileHandler(() => {}); };
  }, [tabId]);
  return ref;
}

const PILL: Record<SessionTab["status"], [string, "ok" | "warn" | "bad"]> = { connected: ["", "ok"], waiting_approval: ["Esperando aprobación", "warn"], reconnecting: ["Reconectando", "warn"], connecting: ["Conectando", "warn"], error: ["Error", "bad"], disconnected: ["Finalizada", "bad"] };
function overlay(tab: SessionTab): [string, string] {
  switch (tab.status) {
    case "waiting_approval": return [`Esperando que acepten en ${tab.status_detail || "el equipo remoto"}`, "Avisale a la otra persona que acepte la conexión en su pantalla."];
    case "reconnecting": return ["Reconectando", tab.status_detail];
    case "error": return ["No se pudo conectar", tab.status_detail];
    case "disconnected": return ["La sesión terminó", ""];
    default: return ["Conectando", `Equipo ${tab.remote_code_fmt}`];
  }
}

export function Viewer({ tab }: { tab: SessionTab }) {
  const canvas = useRemoteScreen(tab.id);
  const [chat, setChat] = useState(false);
  const [menu, setMenu] = useState(false);
  const cmd = (name: string, extra: object = {}) => { send({ cmd: name, tab_id: tab.id, ...extra }); canvas.current?.focus(); };
  const close = () => { captureThumb(true); send({ cmd: "close_tab", tab_id: tab.id }); };
  useEffect(() => { if (chat && tab.chat_unread > 0) send({ cmd: "viewer_clear_chat_unread", tab_id: tab.id }); }, [chat, tab.chat_unread, tab.id]);
  useEffect(() => { if (!menu) return; const hide = () => setMenu(false); document.addEventListener("click", hide); return () => document.removeEventListener("click", hide); }, [menu]);
  const [label, tone] = PILL[tab.status];
  const [title, detail] = overlay(tab);
  const toggle = (on: boolean, text: string, icon: React.ReactNode, action: () => void) => <Button size="icon" variant="ghost" aria-pressed={on} aria-label={text} title={text} className={cn(on && "bg-primary/20 text-fg")} onClick={action}>{icon}</Button>;
  return (
    <section className="flex min-h-0 flex-1 flex-col">
      <div className="flex flex-wrap items-center gap-2 border-b bg-rail px-3 py-2">
        <Tag tone={tone}>{label || tab.title}</Tag>
        <span className="text-[12px] text-muted tabular-nums">{tab.fps} FPS, {tab.ping_ms} ms</span>
        {tab.secure_desktop && <Tag tone="warn">Permiso de Windows abierto</Tag>}
        {tab.toast && <span className="truncate text-[12.5px] text-accent">{tab.toast}</span>}
        <div className="ml-auto flex flex-wrap items-center gap-1.5">
          <Tabs value={qualityOf(tab)} onChange={mode => cmd("viewer_set_quality", { mode })} options={QUALITIES} />
          {tab.monitors && tab.monitors.length > 1 && <Tabs value={String(tab.active_monitor)} onChange={v => cmd("viewer_select_monitor", { index: v === "null" ? null : Number(v) })} options={[...tab.monitors.map((_, i) => ({ value: String(i), label: `Pantalla ${i + 1}` })), { value: "null", label: "Todas" }]} />}
          {toggle(tab.view_only, tab.view_only ? "Solo mirar: activado" : "Solo mirar", <MousePointerBan />, () => cmd("viewer_toggle_view_only"))}
          {toggle(tab.system_audio, tab.system_audio ? "Sonido remoto: activado" : "Escuchar el sonido remoto", tab.system_audio ? <Volume2 /> : <VolumeX />, () => cmd("viewer_toggle_audio"))}
          {toggle(tab.mic_enabled, tab.mic_enabled ? "Micrófono: activado" : "Activar micrófono", tab.mic_enabled ? <Mic /> : <MicOff />, () => cmd("viewer_toggle_mic"))}
          {toggle(tab.capture_os_keys, tab.capture_os_keys ? "Las teclas de Windows van al equipo remoto" : "Las teclas de Windows quedan en tu PC", <Keyboard />, () => cmd("viewer_toggle_os_keys"))}
          <div className="relative">
            <Button size="sm" aria-expanded={menu} onClick={e => { e.stopPropagation(); setMenu(!menu); }}>Atajos <ChevronDown /></Button>
            {menu && <div className="absolute top-full right-0 z-30 mt-1.5 grid w-64 rounded-xl border border-line-strong bg-raised p-1.5 shadow-xl">{SHORTCUTS.map(([text, vks]) => <button key={text} type="button" className="rounded-md px-2.5 py-1.5 text-left text-[13px] hover:bg-hover" onClick={() => cmd("viewer_key_combo", { vks })}>{text}</button>)}<button type="button" className="mt-1 rounded-md border-t px-2.5 py-1.5 text-left text-[13px] text-bad hover:bg-hover" onClick={() => cmd("viewer_send_cad")}>Ctrl + Alt + Supr</button></div>}
          </div>
          {toggle(chat, tab.chat_unread ? `Chat (${tab.chat_unread} sin leer)` : "Chat", <span className="relative"><MessageSquare />{tab.chat_unread > 0 && <i className="absolute -top-1 -right-1 size-2 rounded-full bg-primary" />}</span>, () => setChat(!chat))}
          <Button size="icon" variant="ghost" aria-label="Enviar archivos" title="Enviar archivos" onClick={() => cmd("viewer_pick_files")}><FolderUp /></Button>
          <Button size="icon" variant="ghost" aria-label="Pantalla completa" title="Pantalla completa" onClick={() => cmd("toggle_fullscreen")}><Maximize /></Button>
          <Button size="sm" variant="danger" icon={<MonitorX />} onClick={close}>Desconectar</Button>
        </div>
      </div>
      <div className="flex min-h-0 flex-1">
        <div className="relative grid min-w-0 flex-1 place-items-center overflow-hidden bg-black">
          <canvas ref={canvas} tabIndex={0} className="canvas-fit outline-none" />
          {(tab.status !== "connected" || tab.secure_desktop) && (
            <div className="absolute inset-0 grid place-items-center bg-black/70 p-6"><div className="max-w-md animate-enter rounded-2xl border border-line-strong bg-surface p-6 text-center">
              {tab.status === "connected" ? <><h2 className="text-lg font-semibold">Windows pide permiso en el equipo remoto</h2><p className="mt-2 text-[13.5px] text-muted">Esperá a que la otra persona elija Sí o No. Para manejar esos avisos desde acá, instalá el acceso permanente en ese equipo.</p></>
                : <>{["connecting", "waiting_approval", "reconnecting"].includes(tab.status) && <Loading>{""}</Loading>}<h2 className="text-lg font-semibold">{title}</h2><p className="mt-1.5 text-[13.5px] break-words text-muted">{detail}</p><Button className="mt-4" onClick={close}>Cerrar pestaña</Button></>}
            </div></div>
          )}
        </div>
        {chat && <aside className="flex w-80 shrink-0 flex-col border-l bg-surface p-3.5"><div className="flex items-center justify-between"><h3 className="font-semibold">Chat</h3><Button size="icon" variant="ghost" aria-label="Cerrar chat" onClick={() => { setChat(false); canvas.current?.focus(); }}><X /></Button></div><Chat className="flex-1" messages={tab.chat} onSend={text => send({ cmd: "viewer_send_chat", tab_id: tab.id, text })} /></aside>}
      </div>
    </section>
  );
}
