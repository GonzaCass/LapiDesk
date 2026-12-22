import { CircleAlert, CircleCheck } from "lucide-react";
import { useSyncExternalStore, type ReactNode } from "react";
import { cn, errText } from "./lib";
import { Button, Modal } from "./ui";

function store<T>(initial: T) {
  let value = initial;
  const subs = new Set<() => void>();
  return {
    set(next: T) { value = next; subs.forEach(f => f()); },
    get: () => value,
    use: () => useSyncExternalStore(cb => { subs.add(cb); return () => subs.delete(cb); }, () => value),
  };
}

type Toast = { id: number; text: string; kind: "ok" | "err" };
const toasts = store<Toast[]>([]);
let nextId = 1;
export function toast(text: string, kind: "ok" | "err" = "ok") {
  const id = nextId++;
  toasts.set([...toasts.get(), { id, text, kind }].slice(-4));
  setTimeout(() => toasts.set(toasts.get().filter(t => t.id !== id)), kind === "err" ? 6000 : 3800);
}
export const toastError = (e: unknown) => toast(errText(e), "err");

type Ask = { title: string; body: ReactNode; ok: string; danger?: boolean; resolve: (v: boolean) => void };
const ask = store<Ask | null>(null);
/** Pide confirmación antes de una acción que borra o no se puede deshacer. */
export const confirm = (options: Omit<Ask, "resolve">) => new Promise<boolean>(resolve => ask.set({ ...options, resolve }));

export function Feedback({ className }: { className?: string }) {
  const list = toasts.use();
  const current = ask.use();
  const answer = (v: boolean) => { current?.resolve(v); ask.set(null); };
  return (
    <>
      <Modal
        open={!!current} onClose={() => answer(false)} title={current?.title}
        footer={<><Button onClick={() => answer(false)}>Cancelar</Button><Button variant={current?.danger ? "danger" : "primary"} onClick={() => answer(true)}>{current?.ok}</Button></>}
      >
        <div className="text-[13.5px] leading-relaxed text-muted">{current?.body}</div>
      </Modal>
      <div className={cn("pointer-events-none fixed right-4 bottom-4 left-4 z-50 flex flex-col items-end gap-2", className)} role="status">
        {list.map(t => (
          <div key={t.id} className="flex max-w-md animate-enter items-start gap-2.5 rounded-xl border border-line-strong bg-raised px-3.5 py-2.5 text-[13px] shadow-xl">
            {t.kind === "ok" ? <CircleCheck className="mt-px size-4 shrink-0 text-ok" /> : <CircleAlert className="mt-px size-4 shrink-0 text-bad" />}
            <span className={cn("min-w-0 break-words")}>{t.text}</span>
          </div>
        ))}
      </div>
    </>
  );
}
