import { useSyncExternalStore } from "react";

export type ChatMessage = { from_self: boolean; sender: string; text: string };
export type Quality = "auto" | "low" | "med" | "high";
export type SessionTab = {
  id: number; title: string; remote_code: string; remote_code_fmt: string; status: "connecting" | "waiting_approval" | "connected" | "reconnecting" | "error" | "disconnected"; status_detail: string;
  fps: number; ping_ms: number; secure_desktop: boolean; monitors: unknown[] | null; active_monitor: number | null; auto_quality: boolean; quality: number; view_only: boolean;
  system_audio: boolean; mic_enabled: boolean; capture_os_keys: boolean; chat: ChatMessage[]; chat_unread: number; toast: string | null;
};
export type Peer = { code: string; code_fmt: string; label: string; online: boolean; has_thumb: boolean; thumb_url: string };
export type Transfer = { name: string; direction: string; status: "in_progress" | "done" | "failed"; percent: number; transferred: string; total: string };
export type State = {
  version: string; github_repo: string; host_code_fmt: string; host_password: string; web_url: string; qr_svg: string; host_status: string; host_peer: string | null; host_error: string | null;
  host_running: boolean; last_event: string; clipboard_sync: boolean; host_mic_enabled: boolean; require_approval: boolean; trusted_count: number; auto_quality: boolean; quality: number;
  service_installed: boolean; service_running: boolean; unattended_pass: string; relay_addr: string; local_relay_running: boolean; recent_peers: Peer[];
  pending_approval: { viewer_id: string; viewer_name: string } | null; host_chat: ChatMessage[]; host_chat_unread: number; transfers: Transfer[];
  update: { status: string; version?: string; html_url?: string; message?: string }; tabs: SessionTab[]; active_tab_id: number | null; toast: string | null;
};
export const qualityOf = (s: { auto_quality: boolean; quality: number }): Quality => (s.auto_quality ? "auto" : s.quality <= 50 ? "low" : s.quality <= 75 ? "med" : "high");
export const QUALITIES: { value: Quality; label: string }[] = [{ value: "auto", label: "Auto" }, { value: "low", label: "Baja" }, { value: "med", label: "Media" }, { value: "high", label: "Alta" }];

const token = new URLSearchParams(location.search).get("token") ?? "";
let ws: WebSocket | null = null;
let state: State | null = null;
const listeners = new Set<() => void>();
let onTile: (data: ArrayBuffer) => void = () => {};
export const setTileHandler = (handler: (data: ArrayBuffer) => void) => { onTile = handler; };
export const getState = () => state;
export function send(message: { cmd: string; [key: string]: unknown }) { if (ws?.readyState === WebSocket.OPEN) ws.send(JSON.stringify(message)); }

export function connect() {
  ws = new WebSocket(`ws://${location.host}/ws?token=${encodeURIComponent(token)}`);
  ws.binaryType = "arraybuffer";
  ws.onmessage = ev => {
    if (typeof ev.data !== "string") return onTile(ev.data as ArrayBuffer);
    const msg = JSON.parse(ev.data);
    if (msg.type === "state") { state = msg; listeners.forEach(f => f()); }
  };
  ws.onclose = () => setTimeout(connect, 800);
}
export const useAppState = () => useSyncExternalStore(cb => { listeners.add(cb); return () => listeners.delete(cb); }, () => state);
