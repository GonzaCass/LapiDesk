(() => {
  const $ = (id) => document.getElementById(id);
  const params = new URLSearchParams(location.search);
  const token = params.get('token') || '';

  let ws = null;
  let state = null;
  let activeNav = 'share';
  let passVisible = true;
  let chatOpen = false;
  let lastToastShown = '';
  let lastApprovalKey = '';
  let renamingCode = null;
  let activeCanvasTabId = null;

  const canvas = $('remoteCanvas');
  const ctx2d = canvas.getContext('2d');
  const thumbCanvas = document.createElement('canvas');
  thumbCanvas.width = 320;
  thumbCanvas.height = 180;
  const thumbCtx = thumbCanvas.getContext('2d');
  const lastThumbSavedAt = new Map();
  let canvasHasFrame = false;

  function capturePeerThumbnail(force = false) {
    if (!canvasHasFrame || !state || !state.active_tab_id || canvas.width < 16 || canvas.height < 16) return;
    const tab = (state.tabs || []).find((t) => t.id === state.active_tab_id);
    if (!tab || tab.status !== 'connected' || tab.secure_desktop) return;
    const now = Date.now();
    const prev = lastThumbSavedAt.get(tab.remote_code) || 0;
    if (!force && now - prev < 15000) return;
    lastThumbSavedAt.set(tab.remote_code, now);
    try {
      thumbCtx.drawImage(canvas, 0, 0, thumbCanvas.width, thumbCanvas.height);
      const dataUrl = thumbCanvas.toDataURL('image/jpeg', 0.72);
      const b64 = dataUrl.split(',')[1];
      if (b64 && b64.length > 200) {
        send({ cmd: 'save_peer_thumbnail', code: tab.remote_code, jpeg_b64: b64 });
      }
    } catch {}
  }

  // --- Theme toggle (Dark / Light) ---
  function applyTheme(theme) {
    document.documentElement.setAttribute('data-theme', theme);
    localStorage.setItem('lapidesk_theme', theme);
    $('icoSun').style.display = theme === 'dark' ? 'block' : 'none';
    $('icoMoon').style.display = theme === 'light' ? 'block' : 'none';
  }
  applyTheme(localStorage.getItem('lapidesk_theme') || 'dark');
  $('btnThemeToggle').onclick = () => {
    const cur = document.documentElement.getAttribute('data-theme') || 'dark';
    const next = cur === 'dark' ? 'light' : 'dark';
    if (document.startViewTransition) {
      document.startViewTransition(() => applyTheme(next));
    } else {
      applyTheme(next);
    }
  };

  // --- WebSocket IPC to Rust Backend ---
  function send(obj) {
    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify(obj));
    }
  }

  function connectWs() {
    ws = new WebSocket(`ws://${location.host}/ws?token=${encodeURIComponent(token)}`);
    ws.binaryType = 'arraybuffer';

    ws.onmessage = async (ev) => {
      if (typeof ev.data === 'string') {
        const msg = JSON.parse(ev.data);
        if (msg.type === 'state') {
          state = msg;
          render();
        }
      } else if (ev.data instanceof ArrayBuffer) {
        // Binary tile: [1u8, tab_id:u32be, w:u16be, h:u16be, x:u16be, y:u16be, jpeg...]
        const view = new DataView(ev.data);
        if (view.byteLength > 13 && view.getUint8(0) === 1) {
          const tabId = view.getUint32(1, false);
          if (!state || state.active_tab_id !== tabId) return;
          const w = view.getUint16(5, false);
          const h = view.getUint16(7, false);
          const x = view.getUint16(9, false);
          const y = view.getUint16(11, false);
          if (canvas.width !== w || canvas.height !== h) {
            canvas.width = w;
            canvas.height = h;
          }
          const blob = new Blob([ev.data.slice(13)], { type: 'image/jpeg' });
          try {
            const bmp = await createImageBitmap(blob);
            ctx2d.drawImage(bmp, x, y);
            bmp.close();
            if (!canvasHasFrame) {
              canvasHasFrame = true;
              setTimeout(() => capturePeerThumbnail(true), 1800);
            } else {
              capturePeerThumbnail(false);
            }
          } catch {}
        }
      }
    };

    ws.onclose = () => {
      setTimeout(connectWs, 800);
    };
  }
  connectWs();

  // --- Navigation ---
  const NAV_LABELS = {
    share: 'Compartir',
    connect: 'Conectar',
    transfers: 'Transferencias',
    settings: 'Ajustes',
  };

  function setNav(nav) {
    activeNav = nav;
    if (state && state.active_tab_id !== null) {
      send({ cmd: 'select_tab', tab_id: null });
    }
    const doSwitch = () => {
      document.querySelectorAll('.nav-item').forEach((b) => {
        b.classList.toggle('active', b.dataset.nav === nav);
      });
      document.querySelectorAll('.view').forEach((v) => {
        v.classList.toggle('active', v.id === `view-${nav}`);
      });
      $('crumbCurrent').textContent = NAV_LABELS[nav] || nav;
    };
    if (document.startViewTransition) document.startViewTransition(doSwitch);
    else doSwitch();
  }

  document.querySelectorAll('.nav-item').forEach((btn) => {
    btn.onclick = () => setNav(btn.dataset.nav);
  });

  // --- Floating Toast ---
  let toastTimer = null;
  function showToast(text) {
    if (!text) return;
    const host = $('toastHost');
    host.innerHTML = `<div class="toast-item"></div>`;
    host.firstChild.textContent = text;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { host.innerHTML = ''; }, 3600);
  }

  // --- Render State ---
  function statusPillInfo(st) {
    if (st === 'online') return ['En línea', 'pill-green'];
    if (st === 'connecting') return ['Conectando...', 'pill-amber'];
    if (st === 'in_session') return ['En sesión', 'pill-cyan'];
    if (st === 'stopped') return ['Pausado', ''];
    return ['Offline', 'pill-red'];
  }

  function render() {
    if (!state) return;
    $('brandVer').textContent = `v${state.version} · E2E`;

    const [stLabel, stCls] = state.service_running
      ? ['Servicio', 'pill-green']
      : statusPillInfo(state.host_status);

    const setPill = (el, text, cls) => {
      el.className = `pill ${cls}`;
      el.innerHTML = `<span class="dot"></span>`;
      el.appendChild(document.createTextNode(text));
    };

    setPill($('sidebarStatusPill'), stLabel, stCls);
    setPill($('shareStatusPill'), stLabel, stCls);
    $('sidebarCode').textContent = state.host_code_fmt;
    $('kpiHostState').textContent = stLabel;

    const onlineCount = (state.recent_peers || []).filter((p) => p.online).length;
    $('kpiOnlinePeers').textContent = String(onlineCount);
    $('kpiActiveTabs').textContent = String((state.tabs || []).length);

    if (onlineCount > 0) {
      $('badgeOnline').style.display = 'inline-block';
      $('badgeOnline').textContent = String(onlineCount);
    } else {
      $('badgeOnline').style.display = 'none';
    }

    const trCount = (state.transfers || []).filter((t) => t.status === 'in_progress').length;
    if (trCount > 0) {
      $('badgeTransfers').style.display = 'inline-block';
      $('badgeTransfers').textContent = String(trCount);
    } else {
      $('badgeTransfers').style.display = 'none';
    }

    if (state.host_chat_unread > 0) {
      $('badgeHostChat').style.display = 'inline-block';
      $('badgeHostChat').textContent = String(state.host_chat_unread);
    } else {
      $('badgeHostChat').style.display = 'none';
    }

    // Update Banner & Settings Update
    const upd = state.update || { status: 'idle' };
    $('settingsUpdateTitle').textContent = `Actualizaciones (v${state.version})`;
    if (upd.status === 'available') {
      $('badgeUpdate').style.display = 'inline-block';
      $('updateBanner').style.display = 'flex';
      $('updateBannerText').textContent = `Nueva versión ${upd.version} disponible en GitHub`;
      $('btnUpdateNow').style.display = 'inline-flex';
      $('settingsUpdateSub').textContent = `Disponible: ${upd.version}`;
      $('btnSettingsInstallUpdate').style.display = 'inline-flex';
    } else if (upd.status === 'downloading') {
      $('badgeUpdate').style.display = 'none';
      $('updateBanner').style.display = 'flex';
      $('updateBannerText').textContent = upd.message || 'Descargando actualización...';
      $('btnUpdateNow').style.display = 'none';
      $('settingsUpdateSub').textContent = upd.message || 'Descargando...';
      $('btnSettingsInstallUpdate').style.display = 'none';
    } else {
      $('badgeUpdate').style.display = 'none';
      $('updateBanner').style.display = 'none';
      $('btnSettingsInstallUpdate').style.display = 'none';
      if (upd.status === 'checking') $('settingsUpdateSub').textContent = 'Buscando actualizaciones en GitHub...';
      else if (upd.status === 'error') $('settingsUpdateSub').textContent = upd.message || 'No se pudo verificar';
      else $('settingsUpdateSub').textContent = 'Tenés la última versión instalada.';
    }

    // Host Share Card
    $('shareHostCode').textContent = state.host_code_fmt;
    $('shareHostPass').value = passVisible ? state.host_password : '••••••';
    $('btnTogglePassVis').textContent = passVisible ? 'Ocultar' : 'Ver';
    $('shareWebUrl').value = state.web_url;
    if ($('qrWrap').dataset.url !== state.web_url) {
      $('qrWrap').dataset.url = state.web_url;
      $('qrWrap').innerHTML = state.qr_svg || '';
    }
    if (state.host_error && !state.service_running) {
      $('shareHostError').style.display = 'block';
      $('shareHostError').textContent = state.host_error;
    } else {
      $('shareHostError').style.display = 'none';
    }

    $('chkHostRunning').checked = !!state.host_running;
    $('chkClipboard').checked = !!state.clipboard_sync;
    $('chkHostMic').checked = !!state.host_mic_enabled;
    $('chkRequireApproval').checked = !!state.require_approval;
    $('chkLocalRelay').checked = !!state.local_relay_running;

    $('shareServiceSub').textContent = state.service_running
      ? 'Servicio permanente activo (control UAC habilitado)'
      : state.service_installed
      ? 'Servicio instalado pero detenido'
      : 'Modo portable · Instalalo en Ajustes para controlar UAC';

    if (state.host_status === 'in_session') {
      $('hostInSessionCard').style.display = 'block';
      $('hostInSessionPeer').textContent = state.host_peer || 'Equipo remoto';
      $('hostChatBadge').textContent = state.host_chat_unread > 0 ? `(${state.host_chat_unread})` : '';
    } else {
      $('hostInSessionCard').style.display = 'none';
    }

    if (state.last_event) {
      $('footerEvent').textContent = state.last_event;
    }

    // Trusted viewers count
    if (state.trusted_count > 0) {
      $('trustedRow').style.display = 'flex';
      $('trustedCountText').textContent = `Equipos de confianza guardados: ${state.trusted_count}`;
    } else {
      $('trustedRow').style.display = 'none';
    }

    // Default quality segmented control
    const qMode = state.auto_quality ? 'auto' : state.quality <= 50 ? 'low' : state.quality <= 75 ? 'med' : 'high';
    $('segDefaultQuality').querySelectorAll('button').forEach((b) => {
      b.classList.toggle('active', b.dataset.q === qMode);
    });

    // Service card
    if (state.service_running) {
      setPill($('serviceStatusPill'), 'Activo', 'pill-green');
    } else if (state.service_installed) {
      setPill($('serviceStatusPill'), 'Detenido', 'pill-amber');
    } else {
      setPill($('serviceStatusPill'), 'Temporal', '');
    }
    $('btnInstallService').style.display = state.service_installed ? 'none' : 'inline-flex';
    $('btnUninstallService').style.display = state.service_installed ? 'inline-flex' : 'none';
    if (document.activeElement !== $('inpUnattendedPass')) {
      $('inpUnattendedPass').value = state.unattended_pass || '';
    }
    if (document.activeElement !== $('inpRelayAddr')) {
      $('inpRelayAddr').value = state.relay_addr || '';
    }

    // Recent Peers
    renderRecentPeers();
    // Transfers
    renderTransfers();
    // Host chat messages
    renderChatList($('hostChatMessages'), state.host_chat || []);
    // Multi-session tabs & Viewer stage
    renderTabsAndViewer();

    // Pending Approval <dialog>
    const dlg = $('approvalDialog');
    if (state.pending_approval) {
      const key = `${state.pending_approval.viewer_id}:${state.pending_approval.viewer_name}`;
      if (key !== lastApprovalKey || !dlg.open) {
        lastApprovalKey = key;
        $('approvalTitle').textContent = `${state.pending_approval.viewer_name} quiere conectarse`;
        if (!dlg.open) dlg.showModal();
      }
    } else if (dlg.open) {
      lastApprovalKey = '';
      dlg.close();
    }

    // Floating Toast
    if (state.toast && state.toast !== lastToastShown) {
      lastToastShown = state.toast;
      showToast(state.toast);
    }
  }

  function renderRecentPeers() {
    const el = $('recentList');
    const peers = state.recent_peers || [];
    if (!peers.length) {
      el.innerHTML = `<div class="muted-sm" style="padding:18px 4px;text-align:center;grid-column:1/-1">Todavía no hay conexiones recientes. Cuando te conectes a un equipo aparecerá acá con la captura de su escritorio y su estado online/offline.</div>`;
      return;
    }
    el.innerHTML = '';
    peers.forEach((p) => {
      const card = document.createElement('div');
      card.className = 'recent-card';
      const thumbHtml = p.has_thumb && p.thumb_url
        ? `<img src="${p.thumb_url}" alt="" loading="lazy" />`
        : `<div class="recent-thumb-placeholder">
             <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6"><rect x="2" y="3" width="20" height="14" rx="2"/><path d="M8 21h8M12 17v4"/></svg>
             <span>Sin vista previa</span>
           </div>`;
      card.innerHTML = `
        <div class="recent-thumb">
          ${thumbHtml}
          <span class="recent-thumb-badge ${p.online ? 'online' : ''}">
            <span class="presence-dot ${p.online ? 'online' : ''}"></span>
            ${p.online ? 'En línea' : 'Desconectado'}
          </span>
        </div>
        <div class="recent-body">
          <div style="min-width:0">
            <div class="recent-name"></div>
            <div class="recent-meta"></div>
          </div>
          <div class="recent-actions">
            <button class="btn btn-ghost btn-sm" data-act="alias">Alias</button>
            <button class="btn btn-secondary btn-sm" data-act="use">Usar</button>
            <button class="btn btn-ghost btn-sm" data-act="del" title="Quitar">✕</button>
          </div>
        </div>
      `;
      card.querySelector('.recent-name').textContent = p.label;
      card.querySelector('.recent-meta').textContent = p.code_fmt;
      const selectPeer = () => {
        $('inpRemoteCode').value = p.code_fmt;
        $('inpRemotePass').focus();
      };
      card.onclick = (e) => {
        if (e.target.closest('button')) return;
        selectPeer();
      };
      card.querySelector('[data-act="alias"]').onclick = (e) => {
        e.stopPropagation();
        renamingCode = p.code;
        $('renameSub').textContent = `ID ${p.code_fmt}`;
        $('renameInput').value = p.label;
        $('renameDialog').showModal();
      };
      card.querySelector('[data-act="use"]').onclick = (e) => {
        e.stopPropagation();
        selectPeer();
      };
      card.querySelector('[data-act="del"]').onclick = (e) => {
        e.stopPropagation();
        send({ cmd: 'recent_remove', code: p.code });
      };
      el.appendChild(card);
    });
  }

  function renderTransfers() {
    const el = $('transfersList');
    const items = state.transfers || [];
    if (!items.length) {
      el.innerHTML = `<div class="muted-sm" style="padding:20px 4px;text-align:center">No hay transferencias registradas en esta sesión.</div>`;
      return;
    }
    el.innerHTML = '';
    items.forEach((t) => {
      const div = document.createElement('div');
      div.className = 'transfer-row';
      const dir = t.direction === 'sending' ? '↑ Enviando' : '↓ Recibiendo';
      const stPill =
        t.status === 'done'
          ? '<span class="pill pill-green">Completado</span>'
          : t.status === 'failed'
          ? `<span class="pill pill-red">Error</span>`
          : `<span class="pill pill-cyan">${Math.round(t.percent)}%</span>`;
      div.innerHTML = `
        <div class="transfer-top">
          <div>
            <strong class="tr-name"></strong>
            <div class="muted-sm">${dir} · ${t.transferred} / ${t.total}</div>
          </div>
          ${stPill}
        </div>
        <progress class="styled-progress" max="100" value="${t.percent}"></progress>
      `;
      div.querySelector('.tr-name').textContent = t.name;
      el.appendChild(div);
    });
  }

  function renderChatList(container, msgs) {
    if (!msgs.length) {
      container.innerHTML = `<div class="muted-sm" style="text-align:center;margin-top:20px">Escribí un mensaje para chatear con el otro equipo.</div>`;
      return;
    }
    const prevCount = Number(container.dataset.count || '0');
    if (prevCount === msgs.length) return;
    container.dataset.count = String(msgs.length);
    container.innerHTML = '';
    msgs.forEach((m) => {
      const b = document.createElement('div');
      b.className = `chat-bubble ${m.from_self ? 'self' : ''}`;
      const s = document.createElement('div');
      s.className = 'chat-sender';
      s.textContent = m.sender;
      const t = document.createElement('div');
      t.textContent = m.text;
      b.appendChild(s);
      b.appendChild(t);
      container.appendChild(b);
    });
    container.scrollTop = container.scrollHeight;
  }

  function renderTabsAndViewer() {
    const tabs = state.tabs || [];
    const tabsBar = $('sessionTabs');
    const shell = $('appShell');

    if (tabs.length > 0) {
      tabsBar.style.display = 'flex';
      tabsBar.innerHTML = '';

      const homeChip = document.createElement('button');
      homeChip.className = `tab-chip ${state.active_tab_id === null ? 'active' : ''}`;
      homeChip.textContent = 'Inicio';
      homeChip.onclick = () => { capturePeerThumbnail(true); send({ cmd: 'select_tab', tab_id: null }); };
      tabsBar.appendChild(homeChip);

      tabs.forEach((t) => {
        const chip = document.createElement('div');
        chip.className = `tab-chip ${state.active_tab_id === t.id ? 'active' : ''}`;
        const dotColor =
          t.status === 'connected'
            ? 'var(--green)'
            : t.status === 'error'
            ? 'var(--red)'
            : t.status === 'disconnected'
            ? 'var(--text-muted)'
            : 'var(--amber)';
        chip.innerHTML = `<span class="dot" style="width:7px;height:7px;border-radius:50%;background:${dotColor}"></span><span class="tab-lbl"></span><button class="tab-close" title="Cerrar pestaña">✕</button>`;
        chip.querySelector('.tab-lbl').textContent = t.title;
        chip.onclick = (e) => {
          if (e.target.classList.contains('tab-close')) return;
          send({ cmd: 'select_tab', tab_id: t.id });
        };
        chip.querySelector('.tab-close').onclick = (e) => {
          e.stopPropagation();
          if (state.active_tab_id === t.id) capturePeerThumbnail(true);
          send({ cmd: 'close_tab', tab_id: t.id });
        };
        tabsBar.appendChild(chip);
      });

      const plusBtn = document.createElement('button');
      plusBtn.className = 'tab-chip';
      plusBtn.textContent = '+';
      plusBtn.title = 'Nueva conexión';
      plusBtn.onclick = () => {
        setNav('connect');
      };
      tabsBar.appendChild(plusBtn);
    } else {
      tabsBar.style.display = 'none';
    }

    const activeTab = tabs.find((t) => t.id === state.active_tab_id) || null;
    if (!activeTab) {
      shell.classList.remove('viewer-active');
      $('breadcrumbs').style.display = 'flex';
      $('hubContent').style.display = 'block';
      $('hubActionBar').style.display = 'flex';
      $('viewerStage').style.display = 'none';
      activeCanvasTabId = null;
      return;
    }

    shell.classList.add('viewer-active');
    $('breadcrumbs').style.display = 'none';
    $('hubContent').style.display = 'none';
    $('hubActionBar').style.display = 'none';
    $('viewerStage').style.display = 'flex';

    if (activeCanvasTabId !== activeTab.id) {
      capturePeerThumbnail(true);
      activeCanvasTabId = activeTab.id;
      canvasHasFrame = false;
      ctx2d.clearRect(0, 0, canvas.width, canvas.height);
      canvas.focus();
    }

    // Toolbar status pill
    const pill = $('vtStatusPill');
    if (activeTab.status === 'connected') {
      pill.className = 'pill pill-green';
      pill.innerHTML = `<span class="dot"></span>`;
      pill.appendChild(document.createTextNode(activeTab.title));
    } else if (activeTab.status === 'waiting_approval') {
      pill.className = 'pill pill-amber';
      pill.innerHTML = `<span class="dot"></span>Esperando aprobación...`;
    } else if (activeTab.status === 'reconnecting') {
      pill.className = 'pill pill-amber';
      pill.innerHTML = `<span class="dot"></span>Reconectando...`;
    } else if (activeTab.status === 'error') {
      pill.className = 'pill pill-red';
      pill.innerHTML = `<span class="dot"></span>Error`;
    } else {
      pill.className = 'pill pill-amber';
      pill.innerHTML = `<span class="dot"></span>Conectando...`;
    }

    $('vtMetrics').textContent = `${activeTab.fps} FPS · ${activeTab.ping_ms} ms`;
    $('vtUacPill').style.display = activeTab.secure_desktop ? 'inline-flex' : 'none';
    $('vtToast').textContent = activeTab.toast || '';

    // Quality buttons
    const qm = activeTab.auto_quality ? 'auto' : activeTab.quality <= 50 ? 'low' : activeTab.quality <= 75 ? 'med' : 'high';
    $('vtQualitySeg').querySelectorAll('button').forEach((b) => {
      b.classList.toggle('active', b.dataset.q === qm);
    });

    // Multi-monitor buttons
    const monSeg = $('vtMonitorSeg');
    if (activeTab.monitors && activeTab.monitors.length > 1) {
      monSeg.style.display = 'inline-flex';
      monSeg.innerHTML = '';
      activeTab.monitors.forEach((m, idx) => {
        const b = document.createElement('button');
        b.textContent = `M${idx + 1}`;
        b.className = activeTab.active_monitor === idx ? 'active' : '';
        b.onclick = () => send({ cmd: 'viewer_select_monitor', tab_id: activeTab.id, index: idx });
        monSeg.appendChild(b);
      });
      const allBtn = document.createElement('button');
      allBtn.textContent = 'Todos';
      allBtn.className = activeTab.active_monitor === null ? 'active' : '';
      allBtn.onclick = () => send({ cmd: 'viewer_select_monitor', tab_id: activeTab.id, index: null });
      monSeg.appendChild(allBtn);
    } else {
      monSeg.style.display = 'none';
    }

    $('vtViewOnly').className = `btn btn-sm ${activeTab.view_only ? 'btn-primary' : 'btn-ghost'}`;
    $('vtViewOnly').textContent = activeTab.view_only ? 'Solo ver: ON' : 'Solo ver';
    $('vtAudio').className = `btn btn-sm ${activeTab.system_audio ? 'btn-secondary' : 'btn-ghost'}`;
    $('vtAudio').textContent = activeTab.system_audio ? 'Audio: ON' : 'Audio';
    $('vtMic').className = `btn btn-sm ${activeTab.mic_enabled ? 'btn-primary' : 'btn-ghost'}`;
    $('vtMic').textContent = activeTab.mic_enabled ? 'Mic: ON' : 'Mic';
    $('vtOsKeys').className = `btn btn-sm ${activeTab.capture_os_keys ? 'btn-secondary' : 'btn-ghost'}`;
    $('vtOsKeys').textContent = activeTab.capture_os_keys ? 'Teclas OS' : 'Teclas: OFF';
    $('vtChatBtn').textContent = activeTab.chat_unread > 0 ? `Chat (${activeTab.chat_unread})` : 'Chat';
    $('vtChatBtn').className = `btn btn-sm ${chatOpen || activeTab.chat_unread > 0 ? 'btn-primary' : 'btn-secondary'}`;

    $('chatDrawer').style.display = chatOpen ? 'flex' : 'none';
    if (chatOpen) {
      if (activeTab.chat_unread > 0) send({ cmd: 'viewer_clear_chat_unread', tab_id: activeTab.id });
      renderChatList($('chatMessages'), activeTab.chat || []);
    }

    // Status Overlay (Connecting / Waiting Approval / Reconnecting / Error)
    const ov = $('viewerStatusOverlay');
    if (activeTab.status === 'connected') {
      ov.style.display = 'none';
    } else {
      ov.style.display = 'grid';
      const spin = activeTab.status === 'connecting' || activeTab.status === 'waiting_approval' || activeTab.status === 'reconnecting';
      $('overlaySpinner').style.display = spin ? 'block' : 'none';
      if (activeTab.status === 'waiting_approval') {
        $('overlayTitle').textContent = `Esperando aprobación en ${activeTab.status_detail || 'el equipo remoto'}...`;
        $('overlaySub').textContent = 'Avisale a la otra persona que acepte la conexión en su pantalla.';
      } else if (activeTab.status === 'reconnecting') {
        $('overlayTitle').textContent = 'Reconectando automáticamente...';
        $('overlaySub').textContent = activeTab.status_detail || '';
      } else if (activeTab.status === 'error') {
        $('overlayTitle').textContent = 'No se pudo conectar';
        $('overlaySub').textContent = activeTab.status_detail || '';
      } else if (activeTab.status === 'disconnected') {
        $('overlayTitle').textContent = 'La sesión remota finalizó';
        $('overlaySub').textContent = '';
      } else {
        $('overlayTitle').textContent = 'Estableciendo túnel cifrado E2E...';
        $('overlaySub').textContent = `Conectando a ${activeTab.remote_code_fmt}`;
      }
    }

    // UAC Overlay
    $('viewerUacOverlay').style.display =
      activeTab.status === 'connected' && activeTab.secure_desktop ? 'grid' : 'none';
  }

  // --- Wire Hub Controls ---
  $('btnTogglePassVis').onclick = () => { passVisible = !passVisible; render(); };
  $('btnRegenPass').onclick = () => send({ cmd: 'host_regen_pass' });
  $('btnCopyWebLink').onclick = () => state && send({ cmd: 'copy_text', text: state.web_url, toast: 'Enlace Quick Connect copiado' });
  $('btnCopyIdPass').onclick = () => state && send({ cmd: 'copy_text', text: `ID: ${state.host_code_fmt} | Clave: ${state.host_password}`, toast: 'ID y contraseña copiados' });
  $('chkHostRunning').onchange = (e) => send({ cmd: 'host_toggle', enabled: e.target.checked });
  $('chkClipboard').onchange = (e) => send({ cmd: 'host_toggle_clipboard', enabled: e.target.checked });
  $('chkHostMic').onchange = (e) => send({ cmd: 'host_toggle_mic', enabled: e.target.checked });
  $('chkRequireApproval').onchange = (e) => send({ cmd: 'host_toggle_approval', enabled: e.target.checked });
  $('btnRevokeTrusted').onclick = () => send({ cmd: 'host_revoke_trusted' });
  $('btnGoService').onclick = () => setNav('settings');

  $('btnToggleRemotePass').onclick = () => {
    const inp = $('inpRemotePass');
    const isPw = inp.type === 'password';
    inp.type = isPw ? 'text' : 'password';
    $('btnToggleRemotePass').textContent = isPw ? 'Ocultar' : 'Ver';
  };

  $('connectForm').onsubmit = (e) => {
    e.preventDefault();
    send({ cmd: 'connect', code: $('inpRemoteCode').value, password: $('inpRemotePass').value });
  };
  $('btnSaveRecent').onclick = () => {
    const code = $('inpRemoteCode').value.trim();
    if (!code) return;
    send({ cmd: 'recent_save', code, label: '' });
  };

  $('renameForm').onsubmit = (e) => {
    e.preventDefault();
    if (renamingCode) {
      send({ cmd: 'recent_rename', code: renamingCode, label: $('renameInput').value });
    }
    $('renameDialog').close();
  };
  $('btnRenameCancel').onclick = () => $('renameDialog').close();

  $('btnOpenDownloads').onclick = () => send({ cmd: 'open_downloads' });
  $('segDefaultQuality').querySelectorAll('button').forEach((b) => {
    b.onclick = () => send({ cmd: 'set_default_quality', mode: b.dataset.q });
  });
  $('btnInstallService').onclick = () => send({ cmd: 'service_install', password: $('inpUnattendedPass').value });
  $('btnUninstallService').onclick = () => send({ cmd: 'service_uninstall' });
  $('btnRelaySave').onclick = () => send({ cmd: 'relay_save', addr: $('inpRelayAddr').value });
  $('btnRelayReset').onclick = () => send({ cmd: 'relay_reset' });
  $('chkLocalRelay').onchange = () => send({ cmd: 'local_relay_toggle' });

  $('btnCheckUpdates').onclick = () => send({ cmd: 'update_check' });
  $('btnUpdateNow').onclick = () => send({ cmd: 'update_install' });
  $('btnSettingsInstallUpdate').onclick = () => send({ cmd: 'update_install' });
  $('btnUpdateView').onclick = () => state?.update?.html_url && send({ cmd: 'open_url', url: state.update.html_url });
  $('btnOpenGithub').onclick = () => state && send({ cmd: 'open_url', url: `https://github.com/${state.github_repo}` });

  // Approval dialog buttons
  $('btnApproveTrust').onclick = () => send({ cmd: 'host_approve', decision: 'allow_trust' });
  $('btnApproveOnce').onclick = () => send({ cmd: 'host_approve', decision: 'allow_once' });
  $('btnApproveReject').onclick = () => send({ cmd: 'host_approve', decision: 'reject' });

  // Host Chat modal
  $('btnOpenHostChat').onclick = () => {
    send({ cmd: 'host_clear_chat_unread' });
    $('hostChatDialog').showModal();
  };
  $('btnCloseHostChat').onclick = () => $('hostChatDialog').close();
  $('hostChatForm').onsubmit = (e) => {
    e.preventDefault();
    const txt = $('hostChatInput').value.trim();
    if (!txt) return;
    $('hostChatInput').value = '';
    send({ cmd: 'host_send_chat', text: txt });
  };

  // --- Wire Viewer Toolbar Controls ---
  const curTabId = () => state?.active_tab_id;

  $('vtQualitySeg').querySelectorAll('button').forEach((b) => {
    b.onclick = () => curTabId() && send({ cmd: 'viewer_set_quality', tab_id: curTabId(), mode: b.dataset.q });
  });
  $('vtViewOnly').onclick = () => curTabId() && send({ cmd: 'viewer_toggle_view_only', tab_id: curTabId() });
  $('vtAudio').onclick = () => curTabId() && send({ cmd: 'viewer_toggle_audio', tab_id: curTabId() });
  $('vtMic').onclick = () => curTabId() && send({ cmd: 'viewer_toggle_mic', tab_id: curTabId() });
  $('vtOsKeys').onclick = () => curTabId() && send({ cmd: 'viewer_toggle_os_keys', tab_id: curTabId() });
  $('vtFilesBtn').onclick = () => curTabId() && send({ cmd: 'viewer_pick_files', tab_id: curTabId() });
  $('vtFullBtn').onclick = () => send({ cmd: 'toggle_fullscreen' });
  $('vtDisconnectBtn').onclick = () => {
    capturePeerThumbnail(true);
    if (curTabId()) send({ cmd: 'close_tab', tab_id: curTabId() });
  };
  $('overlayCancelBtn').onclick = () => curTabId() && send({ cmd: 'close_tab', tab_id: curTabId() });

  $('vtChatBtn').onclick = () => {
    chatOpen = !chatOpen;
    if (chatOpen && curTabId()) send({ cmd: 'viewer_clear_chat_unread', tab_id: curTabId() });
    render();
  };
  $('btnCloseChat').onclick = () => { chatOpen = false; render(); };
  $('chatForm').onsubmit = (e) => {
    e.preventDefault();
    const txt = $('chatInput').value.trim();
    if (!txt || !curTabId()) return;
    $('chatInput').value = '';
    send({ cmd: 'viewer_send_chat', tab_id: curTabId(), text: txt });
  };

  $('vtShortcutsBtn').onclick = (e) => {
    e.stopPropagation();
    const m = $('vtShortcutsMenu');
    m.style.display = m.style.display === 'none' ? 'flex' : 'none';
  };
  document.addEventListener('click', () => { $('vtShortcutsMenu').style.display = 'none'; });
  $('vtShortcutsMenu').querySelectorAll('button[data-combo]').forEach((b) => {
    b.onclick = () => {
      if (!curTabId()) return;
      const vks = b.dataset.combo.split(',').map(Number);
      send({ cmd: 'viewer_key_combo', tab_id: curTabId(), vks });
    };
  });
  $('vtCadBtn').onclick = () => curTabId() && send({ cmd: 'viewer_send_cad', tab_id: curTabId() });

  // --- Remote Canvas Mouse & Keyboard Forwarding (Ctrl+V/C/X/A/Z work natively!) ---
  function normPos(ev) {
    const r = canvas.getBoundingClientRect();
    return {
      x: Math.max(0, Math.min(1, (ev.clientX - r.left) / Math.max(1, r.width))),
      y: Math.max(0, Math.min(1, (ev.clientY - r.top) / Math.max(1, r.height))),
    };
  }

  let lastMoveTs = 0;
  canvas.addEventListener('mousemove', (ev) => {
    const id = curTabId();
    if (!id) return;
    const now = performance.now();
    if (now - lastMoveTs < 12) return;
    lastMoveTs = now;
    const p = normPos(ev);
    send({ cmd: 'viewer_mouse_move', tab_id: id, x: p.x, y: p.y });
  });

  const btnName = (b) => (b === 2 ? 'right' : b === 1 ? 'middle' : 'left');
  canvas.addEventListener('mousedown', (ev) => {
    const id = curTabId();
    if (!id) return;
    canvas.focus();
    const p = normPos(ev);
    send({ cmd: 'viewer_mouse_move', tab_id: id, x: p.x, y: p.y });
    send({ cmd: 'viewer_mouse_btn', tab_id: id, button: btnName(ev.button), pressed: true });
    ev.preventDefault();
  });
  canvas.addEventListener('mouseup', (ev) => {
    const id = curTabId();
    if (!id) return;
    send({ cmd: 'viewer_mouse_btn', tab_id: id, button: btnName(ev.button), pressed: false });
    ev.preventDefault();
  });
  canvas.addEventListener('contextmenu', (ev) => ev.preventDefault());
  canvas.addEventListener('wheel', (ev) => {
    const id = curTabId();
    if (!id) return;
    send({
      cmd: 'viewer_mouse_wheel',
      tab_id: id,
      dx: Math.round(-ev.deltaX),
      dy: Math.round(-ev.deltaY),
    });
    ev.preventDefault();
  }, { passive: false });

  function keyToVk(ev) {
    const map = {
      Backspace: 0x08, Tab: 0x09, Enter: 0x0D, Shift: 0x10, Control: 0x11, Alt: 0x12,
      Pause: 0x13, CapsLock: 0x14, Escape: 0x1B, Space: 0x20, ' ': 0x20,
      PageUp: 0x21, PageDown: 0x22, End: 0x23, Home: 0x24,
      ArrowLeft: 0x25, ArrowUp: 0x26, ArrowRight: 0x27, ArrowDown: 0x28,
      Insert: 0x2D, Delete: 0x2E, Meta: 0x5B,
    };
    if (map[ev.key] !== undefined) return map[ev.key];
    if (/^F([1-9]|1[0-2])$/.test(ev.key)) return 0x6F + Number(ev.key.slice(1));
    if (ev.key.length === 1) {
      const c = ev.key.toUpperCase().charCodeAt(0);
      if ((c >= 0x30 && c <= 0x39) || (c >= 0x41 && c <= 0x5A)) return c;
    }
    return ev.keyCode || 0;
  }

  function shouldForwardKeyboard() {
    const id = curTabId();
    if (!id) return false;
    const el = document.activeElement;
    if (el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA' || el.isContentEditable)) {
      return false;
    }
    if (document.querySelector('dialog[open]')) return false;
    return true;
  }

  window.addEventListener('keydown', (ev) => {
    if (!shouldForwardKeyboard()) return;
    const id = curTabId();
    ev.preventDefault();
    const isText = ev.key.length === 1 && !ev.ctrlKey && !ev.altKey && !ev.metaKey;
    if (isText) {
      send({ cmd: 'viewer_text', tab_id: id, text: ev.key });
      return;
    }
    const vk = keyToVk(ev);
    if (vk) send({ cmd: 'viewer_key', tab_id: id, vk, pressed: true });
  });

  window.addEventListener('keyup', (ev) => {
    if (!shouldForwardKeyboard()) return;
    const id = curTabId();
    ev.preventDefault();
    const isText = ev.key.length === 1 && !ev.ctrlKey && !ev.altKey && !ev.metaKey;
    if (isText) return;
    const vk = keyToVk(ev);
    if (vk) send({ cmd: 'viewer_key', tab_id: id, vk, pressed: false });
  });
})();
