import { ArrowDownUp, House, MonitorPlay, MonitorUp, Moon, Plus, Settings, Sun, X, type LucideIcon } from "lucide-react";
import { useEffect, useState } from "react";
import { connect, send, useAppState, type SessionTab } from "./api";
import { Feedback, toast } from "./kit/feedback";
import { cn } from "./kit/lib";
import { Button, Loading, Modal, Tag } from "./kit/ui";
import { ResizeEdges, useWindowChrome, WindowControls } from "./kit/window";
import { Chat } from "./shared";
import { captureThumb, Viewer } from "./Viewer";
import { ConnectView, hostStatus, SettingsView, ShareView, TransfersView } from "./views";

type Nav = "share" | "connect" | "transfers" | "settings";
const NAV: [Nav, string, LucideIcon][] = [["share", "Compartir", MonitorUp], ["connect", "Conectar", MonitorPlay], ["transfers", "Archivos", ArrowDownUp], ["settings", "Ajustes", Settings]];
const DOT: Record<SessionTab["status"], string> = { connected: "bg-ok", error: "bg-bad", disconnected: "bg-subtle", connecting: "bg-warn", waiting_approval: "bg-warn", reconnecting: "bg-warn" };

export function App() {
  const s = useAppState();
  const maximized = useWindowChrome();
  const [nav, setNav] = useState<Nav>("share");
  const [theme, setTheme] = useState(() => localStorage.getItem("lapidesk_theme") || "dark");
  const [chat, setChat] = useState(false);
  useEffect(connect, []);
  useEffect(() => { document.documentElement.dataset.theme = theme; localStorage.setItem("lapidesk_theme", theme); }, [theme]);
  useEffect(() => { if (s?.toast) toast(s.toast); }, [s?.toast]);
  useEffect(() => { if (chat && s?.host_chat_unread) send({ cmd: "host_clear_chat_unread" }); }, [chat, s?.host_chat_unread]);
  if (!s) return <><ResizeEdges maximized={maximized} /><div data-drag className="flex h-13 justify-end p-2"><WindowControls maximized={maximized} /></div><Loading>Iniciando LapiDesk…</Loading></>;

  const select = (id: number | null) => { captureThumb(true); send({ cmd: "select_tab", tab_id: id }); };
  const go = (next: Nav) => { setNav(next); if (s.active_tab_id !== null) select(null); };
  const active = s.tabs.find(t => t.id === s.active_tab_id);
  const badge: Partial<Record<Nav, number>> = { share: s.host_chat_unread, connect: s.recent_peers.filter(p => p.online).length, transfers: s.transfers.filter(t => t.status === "in_progress").length };
  const [status, tone] = hostStatus(s);
  const ask = (decision: string) => send({ cmd: "host_approve", decision });
  const chip = "flex h-7.5 shrink-0 items-center gap-2 rounded-md px-2.5 text-[12.5px] text-muted transition-colors hover:bg-hover hover:text-fg";
  const u = s.update;
  return (
    <>
      <ResizeEdges maximized={maximized} />
      <div className={cn("grid h-full", active ? "grid-cols-[minmax(0,1fr)]" : "grid-cols-[212px_minmax(0,1fr)]")}>
        {!active && (
          <aside className="flex min-h-0 flex-col gap-4 border-r bg-rail p-3">
            <div data-drag className="flex items-center gap-3 px-1.5 pt-1.5"><img src="/icon.png" alt="" className="size-8.5 rounded-lg" /><div><div className="font-display text-[15px] font-semibold">LapiDesk</div><div className="text-[11.5px] text-subtle">v{s.version}</div></div></div>
            <nav className="grid gap-0.5">{NAV.map(([id, label, Icon]) => <button key={id} type="button" aria-current={nav === id ? "page" : undefined} onClick={() => go(id)} className={cn("flex h-9 items-center gap-2.5 rounded-lg px-2.5 text-left text-[13.5px] text-muted transition-colors hover:bg-hover hover:text-fg", nav === id && "bg-primary/14 font-medium text-fg hover:bg-primary/18 [&_svg]:text-accent")}><Icon className="size-4" /><span className="flex-1">{label}</span>{!!badge[id] && <Tag tone={id === "connect" ? "ok" : "accent"}>{badge[id]}</Tag>}{id === "settings" && u.status === "available" && <Tag tone="accent">Nueva</Tag>}</button>)}</nav>
            <div className="mt-auto rounded-xl border bg-surface p-3"><Tag tone={tone}>{status}</Tag><div className="mt-2 font-mono text-[13px] tabular-nums">{s.host_code_fmt}</div><p className="mt-1 text-[12px] leading-snug text-subtle">{s.last_event || "Conexión cifrada de punta a punta."}</p></div>
          </aside>
        )}
        <main className="flex min-h-0 min-w-0 flex-col">
          <header data-drag className="flex h-13 shrink-0 items-center gap-2 border-b pr-2 pl-5">
            {s.tabs.length > 0 ? (
              <div className="flex min-w-0 items-center gap-1 overflow-x-auto">
                <button type="button" aria-label="Inicio" title="Inicio" className={cn(chip, !active && "bg-raised text-fg")} onClick={() => select(null)}><House className="size-4" /></button>
                {s.tabs.map(t => <span key={t.id} className={cn(chip, "pr-1", active?.id === t.id && "bg-raised text-fg")}><button type="button" className="flex items-center gap-2" onClick={() => select(t.id)}><i className={cn("size-1.5 rounded-full", DOT[t.status])} />{t.title}</button><button type="button" aria-label={`Cerrar ${t.title}`} className="grid size-5 place-items-center rounded hover:bg-hover" onClick={() => { if (active?.id === t.id) captureThumb(true); send({ cmd: "close_tab", tab_id: t.id }); }}><X className="size-3.5" /></button></span>)}
                <button type="button" aria-label="Nueva conexión" title="Nueva conexión" className={chip} onClick={() => go("connect")}><Plus className="size-4" /></button>
              </div>
            ) : <h1 className="text-[15px] font-semibold">{NAV.find(n => n[0] === nav)![1]}</h1>}
            <div className="ml-auto flex items-center gap-1"><Button size="icon" variant="ghost" aria-label={theme === "dark" ? "Usar tema claro" : "Usar tema oscuro"} title={theme === "dark" ? "Tema claro" : "Tema oscuro"} onClick={() => setTheme(theme === "dark" ? "light" : "dark")}>{theme === "dark" ? <Sun /> : <Moon />}</Button><WindowControls maximized={maximized} /></div>
          </header>
          {active ? <Viewer key={active.id} tab={active} /> : (
            <div className="min-h-0 flex-1 overflow-y-auto px-6 pt-5 pb-8"><div key={nav} className="mx-auto grid max-w-4xl animate-enter gap-4">
              {(u.status === "available" || u.status === "downloading") && <div className="flex items-center gap-3 rounded-xl border border-primary/35 bg-primary/8 px-4 py-3 text-[13px]"><p className="flex-1">{u.status === "available" ? `LapiDesk ${u.version} está disponible.` : u.message || "Descargando la actualización…"}</p>{u.status === "available" && <>{u.html_url && <Button size="sm" variant="ghost" onClick={() => send({ cmd: "open_url", url: u.html_url })}>Ver cambios</Button>}<Button size="sm" variant="primary" onClick={() => send({ cmd: "update_install" })}>Actualizar</Button></>}</div>}
              {nav === "share" && <ShareView s={s} onChat={() => setChat(true)} goSettings={() => go("settings")} />}
              {nav === "connect" && <ConnectView s={s} />}
              {nav === "transfers" && <TransfersView s={s} />}
              {nav === "settings" && <SettingsView s={s} />}
            </div></div>
          )}
        </main>
      </div>
      <Modal open={!!s.pending_approval} onClose={() => ask("reject")} title={`${s.pending_approval?.viewer_name} quiere conectarse`} footer={<><Button variant="danger" onClick={() => ask("reject")}>Rechazar</Button><Button onClick={() => ask("allow_once")}>Solo esta vez</Button><Button variant="primary" onClick={() => ask("allow_trust")}>Aceptar siempre</Button></>}><p className="text-[13.5px] text-muted">Va a poder ver y controlar esta PC. Aceptá solo si sabés quién es. Con Aceptar siempre, la próxima vez entra sin preguntar.</p></Modal>
      <Modal open={chat} onClose={() => setChat(false)} title="Chat"><Chat className="h-80" messages={s.host_chat} onSend={text => send({ cmd: "host_send_chat", text })} /></Modal>
      <Feedback />
    </>
  );
}
