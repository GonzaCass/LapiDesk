const KEYS: Record<string, number> = {
  Backspace: 0x08, Tab: 0x09, Enter: 0x0d, Shift: 0x10, Control: 0x11, Alt: 0x12, Pause: 0x13, CapsLock: 0x14, Escape: 0x1b, Space: 0x20, " ": 0x20,
  PageUp: 0x21, PageDown: 0x22, End: 0x23, Home: 0x24, ArrowLeft: 0x25, ArrowUp: 0x26, ArrowRight: 0x27, ArrowDown: 0x28, Insert: 0x2d, Delete: 0x2e, Meta: 0x5b,
};
/** Código de tecla virtual de Windows para un evento de teclado. */
export function keyToVk(ev: KeyboardEvent) {
  if (KEYS[ev.key] !== undefined) return KEYS[ev.key];
  if (/^F([1-9]|1[0-2])$/.test(ev.key)) return 0x6f + Number(ev.key.slice(1));
  if (/^[a-z0-9]$/i.test(ev.key)) return ev.key.toUpperCase().charCodeAt(0);
  return ev.keyCode || 0;
}
