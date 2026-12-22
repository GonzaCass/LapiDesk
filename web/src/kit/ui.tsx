import { LoaderCircle, X } from "lucide-react";
import { useEffect, useRef, type ComponentProps, type ReactNode } from "react";
import { cn } from "./lib";

const BUTTON = {
  primary: "bg-primary text-on-primary hover:bg-primary-hover",
  outline: "border border-line-strong hover:bg-hover",
  ghost: "text-muted hover:bg-hover hover:text-fg",
  warn: "border border-warn/35 bg-warn/12 text-warn hover:bg-warn/20",
  danger: "bg-danger text-white hover:brightness-110",
  dangerOutline: "border border-line-strong text-bad hover:border-bad/40 hover:bg-bad/10",
};

type ButtonProps = ComponentProps<"button"> & { variant?: keyof typeof BUTTON; size?: "sm" | "md" | "lg" | "icon"; busy?: boolean; icon?: ReactNode };

export function Button({ variant = "outline", size = "md", busy, icon, className, children, disabled, ...props }: ButtonProps) {
  return (
    <button
      type="button"
      disabled={disabled || busy}
      className={cn(
        "inline-flex shrink-0 items-center justify-center gap-2 rounded-lg font-medium whitespace-nowrap transition duration-150 ease-kit",
        "active:scale-[.98] disabled:pointer-events-none disabled:opacity-50 [&_svg]:size-4 [&_svg]:shrink-0",
        size === "sm" && "h-7.5 gap-1.5 px-2.5 text-[12.5px] [&_svg]:size-3.5",
        size === "md" && "h-9 px-3.5 text-[13.5px]",
        size === "lg" && "h-11 px-5 text-[15px]",
        size === "icon" && "size-8",
        BUTTON[variant],
        className,
      )}
      {...props}
    >
      {busy ? <LoaderCircle className="animate-spin" /> : icon}
      {children}
    </button>
  );
}

export function Card({ title, icon, action, className, children }: { title?: ReactNode; icon?: ReactNode; action?: ReactNode; className?: string; children?: ReactNode }) {
  return (
    <section className={cn("min-w-0 rounded-xl border bg-surface p-4.5", className)}>
      {(title || action) && (
        <header className="mb-3.5 flex min-h-7.5 items-center justify-between gap-3">
          <h3 className="flex min-w-0 items-center gap-2 text-[14.5px] font-semibold [&_svg]:size-4 [&_svg]:shrink-0 [&_svg]:text-accent">{icon}{title}</h3>
          {action}
        </header>
      )}
      {children}
    </section>
  );
}

const TAG = {
  neutral: "bg-raised text-muted",
  accent: "bg-primary/15 text-accent",
  ok: "bg-ok/12 text-ok",
  warn: "bg-warn/12 text-warn",
  bad: "bg-bad/12 text-bad",
};
export type Tone = keyof typeof TAG;

export function Tag({ tone = "neutral", className, ...props }: ComponentProps<"span"> & { tone?: Tone }) {
  return <span className={cn("inline-flex shrink-0 items-center gap-1 rounded-md px-1.5 py-0.5 text-[11.5px] font-medium [&_svg]:size-3", TAG[tone], className)} {...props} />;
}

