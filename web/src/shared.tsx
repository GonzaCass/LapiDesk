import { SendHorizontal } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { ChatMessage } from "./api";
import { cn } from "./kit/lib";
import { Button, Empty, Input } from "./kit/ui";

export function Chat({ messages, onSend, className }: { messages: ChatMessage[]; onSend: (text: string) => void; className?: string }) {
  const box = useRef<HTMLDivElement>(null);
  const [text, setText] = useState("");
  useEffect(() => { box.current?.scrollTo(0, box.current.scrollHeight); }, [messages.length]);
  return (
    <div className={cn("flex min-h-0 flex-col", className)}>
      <div ref={box} className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto py-2">
        {!messages.length && <Empty>Escribí un mensaje para hablar con la otra persona.</Empty>}
        {messages.map((m, i) => <div key={i} className={cn("selectable max-w-[85%] rounded-xl bg-raised px-3 py-2 text-[13px] break-words", m.from_self && "self-end bg-primary/20")}><div className="text-[11.5px] text-muted">{m.sender}</div>{m.text}</div>)}
      </div>
      <form className="flex gap-2 pt-2" onSubmit={e => { e.preventDefault(); if (text.trim()) onSend(text.trim()); setText(""); }}><Input autoFocus aria-label="Mensaje" placeholder="Mensaje" autoComplete="off" value={text} onChange={e => setText(e.target.value)} /><Button type="submit" variant="primary" size="icon" className="size-9" aria-label="Enviar"><SendHorizontal /></Button></form>
    </div>
  );
}
