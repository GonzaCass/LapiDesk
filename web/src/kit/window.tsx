import { Copy, Minus, Square, X } from "lucide-react";
import { useEffect, useState } from "react";
import { cn } from "./lib";

declare global {
  interface Window {
    ipc?: { postMessage(message: string): void };
    __lapiWin?: (maximized: boolean) => void;
  }
}

const send = (command: string) => window.ipc?.postMessage("win:" + command);
const INTERACTIVE = "button, a, input, select, textarea, label, summary, [role=button], .no-drag";
const EDGES: Record<string, string> = {
  n: "inset-x-2 top-0 h-1 cursor-n-resize", s: "inset-x-2 bottom-0 h-1 cursor-s-resize",
  e: "inset-y-2 right-0 w-1 cursor-e-resize", w: "inset-y-2 left-0 w-1 cursor-w-resize",
  ne: "top-0 right-0 size-2 cursor-ne-resize", nw: "top-0 left-0 size-2 cursor-nw-resize",
  se: "right-0 bottom-0 size-2 cursor-se-resize", sw: "bottom-0 left-0 size-2 cursor-sw-resize",
};

/** Ventana sin bordes: arrastre desde [data-drag] y cambio de tamaño desde los bordes. */
export function useWindowChrome() {
  const [maximized, setMaximized] = useState(false);
  useEffect(() => {
    window.__lapiWin = setMaximized;
    const down = (ev: MouseEvent) => {
      const target = ev.target as Element;
      if (ev.button !== 0 || target.closest(INTERACTIVE) || !target.closest("[data-drag]")) return;
      send(ev.detail === 2 ? "max" : "drag");
    };
    document.addEventListener("mousedown", down);
    return () => document.removeEventListener("mousedown", down);
  }, []);
  return maximized;
}

export function ResizeEdges({ maximized }: { maximized: boolean }) {
  if (maximized) return null;
  return Object.entries(EDGES).map(([edge, cls]) => (
    <i key={edge} aria-hidden className={cn("fixed z-[100]", cls)} onMouseDown={ev => { if (ev.button === 0) { ev.preventDefault(); send(edge); } }} />
  ));
}

export function WindowControls({ maximized, className }: { maximized: boolean; className?: string }) {
  const btn = "grid h-7.5 w-8.5 place-items-center rounded-md text-muted transition-colors hover:bg-hover hover:text-fg [&_svg]:size-3.5";
  return (
    <div role="group" aria-label="Controles de ventana" className={cn("flex items-center gap-0.5", className)}>
      <button type="button" className={btn} aria-label="Minimizar" title="Minimizar" onClick={() => send("min")}><Minus /></button>
      <button type="button" className={btn} aria-label={maximized ? "Restaurar" : "Maximizar"} title={maximized ? "Restaurar" : "Maximizar"} onClick={() => send("max")}>
        {maximized ? <Copy className="-scale-x-100" /> : <Square className="!size-3" />}
      </button>
      <button type="button" className={cn(btn, "hover:bg-danger hover:text-white")} aria-label="Cerrar" title="Cerrar" onClick={() => send("close")}><X /></button>
    </div>
  );
}