export function Switch({ checked, onChange, label, disabled }: { checked: boolean; onChange: (v: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <button
      type="button" role="switch" aria-checked={checked} aria-label={label} disabled={disabled} onClick={() => onChange(!checked)}
      className={cn("relative h-5.5 w-10 shrink-0 rounded-full transition-colors duration-200 ease-kit disabled:opacity-50", checked ? "bg-primary" : "bg-line-strong")}
    >
      <span className={cn("absolute top-0.75 left-0.75 size-4 rounded-full bg-white transition-transform duration-200 ease-kit", checked && "translate-x-4.5")} />
    </button>
  );
}

export function SettingRow({ title, detail, tag, children }: { title: ReactNode; detail?: ReactNode; tag?: ReactNode; children: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-4 border-b py-3 first:pt-0 last:border-0 last:pb-0">
      <div className="min-w-0">
        <div className="flex items-center gap-2 text-[13.5px] font-medium">{title}{tag}</div>
        {detail && <p className="mt-0.5 text-[12.5px] leading-snug text-muted">{detail}</p>}
      </div>
      {children}
    </div>
  );
}

export function Input({ className, ...props }: ComponentProps<"input">) {
  return <input className={cn("h-9 w-full min-w-0 rounded-lg border border-line-strong bg-rail px-3 text-[13.5px] transition-shadow outline-none select-text placeholder:text-subtle focus:border-primary/60 focus:ring-3 focus:ring-primary/20 disabled:opacity-45", className)} {...props} />;
}

export function Field({ label, children }: { label: string; children: ReactNode }) {
  return <label className="grid gap-1.5 text-[12.5px] text-muted">{label}{children}</label>;
}

export function Tabs<T extends string>({ value, onChange, options }: { value: T; onChange: (v: T) => void; options: { value: T; label: ReactNode }[] }) {
  return (
    <div role="tablist" className="flex flex-wrap gap-0.5 rounded-lg border bg-surface p-0.5">
      {options.map(o => (
        <button
          key={o.value} type="button" role="tab" aria-selected={o.value === value} onClick={() => onChange(o.value)}
          className={cn("flex h-7.5 flex-1 items-center justify-center gap-1.5 rounded-md px-3 text-[13px] font-medium whitespace-nowrap text-muted transition-colors duration-150 hover:text-fg [&_svg]:size-3.5", o.value === value && "bg-raised text-fg shadow-sm")}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

export function Progress({ value, tone = "primary", className }: { value: number; tone?: "primary" | "warn" | "bad"; className?: string }) {
  return (
    <div className={cn("h-1.5 overflow-hidden rounded-full bg-raised", className)}>
      <div className={cn("h-full rounded-full transition-[width] duration-500 ease-kit", tone === "primary" ? "bg-primary" : tone === "warn" ? "bg-warn" : "bg-bad")} style={{ width: `${Math.max(0, Math.min(100, value))}%` }} />
    </div>
  );
}

export const Empty = ({ children }: { children: ReactNode }) => <p className="py-6 text-center text-[13px] text-muted">{children}</p>;
export const Loading = ({ children = "Cargando…" }: { children?: ReactNode }) => (
  <p className="flex items-center justify-center gap-2 py-6 text-[13px] text-muted"><LoaderCircle className="size-4 animate-spin" />{children}</p>
);

export function Table({ head, children }: { head: ReactNode[]; children: ReactNode }) {
  return (
    <div className="-mx-1 max-h-[56vh] overflow-auto">
      <table className="w-full text-left text-[13px] [&_td]:border-b [&_td]:px-2.5 [&_td]:py-2 [&_td:last-child]:text-right [&_tbody_tr:hover]:bg-raised/60">
        <thead className="sticky top-0 z-10 bg-surface text-[12px] text-subtle">
          <tr>{head.map((h, i) => <th key={i} className="border-b px-2.5 py-2 font-medium">{h}</th>)}</tr>
        </thead>
        <tbody>{children}</tbody>
      </table>
    </div>
  );
}

export function Modal({ open, onClose, title, children, footer, wide }: { open: boolean; onClose: () => void; title: ReactNode; children: ReactNode; footer?: ReactNode; wide?: boolean }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = ref.current;
    if (open && !dialog?.open) { dialog?.showModal(); dialog?.querySelector<HTMLInputElement>("input[type=text], input[type=password], input:not([type])")?.focus(); }
    if (!open && dialog?.open) dialog.close();
  }, [open]);
  return (
    <dialog
      ref={ref} onCancel={e => { e.preventDefault(); onClose(); }} onClick={e => e.target === ref.current && onClose()}
      className={cn("m-auto max-h-[86vh] w-[calc(100%-32px)] flex-col overflow-hidden rounded-2xl border border-line-strong bg-surface text-fg shadow-2xl backdrop:bg-black/60 backdrop:backdrop-blur-xs open:flex open:animate-enter", wide ? "max-w-3xl" : "max-w-xl")}
    >
      {open && <>
        <header className="flex items-center justify-between gap-3 px-5 pt-4.5 pb-3">
          <h3 className="flex items-center gap-2.5 text-[16.5px] font-semibold">{title}</h3>
          <Button variant="ghost" size="icon" aria-label="Cerrar" onClick={onClose}><X /></Button>
        </header>
        <div className="min-h-0 flex-1 overflow-y-auto px-5 pb-5">{children}</div>
        {footer && <footer className="flex flex-wrap justify-end gap-2 border-t px-5 py-3.5">{footer}</footer>}
      </>}
    </dialog>
  );
}
