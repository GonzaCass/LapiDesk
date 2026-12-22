import { ClipboardPaste, Keyboard, Maximize, MessageSquare, MonitorPlay, MonitorX, Pencil, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Feedback, toast } from "../kit/feedback";
import { Button, Card, Field, Input, Modal } from "../kit/ui";

type Recent = { code: string; label: string; custom: boolean };
type Ask = { title: string; label: string; ok: string; initial: string; onOk: (text: string) => void };
const COMBOS: [string, number[]][] = [["Win", [0x5b]], ["Win + R", [0x5b, 0x52]], ["Win + Tab", [0x5b, 0x09]], ["Alt + Tab", [0x12, 0x09]], ["Shift + Tab", [0x10, 0x09]]];
const fmt = (c: string) => (c.length === 9 ? `${c.slice(0, 3)} ${c.slice(3, 6)} ${c.slice(6)}` : c);
const loadRecent = (): Recent[] => { try { return JSON.parse(localStorage.getItem("lapidesk_recent") || "[]"); } catch { return []; } };
function viewerId() {
  let id = localStorage.getItem("lapidesk_web_id");
  if (!id) { id = "web-" + Math.random().toString(36).slice(2, 10) + Date.now().toString(36); localStorage.setItem("lapidesk_web_id", id); }
  return id;
}
/** El QR y el enlace traen #id=…&p=…; se borran de la barra de direcciones apenas se leen. */
const link = (() => {
  const p = new URLSearchParams(location.hash.replace(/^#/, ""));
  const found = { id: p.get("id") ?? "", pass: p.get("p") ?? "" };
  if (found.id && found.pass) history.replaceState(null, "", location.pathname);
  return found;
})();
const KEYS: Record<string, number> = { Backspace: 0x08, Tab: 0x09, Enter: 0x0d, Shift: 0x10, Control: 0x11, Alt: 0x12, Escape: 0x1b, " ": 0x20, PageUp: 0x21, PageDown: 0x22, End: 0x23, Home: 0x24, ArrowLeft: 0x25, ArrowUp: 0x26, ArrowRight: 0x27, ArrowDown: 0x28, Insert: 0x2d, Delete: 0x2e, Meta: 0x5b };
for (let i = 1; i <= 12; i++) KEYS["F" + i] = 0x6f + i;

export function RelayApp() {
  const [code, setCode] = useState(link.id);
  const [pass, setPass] = useState(link.pass);
  const [message, setMessage] = useState("");
  const [host, setHost] = useState<string | null>(null);
  const [monitors, setMonitors] = useState(0);
  const [recent, setRecent] = useState(loadRecent);
  const [ask, setAsk] = useState<Ask | null>(null);
  const ws = useRef<WebSocket | null>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const keyboard = useRef<HTMLInputElement>(null);
  const passRef = useRef<HTMLInputElement>(null);
  const send = (o: object) => { if (ws.current?.readyState === WebSocket.OPEN) ws.current.send(JSON.stringify(o)); };
  const saveRecent = (list: Recent[]) => { const next = list.slice(0, 10); localStorage.setItem("lapidesk_recent", JSON.stringify(next)); setRecent(next); };

  const connect = () => {
    const clean = code.replace(/[^0-9a-zA-Z]/g, "");
    if (clean.length < 4) return setMessage("Escribí un ID válido.");
    if (!pass.trim()) return setMessage("Escribí la contraseña.");
    setMessage("Conectando…");
    ws.current?.close();
    const socket = new WebSocket(`${location.protocol === "https:" ? "wss:" : "ws:"}//${location.host}/ws`);
    ws.current = socket;
    socket.binaryType = "arraybuffer";
    let connected = false;
    socket.onopen = () => socket.send(JSON.stringify({ type: "auth", code: clean, password: pass.trim(), viewer_id: viewerId() }));
    socket.onmessage = async ev => {
      if (ws.current !== socket) return;
      if (typeof ev.data !== "string") {
        // Cuadro: [1u8, ancho u16, alto u16, x u16, y u16, jpeg]
        const el = canvas.current, view = new DataView(ev.data);
        if (!el || view.byteLength < 9 || view.getUint8(0) !== 1) return;
        const w = view.getUint16(1), h = view.getUint16(3);
        if (el.width !== w || el.height !== h) { el.width = w; el.height = h; }
        try { const bmp = await createImageBitmap(new Blob([ev.data.slice(9)], { type: "image/jpeg" })); el.getContext("2d")!.drawImage(bmp, view.getUint16(5), view.getUint16(7)); bmp.close(); } catch { /* cuadro dañado */ }
        return;
      }
      const m = JSON.parse(ev.data);
      if (m.type === "waiting_approval") setMessage(`Esperando que acepten en ${m.host_name || "el equipo remoto"}. Avisale a la otra persona.`);
      else if (m.type === "secure_desktop") toast(m.active ? "Windows pide permiso en el equipo remoto. Lo tienen que aceptar ahí." : "Ya se ve de nuevo la pantalla remota.");
      else if (m.type === "connected") {
        connected = true;
        const list = loadRecent(), prev = list.find(r => r.code === clean);
        saveRecent([{ code: clean, label: prev?.custom ? prev.label : m.host_name || prev?.label || fmt(clean), custom: !!prev?.custom }, ...list.filter(r => r.code !== clean)]);
        setMessage(""); setMonitors(0); setHost(m.host_name || "Equipo remoto");
        requestAnimationFrame(() => { const el = canvas.current; if (el) { el.width = m.width || 1920; el.height = m.height || 1080; el.focus(); } });
      } else if (m.type === "error") { setMessage(m.message || "No se pudo conectar."); disconnect(); }
      else if (m.type === "monitors") setMonitors(m.monitors?.length ?? 0);
      else if (m.type === "clipboard") { navigator.clipboard?.writeText(m.text).catch(() => {}); toast("Llegó texto copiado en el equipo remoto."); }
      else if (m.type === "chat") toast(`${m.sender || "Remoto"}: ${m.text}`);
    };
    socket.onclose = () => { if (ws.current !== socket) return; ws.current = null; setHost(null); if (connected) toast("La sesión terminó."); else setMessage(t => (t === "Conectando…" ? "No se pudo conectar con el servidor." : t)); };
  };
  const disconnect = () => { const s = ws.current; ws.current = null; s?.close(); setHost(null); };
  useEffect(() => { if (link.id && link.pass) connect(); }, []);

  const active = host !== null;
  useEffect(() => {
    if (!active) return;
    const el = canvas.current!;
    const off = new AbortController();
    const signal = off.signal;
    const move = (e: PointerEvent) => { const r = el.getBoundingClientRect(), c = (v: number) => Math.max(0, Math.min(1, v)); send({ type: "mouse_move", x: c((e.clientX - r.left) / r.width), y: c((e.clientY - r.top) / r.height) }); };
    const button = (e: PointerEvent, pressed: boolean) => send({ type: "mouse_btn", button: e.button === 2 ? "right" : e.button === 1 ? "middle" : "left", pressed });
    el.addEventListener("pointermove", move, { signal });
    el.addEventListener("pointerdown", e => { el.focus(); move(e); button(e, true); }, { signal });
    el.addEventListener("pointerup", e => button(e, false), { signal });
    el.addEventListener("contextmenu", e => e.preventDefault(), { signal });
    el.addEventListener("wheel", e => { e.preventDefault(); send({ type: "mouse_wheel", dx: Math.round(-e.deltaX), dy: Math.round(-e.deltaY) }); }, { signal, passive: false });
    const key = (pressed: boolean) => (e: KeyboardEvent) => {
      if (document.querySelector("dialog[open]")) return;
      const proxy = e.target === keyboard.current && !e.ctrlKey && !e.altKey;
      // En el teclado del celular el texto entra por el evento input; las teclas especiales, por acá.
      if (proxy && (e.key.length === 1 || !KEYS[e.key])) return;
      const vk = KEYS[e.key] || (e.key.length === 1 && (e.ctrlKey || e.altKey) ? e.key.toUpperCase().charCodeAt(0) : 0);
      if (vk) { e.preventDefault(); send({ type: "key", vk, pressed }); }
      else if (pressed && e.key.length === 1 && !e.metaKey) { e.preventDefault(); send({ type: "text", text: e.key }); }
    };
    window.addEventListener("keydown", key(true), { signal });
    window.addEventListener("keyup", key(false), { signal });
    return () => off.abort();
  }, [active]);

  const icon = (label: string, Icon: typeof X, onClick: () => void) => <Button size="icon" variant="ghost" className="size-10" aria-label={label} title={label} onClick={onClick}><Icon /></Button>;
  return (
    <>
      {!active ? (
        <div className="grid h-full place-items-center overflow-y-auto p-4">
          <div className="grid w-full max-w-sm gap-4">
            <div className="text-center"><h1 className="text-2xl font-semibold">LapiDesk</h1><p className="mt-1 text-[13.5px] text-muted">Controlá otra PC desde el navegador.</p></div>
            <Card>
              <form className="grid gap-3.5" onSubmit={e => { e.preventDefault(); connect(); }}>
                <Field label="ID del equipo"><Input className="h-12 font-mono text-[17px] text-fg" inputMode="numeric" autoComplete="off" placeholder="286 646 858" value={code} onChange={e => setCode(e.target.value)} /></Field>
                <Field label="Contraseña"><Input ref={passRef} type="password" className="h-12 font-mono text-[17px] text-fg" value={pass} onChange={e => setPass(e.target.value)} /></Field>
                <Button type="submit" variant="primary" size="lg" icon={<MonitorPlay />}>Conectar</Button>
                {message && <p role="status" className="text-center text-[13px] text-warn">{message}</p>}
              </form>
            </Card>
            {recent.length > 0 && <Card title="Recientes"><ul className="divide-y">{recent.map(r => <li key={r.code} className="flex items-center gap-1 py-1.5"><button type="button" className="min-w-0 flex-1 text-left" onClick={() => { setCode(fmt(r.code)); passRef.current?.focus(); }}><div className="truncate text-[14px] font-medium">{r.label}</div><div className="font-mono text-[12px] text-subtle">{fmt(r.code)}</div></button>{icon(`Cambiar nombre de ${r.label}`, Pencil, () => setAsk({ title: "Cambiar nombre", label: `Equipo ${fmt(r.code)}`, ok: "Guardar", initial: r.label, onOk: t => t.trim() && saveRecent(loadRecent().map(x => (x.code === r.code ? { ...x, label: t.trim(), custom: true } : x))) }))}{icon(`Quitar ${r.label}`, X, () => saveRecent(loadRecent().filter(x => x.code !== r.code)))}</li>)}</ul></Card>}
          </div>
        </div>
      ) : (
        <div className="flex h-full flex-col">
          <div className="flex shrink-0 items-center gap-2 border-b bg-rail px-2 py-1.5">
            <div className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto">
            <span className="mx-1.5 flex shrink-0 items-center gap-2 text-[13px] font-medium"><i className="size-2 rounded-full bg-ok" />{host}</span>
            {monitors > 1 && [...Array(monitors).keys(), null].map(i => <Button key={String(i)} size="sm" onClick={() => send({ type: "select_monitor", index: i })}>{i === null ? "Todas" : `Pantalla ${i + 1}`}</Button>)}
            {COMBOS.map(([label, vks]) => <Button key={label} size="sm" variant="ghost" onClick={() => send({ type: "key_combo", vks })}>{label}</Button>)}
            <div className="ml-auto flex shrink-0 items-center">{icon("Teclado", Keyboard, () => keyboard.current?.focus())}{icon("Pegar texto", ClipboardPaste, () => setAsk({ title: "Pegar texto", label: "Texto para el equipo remoto", ok: "Enviar", initial: "", onOk: text => { if (text) { send({ type: "clipboard", text }); toast("Texto enviado. Ya lo podés pegar allá."); } } }))}{icon("Chat", MessageSquare, () => setAsk({ title: "Mensaje", label: "Para la otra persona", ok: "Enviar", initial: "", onOk: t => { if (t.trim()) { send({ type: "chat", text: t.trim() }); toast("Mensaje enviado."); } } }))}{icon("Pantalla completa", Maximize, () => { (document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen()).catch(() => {}); })}</div>
            </div>
            <Button size="sm" variant="danger" className="shrink-0" aria-label="Desconectar" title="Desconectar" icon={<MonitorX />} onClick={disconnect}><span className="max-sm:hidden">Desconectar</span></Button>
          </div>
          <div className="relative grid min-h-0 flex-1 touch-none place-items-center overflow-hidden bg-black"><canvas ref={canvas} tabIndex={0} className="absolute inset-0 m-auto max-h-full max-w-full outline-none" /></div>
          <input ref={keyboard} aria-label="Teclado" autoComplete="off" autoCapitalize="off" className="fixed top-0 -left-[999px] opacity-0" onInput={e => { const el = e.currentTarget; if (el.value) { send({ type: "text", text: el.value }); el.value = ""; } }} />
        </div>
      )}
      <Modal open={!!ask} onClose={() => setAsk(null)} title={ask?.title}>
        <form className="grid gap-3.5" onSubmit={e => { e.preventDefault(); const a = ask!; const text = String(new FormData(e.currentTarget).get("t") ?? ""); setAsk(null); a.onOk(text); }}><Field label={ask?.label ?? ""}><Input name="t" autoFocus autoComplete="off" className="h-11 text-[16px] text-fg" defaultValue={ask?.initial} /></Field><Button type="submit" variant="primary" size="lg">{ask?.ok}</Button></form>
      </Modal>
      <Feedback />
    </>
  );
}
