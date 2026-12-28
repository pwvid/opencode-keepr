"""The script openhop adds to OpenCode Desktop's window (one <script> block in index.html, see desktop_brand).

It only adds things next to OpenCode's own UI and never changes OpenCode's code. It reuses OpenCode's own
components (data-component=icon-button-v2, text-input-v2, menu-v2-*) so it looks like the rest of the app:
- a microphone button in the chat box (voice typing, turned into text on this PC by the keeper's helper);
- "Edit project" in a session tab's right-click menu (it opens the same page as the header's menu);
If OpenCode's markup changes, the selectors match nothing and the script does nothing.
"""

from __future__ import annotations

import hashlib

from opencode_extras import PORT

JS = r"""
(() => {
  const prev = window.__openhopExtras;
  if (prev && prev.dispose) prev.dispose();
  else if (prev) return;
  const API = "http://127.0.0.1:__PORT__";
  const offs = [];
  const on = (el, ev, fn, opt) => { el.addEventListener(ev, fn, opt); offs.push(() => el.removeEventListener(ev, fn, opt)); };
  const es = () => /^es\b/i.test(document.documentElement.lang || navigator.language || "");
  const T = (en, sp) => (es() ? sp : en);
  const api = (path, opts = {}) => fetch(API + path, { ...opts, headers: { "X-Openhop": "1", ...(opts.headers || {}) } });
  const apiJson = async (path, opts) => (await api(path, opts)).json();
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));

  const css = `
  .ohx-mic svg{width:16px;height:16px}
  .ohx-mic[data-state=rec]{color:var(--v2-state-text-danger,#ff6369)!important;width:auto!important;padding-inline:8px!important;gap:6px;display:inline-flex;align-items:center}
  .ohx-mic[data-state=busy]{width:auto!important;padding-inline:8px!important;gap:6px;display:inline-flex;align-items:center;cursor:progress}
  .ohx-mic .ohx-lbl{font-size:12px;font-variant-numeric:tabular-nums;color:var(--v2-text-text-muted)}
  .ohx-mic[data-state=rec] .ohx-lbl{color:inherit}
  .ohx-bars{display:inline-flex;align-items:center;gap:2px;height:14px}
  .ohx-bars i{display:block;width:2px;border-radius:1px;background:currentColor;height:3px;transition:height .08s}
  .ohx-spin{width:12px;height:12px;border-radius:50%;border:1.5px solid currentColor;border-right-color:transparent;animation:ohx-spin .8s linear infinite}
  @keyframes ohx-spin{to{transform:rotate(360deg)}}
  .ohx-pop{position:fixed!important;z-index:2147483000;width:300px;padding:12px!important;display:block!important;
    font-size:13px;line-height:1.45;color:var(--v2-text-text-base)}
  .ohx-pop b{display:block;font-weight:530;margin-bottom:4px}
  .ohx-pop p{margin:0 0 12px;color:var(--v2-text-text-faint)}
  .ohx-pop .ohx-row{display:flex;gap:6px;justify-content:flex-end}
  .ohx-bar{height:4px;border-radius:2px;background:var(--v2-background-bg-layer-03,#303030);overflow:hidden;margin:2px 0 6px}
  .ohx-bar i{display:block;height:100%;width:0;background:var(--v2-text-text-base);transition:width .3s}
  .ohx-small{font-size:12px;color:var(--v2-text-text-faint);margin-bottom:10px;min-height:1em}
  .ohx-mi[data-highlighted]{background:var(--menu-v2-hover)}
  .ohx-hide-menus [data-component=menu-v2-content]{opacity:0!important}
  `;
  const style = document.createElement("style");
  style.id = "openhop-extras-style";
  style.textContent = css;
  document.head.appendChild(style);

  // Same drawing style as OpenCode's own icons (16-unit box, 1-unit stroke).
  const MIC = '<svg data-slot="icon-svg" width="16" height="16" viewBox="0 0 16 16" fill="none" aria-hidden="true"><rect x="5.5" y="1.5" width="5" height="8" rx="2.5" stroke="currentColor"/><path d="M3 7.5a5 5 0 0 0 10 0" stroke="currentColor" stroke-linecap="round"/><path d="M8 12.5v2" stroke="currentColor" stroke-linecap="round"/></svg>';
  const STOP = '<svg width="12" height="12" viewBox="0 0 12 12" aria-hidden="true"><rect x="1" y="1" width="10" height="10" rx="2" fill="currentColor"/></svg>';

  // ------------------------------------------------------------------------------------------- floating card
  let pop = null;
  function closePop() { if (pop) { pop.remove(); pop = null; } }
  function card(cls) {
    const el = document.createElement("div");
    el.setAttribute("data-component", "menu-v2-content");
    el.setAttribute("data-appearance", "standard");
    el.className = cls;
    return el;
  }
  function place(el, anchor, width, below) {
    const r = anchor.getBoundingClientRect();
    el.style.left = Math.max(8, Math.min(window.innerWidth - width - 8, r.right - width)) + "px";
    el.style.top = below ? r.bottom + 6 + "px" : Math.max(8, r.top - el.offsetHeight - 8) + "px";
  }
  function openPop(anchor, html) {
    closePop();
    pop = card("ohx-pop");
    pop.innerHTML = html;
    document.body.appendChild(pop);
    place(pop, anchor, 300, false);
    return pop;
  }
  const btn = (label, main, act) => `<button type="button" data-component="button-v2" data-size="normal" data-variant="${main ? "contrast" : "ghost-muted"}" data-x="${act}">${esc(label)}</button>`;
  on(document, "mousedown", (e) => {
    if (pop && !pop.contains(e.target) && !(e.target.closest && e.target.closest(".ohx-mic"))) closePop();
  }, true);

  // ------------------------------------------------------------------------------------------- voice typing
  const rec = { on: false, stream: null, ctx: null, proc: null, chunks: [], level: 0, peak: 0, start: 0, timer: 0, btn: null, editor: null };

  function setBtn(b, state) {
    b.dataset.state = state;
    if (state === "rec") {
      b.innerHTML = STOP + '<span class="ohx-bars">' + "<i></i>".repeat(5) + '</span><span class="ohx-lbl">0:00</span>';
      b.setAttribute("aria-label", T("Stop and write it (Enter). Esc cancels", "Parar y escribirlo (Enter). Esc cancela"));
    } else if (state === "busy") {
      b.innerHTML = '<span class="ohx-spin"></span><span class="ohx-lbl">' + T("Writing…", "Escribiendo…") + "</span>";
      b.setAttribute("aria-label", T("Writing what you said", "Escribiendo lo que has dicho"));
    } else {
      b.innerHTML = MIC;
      b.setAttribute("aria-label", T("Voice typing", "Dictar por voz"));
    }
    b.title = b.getAttribute("aria-label");
  }

  const editorFor = (b) => (b.closest("[data-component=composer]") || document).querySelector("[data-component=composer-editor]");
  const fmt = (s) => Math.floor(s / 60) + ":" + String(Math.floor(s % 60)).padStart(2, "0");

  function info(b, title, text, ms) {
    openPop(b, "<b>" + esc(title) + "</b>" + (text ? "<p>" + esc(text) + "</p>" : ""));
    if (ms) setTimeout(closePop, ms);
  }

  async function startRec(b) {
    let stream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true } });
    } catch (e) {
      return info(b, T("Can't use the microphone", "No se puede usar el micrófono"),
        T("Check that one is connected and that Windows lets apps use it (Settings > Privacy > Microphone).",
          "Mira que haya uno conectado y que Windows deje usarlo (Configuración > Privacidad > Micrófono)."));
    }
    const ctx = new AudioContext({ sampleRate: 16000 });
    const src = ctx.createMediaStreamSource(stream);
    const proc = ctx.createScriptProcessor(4096, 1, 1);
    Object.assign(rec, { on: true, stream, ctx, proc, chunks: [], level: 0, peak: 0, start: Date.now(), btn: b, editor: editorFor(b) });
    proc.onaudioprocess = (e) => {
      if (!rec.on) return;
      const d = e.inputBuffer.getChannelData(0);
      rec.chunks.push(new Float32Array(d));
      let s = 0;
      for (let i = 0; i < d.length; i++) s += d[i] * d[i];
      rec.level = Math.sqrt(s / d.length);
      rec.peak = Math.max(rec.peak, rec.level);
    };
    src.connect(proc);
    proc.connect(ctx.destination);
    setBtn(b, "rec");
    rec.timer = setInterval(() => {
      const secs = (Date.now() - rec.start) / 1000;
      const t = b.querySelector(".ohx-lbl");
      if (t) t.textContent = fmt(secs);
      b.querySelectorAll(".ohx-bars i").forEach((bar, i) => {
        const v = Math.min(1, rec.level * (8 + i * 2) * (0.6 + Math.random() * 0.8));
        bar.style.height = 3 + Math.round(v * 11) + "px";
      });
      if (secs > 600) stopRec(true);
    }, 90);
  }

  function cleanup() {
    clearInterval(rec.timer);
    try { rec.proc && rec.proc.disconnect(); } catch (e) {}
    try { rec.stream && rec.stream.getTracks().forEach((t) => t.stop()); } catch (e) {}
    try { rec.ctx && rec.ctx.close(); } catch (e) {}
    rec.on = false;
  }

  function wavOf(chunks, rate) {
    let n = 0;
    chunks.forEach((c) => (n += c.length));
    const buf = new ArrayBuffer(44 + n * 2);
    const v = new DataView(buf);
    const w = (o, s) => { for (let i = 0; i < s.length; i++) v.setUint8(o + i, s.charCodeAt(i)); };
    w(0, "RIFF"); v.setUint32(4, 36 + n * 2, true); w(8, "WAVE"); w(12, "fmt ");
    v.setUint32(16, 16, true); v.setUint16(20, 1, true); v.setUint16(22, 1, true); v.setUint32(24, rate, true);
    v.setUint32(28, rate * 2, true); v.setUint16(32, 2, true); v.setUint16(34, 16, true); w(36, "data"); v.setUint32(40, n * 2, true);
    let o = 44;
    for (const c of chunks) for (let i = 0; i < c.length; i++, o += 2) {
      const s = Math.max(-1, Math.min(1, c[i]));
      v.setInt16(o, s < 0 ? s * 0x8000 : s * 0x7fff, true);
    }
    return new Blob([buf], { type: "audio/wav" });
  }

  function insertText(editor, text) {
    if (!editor || !text) return;
    editor.focus();
    const sel = window.getSelection();
    if (!sel.rangeCount || !editor.contains(sel.anchorNode)) {
      const r = document.createRange();
      r.selectNodeContents(editor);
      r.collapse(false);
      sel.removeAllRanges();
      sel.addRange(r);
    }
    let before = "";
    try { const r = sel.getRangeAt(0).cloneRange(); r.setStart(editor, 0); before = r.toString(); } catch (e) {}
    document.execCommand("insertText", false, (before && !/\s$/.test(before) ? " " : "") + text);
  }

  async function stopRec(send) {
    if (!rec.on) return;
    const { btn: b, editor, chunks, peak } = rec;
    const rate = rec.ctx ? rec.ctx.sampleRate : 16000;
    const secs = (Date.now() - rec.start) / 1000;
    cleanup();
    if (!send) return setBtn(b, "idle");
    if (secs < 0.6 || peak < 0.01) {
      setBtn(b, "idle");
      return info(b, T("Nothing was heard", "No se ha oído nada"),
        T("Click the microphone, talk, then click again to write it.", "Pulsa el micro, habla y vuelve a pulsar para escribirlo."), 3000);
    }
    setBtn(b, "busy");
    try {
      const r = await apiJson("/voice/transcribe?lang=" + (es() ? "es" : "auto"), { method: "POST", body: wavOf(chunks, rate), headers: { "Content-Type": "audio/wav" } });
      setBtn(b, "idle");
      if (r.ok && r.text) insertText(editor, r.text);
      else if (r.ok) info(b, T("Nothing was heard", "No se ha oído nada"), "", 2500);
      else if (r.error === "not_installed") showInstall(b);
      else info(b, T("Couldn't write it", "No se ha podido escribir"),
        T("Try again. If it keeps failing, send a report from openhop.", "Prueba otra vez. Si sigue fallando, manda un reporte desde openhop."));
    } catch (e) {
      setBtn(b, "idle");
      showNoOpenhop(b);
    }
  }

  function showNoOpenhop(b) {
    info(b, T("Open openhop", "Abre openhop"),
      T("Voice typing runs on your PC through openhop. Start openhop and try again.",
        "El dictado funciona en tu PC a través de openhop. Abre openhop y vuelve a probar."));
  }

  let pollT = 0;
  function showInstall(b, st) {
    const mb = (st && st.size_mb) || 200;
    const p = openPop(b, "<b>" + T("Voice typing", "Dictado por voz") + "</b><p>" +
      esc(T(`Talk and it's written in the chat box. It needs a one-time download (${mb} MB). After that it works offline and your voice never leaves this PC.`,
        `Hablas y se escribe en la caja del chat. Hace falta una descarga, solo la primera vez (${mb} MB). Después funciona sin internet y tu voz no sale de este PC.`)) +
      '</p><div class="ohx-bar" hidden><i></i></div><div class="ohx-small" data-x="pct" hidden></div><div class="ohx-row">' +
      btn(T("Not now", "Ahora no"), false, "close") + btn(T("Download", "Descargar"), true, "go") + "</div>");
    p.querySelector("[data-x=close]").onclick = closePop;
    const go = p.querySelector("[data-x=go]");
    const watch = () => {
      clearInterval(pollT);
      p.querySelector(".ohx-bar").hidden = false;
      p.querySelector("[data-x=pct]").hidden = false;
      go.disabled = true;
      go.textContent = T("Downloading…", "Descargando…");
      pollT = setInterval(async () => {
        let s;
        try { s = await apiJson("/voice/status"); } catch (e) { clearInterval(pollT); return; }
        const pct = s.total ? Math.floor((s.done / s.total) * 100) : 0;
        p.querySelector(".ohx-bar i").style.width = pct + "%";
        p.querySelector("[data-x=pct]").textContent = pct + "% · " + Math.round(s.done / 1e6) + " / " + Math.round(s.total / 1e6) + " MB";
        if (s.installed) {
          clearInterval(pollT);
          p.querySelector("p").textContent = T("Ready. Click the microphone and talk.", "Listo. Pulsa el micro y habla.");
          p.querySelector(".ohx-bar").hidden = true;
          p.querySelector("[data-x=pct]").hidden = true;
          p.querySelector("[data-x=close]").hidden = true;
          go.textContent = T("Done", "Hecho");
          go.disabled = false;
          go.onclick = closePop;
        } else if (!s.downloading && s.error) {
          clearInterval(pollT);
          p.querySelector("[data-x=pct]").textContent = T("The download failed. Check the connection and try again.", "La descarga ha fallado. Mira la conexión y vuelve a probar.");
          go.textContent = T("Try again", "Reintentar");
          go.disabled = false;
          go.onclick = start;
        }
      }, 700);
    };
    const start = async () => { try { await apiJson("/voice/install", { method: "POST" }); watch(); } catch (e) { showNoOpenhop(b); } };
    go.onclick = start;
    if (st && st.downloading) watch();
  }

  async function onMic(b) {
    if (rec.on) return stopRec(true);
    if (b.dataset.state === "busy") return;
    closePop();
    let st;
    try { st = await apiJson("/voice/status"); } catch (e) { return showNoOpenhop(b); }
    if (!st.installed) return showInstall(b, st);
    startRec(b);
  }

  on(document, "keydown", (e) => {
    if (!rec.on) return;
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); stopRec(false); }
    else if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); e.stopPropagation(); stopRec(true); }
  }, true);

  function addMic(actions) {
    if (actions.querySelector(".ohx-mic")) return;
    const b = document.createElement("button");
    b.type = "button";
    b.className = "ohx-mic me-1";
    // OpenCode's own icon button (same look as the "+" button next to it)
    b.setAttribute("data-component", "icon-button-v2");
    b.setAttribute("data-size", "normal");
    b.setAttribute("data-variant", "ghost-muted");
    b.classList.add("size-7", "rounded-md", "p-[6px]");
    setBtn(b, "idle");
    b.addEventListener("mousedown", (e) => e.preventDefault()); // keep the caret in the chat box
    b.addEventListener("click", (e) => { e.preventDefault(); e.stopPropagation(); onMic(b); });
    actions.insertBefore(b, actions.firstChild);
  }

  // ------------------------------------------------------------------------------------------- "Edit project" in a tab's menu
  let lastTab = null;
  on(document, "contextmenu", (e) => {
    const a = e.target.closest && e.target.closest("a[data-slot=tab-link][href*='/session/']");
    lastTab = a ? { a, at: Date.now() } : null;
  }, true);

  const waitFor = async (fn, ms = 2000) => { for (let t = 0; t < ms; t += 50) { const v = fn(); if (v) return v; await sleep(50); } return null; };

  async function editProject(tabLink) {
    document.documentElement.classList.add("ohx-hide-menus");
    try {
      // Show that chat first (the header menu with "Edit project" belongs to the chat on screen).
      tabLink.click();
      await sleep(150);
      const trig = await waitFor(() => {
        const t = document.querySelector("[data-slot=session-location-trigger]");
        return t && t.isConnected && t.getBoundingClientRect().width > 0 ? t : null;
      });
      if (!trig) return;
      await sleep(80);
      trig.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, pointerType: "mouse" }));
      const gear = await waitFor(() => {
        const u = document.querySelector("[role=menuitem] use[href='#opencode-v2-icon-settings-gear']");
        return u && u.closest("[role=menuitem]");
      }, 1500);
      if (gear) {
        gear.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, button: 0, pointerType: "mouse" }));
        gear.dispatchEvent(new PointerEvent("pointerup", { bubbles: true, button: 0, pointerType: "mouse" }));
        gear.click();
      } else {
        document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      }
    } finally {
      setTimeout(() => document.documentElement.classList.remove("ohx-hide-menus"), 150);
    }
  }

  function addTabMenuItem(menu) {
    if (!lastTab || Date.now() - lastTab.at > 2000 || menu.querySelector(".ohx-mi")) return;
    const first = menu.querySelector("[role=menuitem]");
    if (!first) return;
    const tabLink = lastTab.a;
    const mi = first.cloneNode(false);
    for (const at of ["id", "data-key", "aria-disabled", "data-highlighted"]) mi.removeAttribute(at);
    mi.classList.add("ohx-mi");
    mi.innerHTML = '<span data-slot="menu-v2-item-content">' + esc(T("Edit project", "Editar proyecto")) + "</span>";
    mi.addEventListener("pointerenter", () => mi.setAttribute("data-highlighted", ""));
    mi.addEventListener("pointerleave", () => mi.removeAttribute("data-highlighted"));
    mi.addEventListener("click", (e) => {
      e.preventDefault();
      e.stopPropagation();
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      menu.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      setTimeout(() => editProject(tabLink), 60);
    });
    const sep = menu.querySelector("[role=separator], [data-slot=menu-v2-separator]");
    if (sep) sep.parentNode.insertBefore(mi, sep);
    else menu.appendChild(mi);
  }

  // ------------------------------------------------------------------------------------------- watch the page
  function scan() {
    document.querySelectorAll("[data-component=composer] [data-slot=composer-actions]").forEach(addMic);
    document.querySelectorAll("[data-component=menu-v2-content]:not(.ohx-pop)").forEach(addTabMenuItem);
  }
  let queued = false;
  const mo = new MutationObserver(() => {
    if (queued) return;
    queued = true;
    requestAnimationFrame(() => { queued = false; try { scan(); } catch (e) {} });
  });
  mo.observe(document.documentElement, { childList: true, subtree: true });
  scan();

  window.__openhopExtras = {
    dispose() {
      mo.disconnect();
      offs.forEach((f) => f());
      if (rec.on) cleanup();
      clearInterval(pollT);
      closePop();
      style.remove();
      document.querySelectorAll(".ohx-mic,.ohx-mi").forEach((e) => e.remove());
      window.__openhopExtras = null;
    },
  };
})();
"""


def script() -> str:
    return JS.replace("__PORT__", str(PORT))


def version() -> str:
    return hashlib.sha256(script().encode("utf-8")).hexdigest()[:12]
