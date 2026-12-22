import { ArrowDown, ArrowUp, Copy, Eye, EyeOff, FolderOpen, Link, MessageSquare, Monitor, MonitorPlay, Pencil, Plus, RefreshCw, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { QUALITIES, qualityOf, send, type Peer, type State } from "./api";
import { confirm } from "./kit/feedback";
import { cn, plural } from "./kit/lib";
import { Button, Card, Empty, Field, Input, Modal, Progress, SettingRow, Switch, Tabs, Tag, type Tone } from "./kit/ui";

const HOST: Record<string, [string, Tone]> = { online: ["Disponible", "ok"], connecting: ["Conectando", "warn"], in_session: ["En sesión", "accent"], stopped: ["Pausado", "neutral"] };
export const hostStatus = (s: State): [string, Tone] => (s.service_running ? ["Disponible siempre", "ok"] : (HOST[s.host_status] ?? ["Sin conexión", "bad"]));

export function ShareView({ s, onChat, goSettings }: { s: State; onChat: () => void; goSettings: () => void }) {
  const [visible, setVisible] = useState(true);
  const [label, tone] = hostStatus(s);
  return (
    <>
      {s.host_status === "in_session" && <div className="flex items-center gap-3 rounded-xl border border-primary/35 bg-primary/8 px-4 py-3"><Monitor className="size-5 text-accent" /><p className="flex-1 text-[13.5px]"><strong className="font-semibold">{s.host_peer || "Otro equipo"}</strong> está conectado a esta PC.</p><Button size="sm" icon={<MessageSquare />} onClick={onChat}>Chat{s.host_chat_unread > 0 && ` (${s.host_chat_unread})`}</Button></div>}
      <Card title="Compartir esta PC" action={<Tag tone={tone}>{label}</Tag>}>
        <div className="flex flex-wrap items-center gap-6">
          <div role="img" aria-label="Código QR para conectarse desde el celular" className="size-44 shrink-0 rounded-xl bg-white p-2.5 [&_svg]:size-full" dangerouslySetInnerHTML={{ __html: s.qr_svg || "" }} />
          <div className="grid min-w-72 flex-1 gap-4">
            <div><div className="text-[12.5px] text-muted">ID de esta PC</div><div className="selectable font-display text-[32px] leading-tight font-semibold tabular-nums">{s.host_code_fmt}</div></div>
            <div><div className="text-[12.5px] text-muted">Contraseña temporal</div><div className="flex items-center gap-1.5"><span className="selectable mr-2 font-mono text-xl tabular-nums">{visible ? s.host_password : "••••••"}</span><Button size="icon" variant="ghost" aria-label={visible ? "Ocultar contraseña" : "Ver contraseña"} onClick={() => setVisible(!visible)}>{visible ? <EyeOff /> : <Eye />}</Button><Button size="icon" variant="ghost" aria-label="Generar otra contraseña" title="Generar otra contraseña" onClick={() => send({ cmd: "host_regen_pass" })}><RefreshCw /></Button></div></div>
            <div className="flex flex-wrap gap-2"><Button variant="primary" icon={<Copy />} onClick={() => send({ cmd: "copy_text", text: `ID: ${s.host_code_fmt} | Clave: ${s.host_password}`, toast: "ID y contraseña copiados" })}>Copiar ID y clave</Button><Button icon={<Link />} title={s.web_url} onClick={() => send({ cmd: "copy_text", text: s.web_url, toast: "Enlace copiado" })}>Copiar enlace web</Button></div>
            <p className="text-[12.5px] text-muted">Desde un celular, escaneá el QR. No hace falta instalar nada.</p>
          </div>
        </div>
        {s.host_error && !s.service_running && <p role="alert" className="mt-4 rounded-lg bg-bad/10 px-3 py-2 text-[13px] text-bad">{s.host_error}</p>}
      </Card>
      <Card>
        <SettingRow title="Permitir que se conecten a esta PC"><Switch label="Permitir que se conecten a esta PC" checked={s.host_running} onChange={enabled => send({ cmd: "host_toggle", enabled })} /></SettingRow>
        <SettingRow title="Compartir el portapapeles" detail="Lo que copiás en una PC se puede pegar en la otra."><Switch label="Compartir el portapapeles" checked={s.clipboard_sync} onChange={enabled => send({ cmd: "host_toggle_clipboard", enabled })} /></SettingRow>
        <SettingRow title="Acceso permanente" detail={s.service_running ? "Activo, también después de reiniciar." : s.service_installed ? "Instalado pero detenido." : "Para conectarte aunque la PC se haya reiniciado."}><Button size="sm" onClick={goSettings}>Configurar</Button></SettingRow>
      </Card>
    </>
  );
}

export function ConnectView({ s }: { s: State }) {
  const [code, setCode] = useState("");
  const [password, setPassword] = useState("");
  const [visible, setVisible] = useState(false);
  const [renaming, setRenaming] = useState<Peer | null>(null);
  const [alias, setAlias] = useState("");
  const pass = useRef<HTMLInputElement>(null);
  const use = (p: Peer) => { setCode(p.code_fmt); pass.current?.focus(); };
  return (
    <>
      <Card title="Conectarte a otra PC">
        <form className="grid items-end gap-3 md:grid-cols-[1fr_1fr_auto]" onSubmit={e => { e.preventDefault(); send({ cmd: "connect", code, password }); }}>
          <Field label="ID del otro equipo"><Input autoComplete="off" placeholder="286 646 858" className="h-11 font-mono text-[16px]" value={code} onChange={e => setCode(e.target.value)} /></Field>
          <Field label="Contraseña"><span className="relative"><Input ref={pass} type={visible ? "text" : "password"} autoComplete="off" className="h-11 pr-11 font-mono text-[16px] text-fg" value={password} onChange={e => setPassword(e.target.value)} /><Button size="icon" variant="ghost" className="absolute top-1.5 right-1.5" aria-label={visible ? "Ocultar contraseña" : "Ver contraseña"} onClick={() => setVisible(!visible)}>{visible ? <EyeOff /> : <Eye />}</Button></span></Field>
          <div className="flex gap-2"><Button type="submit" variant="primary" size="lg" icon={<MonitorPlay />}>Conectar</Button><Button size="lg" icon={<Plus />} title="Guardar el ID en la lista" disabled={!code.trim()} onClick={() => send({ cmd: "recent_save", code: code.trim(), label: "" })}>Guardar</Button></div>
        </form>
      </Card>
      <Card title="Tus equipos">
        {!s.recent_peers.length ? <Empty>Cuando te conectes a un equipo, va a quedar acá con una captura de su pantalla.</Empty> : (
          <div className="grid grid-cols-[repeat(auto-fill,minmax(230px,1fr))] gap-3">
            {s.recent_peers.map(p => (
              <article key={p.code} className="overflow-hidden rounded-xl border bg-rail">
                <button type="button" onClick={() => use(p)} aria-label={`Usar ${p.label}`} className="relative grid aspect-video w-full place-items-center bg-raised text-subtle transition hover:brightness-110">{p.has_thumb && p.thumb_url ? <img src={p.thumb_url} alt="" loading="lazy" className="size-full object-cover" /> : <Monitor className="size-8" />}<span className="absolute top-2 left-2 flex items-center gap-1.5 rounded-md bg-black/70 px-1.5 py-0.5 text-[11.5px] text-white"><i className={cn("size-1.5 rounded-full bg-white/50", p.online && "bg-[oklch(0.8_0.15_160)]")} />{p.online ? "En línea" : "Desconectado"}</span></button>
                <div className="flex items-center gap-1 p-2.5"><div className="min-w-0 flex-1"><div className="truncate text-[13.5px] font-medium">{p.label}</div><div className="font-mono text-[12px] text-subtle">{p.code_fmt}</div></div><Button size="icon" variant="ghost" aria-label={`Cambiar nombre de ${p.label}`} title="Cambiar nombre" onClick={() => { setRenaming(p); setAlias(p.label); }}><Pencil /></Button><Button size="icon" variant="ghost" aria-label={`Quitar ${p.label}`} title="Quitar de la lista" onClick={() => send({ cmd: "recent_remove", code: p.code })}><X /></Button></div>
              </article>
            ))}
          </div>
        )}
      </Card>
      <Modal open={!!renaming} onClose={() => setRenaming(null)} title="Cambiar nombre">
        <form className="grid gap-3.5" onSubmit={e => { e.preventDefault(); send({ cmd: "recent_rename", code: renaming?.code, label: alias }); setRenaming(null); }}><Field label={`Equipo ${renaming?.code_fmt}`}><Input autoFocus placeholder="PC de la oficina" value={alias} onChange={e => setAlias(e.target.value)} /></Field><Button type="submit" variant="primary">Guardar</Button></form>
      </Modal>
    </>
  );
}

export function TransfersView({ s }: { s: State }) {
  return (
    <Card title="Archivos enviados y recibidos" action={<Button size="sm" icon={<FolderOpen />} onClick={() => send({ cmd: "open_downloads" })}>Abrir Descargas</Button>}>
      {!s.transfers.length ? <Empty>Todavía no hay transferencias en esta sesión.</Empty> : s.transfers.map((t, i) => (
        <div key={i} className="border-b py-3 last:border-0"><div className="flex items-center gap-3">{t.direction === "sending" ? <ArrowUp className="size-4 text-accent" /> : <ArrowDown className="size-4 text-ok" />}<div className="min-w-0 flex-1"><div className="truncate text-[13.5px] font-medium">{t.name}</div><div className="text-[12.5px] text-muted">{t.direction === "sending" ? "Enviando" : "Recibiendo"}, {t.transferred} de {t.total}</div></div><Tag tone={t.status === "done" ? "ok" : t.status === "failed" ? "bad" : "accent"}>{t.status === "done" ? "Completo" : t.status === "failed" ? "Error" : `${Math.round(t.percent)}%`}</Tag></div>{t.status === "in_progress" && <Progress className="mt-2.5" value={t.percent} />}</div>
      ))}
    </Card>
  );
}

/** Campo que sigue al valor guardado, salvo mientras lo estás editando. */
function useSynced(value: string) {
  const [text, setText] = useState(value);
  const editing = useRef(false);
  useEffect(() => { if (!editing.current) setText(value); }, [value]);
  return { value: text, onChange: (e: { target: { value: string } }) => setText(e.target.value), onFocus: () => { editing.current = true; }, onBlur: () => { editing.current = false; } };
}

export function SettingsView({ s }: { s: State }) {
  const fixed = useSynced(s.unattended_pass || "");
  const relay = useSynced(s.relay_addr || "");
  const u = s.update;
  const uninstall = async () => { if (await confirm({ title: "Quitar el acceso permanente", ok: "Quitar", danger: true, body: "Ya no vas a poder conectarte con la clave fija después de reiniciar esta PC." })) send({ cmd: "service_uninstall" }); };
  return (
    <>
      <Card title="Conexiones">
        <SettingRow title="Calidad de la imagen" detail="Automática se adapta a tu conexión."><Tabs value={qualityOf(s)} onChange={mode => send({ cmd: "set_default_quality", mode })} options={QUALITIES} /></SettingRow>
        <SettingRow title="Preguntar la primera vez" detail="Si alguien nuevo quiere controlar esta PC, te pide permiso. Los equipos en los que confiás entran directo."><Switch label="Preguntar la primera vez" checked={s.require_approval} onChange={enabled => send({ cmd: "host_toggle_approval", enabled })} /></SettingRow>
        {s.trusted_count > 0 && <SettingRow title={plural(s.trusted_count, "equipo de confianza", "equipos de confianza")} detail="Entran sin pedir permiso."><Button size="sm" variant="dangerOutline" onClick={() => send({ cmd: "host_revoke_trusted" })}>Quitar todos</Button></SettingRow>}
        <SettingRow title="Compartir el micrófono de esta PC" detail="Está apagado hasta que lo actives."><Switch label="Compartir el micrófono de esta PC" checked={s.host_mic_enabled} onChange={enabled => send({ cmd: "host_toggle_mic", enabled })} /></SettingRow>
      </Card>
      <Card title="Acceso permanente" action={<Tag tone={s.service_running ? "ok" : s.service_installed ? "warn" : "neutral"}>{s.service_running ? "Activo" : s.service_installed ? "Detenido" : "Sin instalar"}</Tag>}>
        <p className="mb-3 text-[13px] text-muted">Se instala como servicio de Windows. Con una clave fija podés entrar después de reiniciar y responder los avisos de permisos.</p>
        <div className="flex gap-2"><Input className="font-mono" aria-label="Clave fija" placeholder="Clave fija, 4 caracteres o más" {...fixed} />{s.service_installed ? <Button variant="dangerOutline" onClick={uninstall}>Quitar</Button> : <Button variant="primary" onClick={() => send({ cmd: "service_install", password: fixed.value })}>Instalar</Button>}</div>
      </Card>
      <Card title={`LapiDesk ${s.version}`} action={<div className="flex gap-2"><Button size="sm" variant="ghost" onClick={() => send({ cmd: "open_url", url: `https://github.com/${s.github_repo}` })}>GitHub</Button><Button size="sm" busy={u.status === "checking"} onClick={() => send({ cmd: "update_check" })}>Buscar</Button>{u.status === "available" && <Button size="sm" variant="primary" onClick={() => send({ cmd: "update_install" })}>Actualizar</Button>}</div>}>
        <p className="text-[13px] text-muted">{{ available: `Está disponible la ${u.version}.`, downloading: u.message || "Descargando…", checking: "Buscando una versión nueva…", error: u.message || "No se pudo revisar." }[u.status] ?? "Tenés la última versión."}</p>
      </Card>
      <Card><details><summary className="text-[14px] font-semibold">Servidor relay propio</summary><div className="mt-3.5 flex gap-2"><Input className="font-mono" aria-label="Servidor relay" placeholder="relay.example.com" {...relay} /><Button variant="primary" onClick={() => send({ cmd: "relay_save", addr: relay.value })}>Guardar</Button><Button onClick={() => send({ cmd: "relay_reset" })}>Restaurar</Button></div><div className="mt-4 border-t pt-3"><SettingRow title="Relay en esta PC" detail="En el puerto 7878, para probar o usar dentro de tu red."><Switch label="Relay en esta PC" checked={s.local_relay_running} onChange={() => send({ cmd: "local_relay_toggle" })} /></SettingRow></div></details></Card>
    </>
  );
}
