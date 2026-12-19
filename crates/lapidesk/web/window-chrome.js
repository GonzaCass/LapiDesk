// Barra de título propia (ventana sin bordes), al estilo de LapiFLAC.
(() => {
  const send = cmd => globalThis.ipc?.postMessage('win:' + cmd);
  const interactive = 'button, a, input, select, textarea, label, summary, [role="button"], .no-drag';
  const dragZone = '[data-drag], .topbar, .titlebar, .drag-region';

  document.addEventListener('mousedown', ev => {
    if (ev.button !== 0) return;
    const edge = ev.target.closest('[data-edge]');
    if (edge) { ev.preventDefault(); send(edge.dataset.edge); return; }
    if (ev.target.closest(interactive) || !ev.target.closest(dragZone)) return;
    if (ev.detail === 2) { send('max'); return; }
    send('drag');
  });

  document.addEventListener('click', ev => {
    const btn = ev.target.closest('[data-win]');
    if (btn) send(btn.dataset.win);
  });

  globalThis.__lapiWin = maximized => {
    document.documentElement.classList.toggle('is-maximized', !!maximized);
    const max = document.querySelector('[data-win="max"]');
    if (max) {
      max.setAttribute('aria-label', maximized ? 'Restaurar' : 'Maximizar');
      max.title = maximized ? 'Restaurar' : 'Maximizar';
    }
  };
})();
