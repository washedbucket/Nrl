// Nrl in the browser: loads an app built for wasm32, hands it a font, and draws its frames into a canvas.
// The app's wasm exports nrl_web_start plus the nrl_web_* calls from nrl/src/platform/web.rs.
//
//   import { start } from "./nrl.js";
//   start(document.querySelector("canvas"), "app.wasm", "font.ttf");
//
// Without an app, the page can draw a retained tree sent as JSON (the op grammar of src/retained.rs):
//
//   const { tree } = await start(canvas, "web.wasm", "font.ttf", { onEvent: e => console.log(e) });
//   tree.apply(JSON.stringify(ops));  tree.frame(id);
//
// Keys reach the tree with their real name and code; pointer and wheel go through the same canvas handlers.
//
// Keys and text arrive through a transparent textarea kept over the focused field's caret, so the browser's input
// method (composition, candidate window) works as in any text box.

const KEYS = {
  Backspace: 0, Delete: 1, Enter: 2, ArrowLeft: 3, ArrowRight: 4, Home: 5, End: 6, Tab: 7, Escape: 8,
  ArrowUp: 9, ArrowDown: 10, PageUp: 11, PageDown: 12,
};

export async function start(canvas, wasmUrl, fontUrl, { onEvent } = {}) {
  const [{ instance }, font] = await Promise.all([
    WebAssembly.instantiateStreaming(fetch(wasmUrl), { env: { cascade_now_ms: () => Date.now(), cascade_tz_offset_min: () => -new Date().getTimezoneOffset(), cascade_render: web => { try { localStorage.setItem("cascade-render", web ? "browser" : "native"); } catch {} if (web && canvas.dataset.web) location.assign(canvas.dataset.web); } } }),
    fetch(fontUrl).then(r => r.arrayBuffer()),
  ]);
  const x = instance.exports;
  const encoder = new TextEncoder(), decoder = new TextDecoder();
  // Ask for room first: it can grow memory, which replaces memory.buffer.
  const write = bytes => { const ptr = x.nrl_web_inbox(bytes.length); new Uint8Array(x.memory.buffer, ptr, bytes.length).set(bytes); };
  const writeText = text => write(encoder.encode(text));
  const outbox = () => new Uint8Array(x.memory.buffer, x.nrl_web_outbox(), x.nrl_web_outbox_len()).slice();
  write(new Uint8Array(font));
  if (!x.nrl_web_font()) throw new Error("Nrl could not read the font");
  x.nrl_web_start();

  const ctx = canvas.getContext("2d");
  let dirty = true;
  let treeOn = false;
  const mark = v => { if (v) dirty = true; };
  const tree = {
    apply(json) {
      writeText(json);
      if (x.nrl_web_tree_apply() !== 0) throw new Error("Nrl could not apply the tree");
      treeOn = true;
      dirty = true;
    },
    frame: id => { const p = x.nrl_web_tree_layout(id); return p ? Array.from(new Float32Array(x.memory.buffer, p, 4)) : null; },
  };
  const drain = () => {
    for (let n; treeOn && (n = x.nrl_web_tree_event()) > 0;) {
      const json = decoder.decode(new Uint8Array(x.memory.buffer, x.nrl_web_tree_out(), n).slice());
      if (onEvent) onEvent(JSON.parse(json));
    }
  };

  // The input catcher: invisible, never larger than the caret, moved there after each frame.
  const input = document.createElement("textarea");
  input.setAttribute("autocapitalize", "off");
  input.setAttribute("autocomplete", "off");
  input.spellcheck = false;
  Object.assign(input.style, { position: "fixed", opacity: "0", width: "1px", height: "1em", padding: "0", border: "0", resize: "none", pointerEvents: "none", left: "0", top: "0" });
  document.body.appendChild(input);
  const place = () => {
    if (!x.nrl_web_caret()) return;
    const [cx, cy, , ch] = new Float32Array(outbox().buffer);
    const r = canvas.getBoundingClientRect();
    Object.assign(input.style, { left: `${r.left + cx}px`, top: `${r.top + cy}px`, height: `${Math.max(ch, 1)}px` });
  };

  // Clipboard work the app asked for, answered with the async clipboard API.
  const serve = () => {
    for (let kind; (kind = x.nrl_web_request()) !== 0;) {
      if (kind === 1) navigator.clipboard?.writeText(decoder.decode(outbox())).catch(() => {});
      else if (kind === 2) navigator.clipboard?.readText().then(t => { writeText(t); mark(x.nrl_web_paste()); }).catch(() => {});
    }
  };

  const draw = now => {
    if (x.nrl_web_tick(now / 1000)) dirty = true;
    serve();
    drain();
    if (dirty) {
      dirty = false;
      const scale = Math.fround(devicePixelRatio || 1), w = Math.fround(canvas.clientWidth), h = Math.fround(canvas.clientHeight);
      const pw = Math.ceil(Math.fround(w * scale)), ph = Math.ceil(Math.fround(h * scale));
      if (canvas.width !== pw || canvas.height !== ph) { canvas.width = pw; canvas.height = ph; }
      const ptr = x.nrl_web_frame(w, h, scale);
      if (ptr) ctx.putImageData(new ImageData(new Uint8ClampedArray(x.memory.buffer, ptr, pw * ph * 4).slice(), pw, ph), 0, 0);
      place();
    }
    requestAnimationFrame(draw);
  };

  const at = e => { const r = canvas.getBoundingClientRect(); return [e.clientX - r.left, e.clientY - r.top]; };
  const mods = e => (e.shiftKey ? 1 : 0) | (e.ctrlKey ? 2 : 0) | (e.altKey ? 4 : 0) | (e.metaKey ? 8 : 0);
  let held = 0;
  const syncMods = e => { const m = mods(e); if (m !== held) { held = m; mark(x.nrl_web_modifiers(m)); } };
  const pointer = (kind, phase) => e => {
    syncMods(e);
    if (e.pointerType === "touch") mark(x.nrl_web_touch(e.pointerId, phase, ...at(e)));
    else mark(x.nrl_web_pointer(kind, ...at(e), 0));
    serve();
  };
  canvas.style.touchAction = "none";
  canvas.addEventListener("pointermove", pointer(0, 1));
  canvas.addEventListener("pointerdown", e => { e.preventDefault(); input.focus({ preventScroll: true }); canvas.setPointerCapture(e.pointerId); if (e.pointerType !== "touch") pointer(0, 1)(e); pointer(1, 0)(e); });
  canvas.addEventListener("pointerup", pointer(2, 2));
  canvas.addEventListener("pointercancel", pointer(2, 2));
  canvas.addEventListener("wheel", e => { e.preventDefault(); syncMods(e); mark(x.nrl_web_pointer(3, ...at(e), e.deltaY / 40)); }, { passive: false });

  input.addEventListener("keydown", e => {
    syncMods(e);
    if (e.isComposing) return;
    if (treeOn) {
      if (e.key in KEYS || e.key.length > 1 || e.ctrlKey || e.metaKey || e.altKey) e.preventDefault();
      writeText(`${e.key}\n${e.code}`);
      mark(x.nrl_web_tree_key(0, mods(e)));
      return;
    }
    if (e.key in KEYS) { e.preventDefault(); mark(x.nrl_web_key(KEYS[e.key])); }
    else if ((e.ctrlKey || e.metaKey || e.altKey) && e.key.length === 1) { e.preventDefault(); writeText(e.key); mark(x.nrl_web_key(13)); }
    serve();
  });
  input.addEventListener("keyup", e => {
    syncMods(e);
    if (treeOn) { writeText(`${e.key}\n${e.code}`); mark(x.nrl_web_tree_key(1, mods(e))); }
  });
  input.addEventListener("compositionupdate", e => { writeText(e.data); mark(x.nrl_web_compose([...e.data].length)); });
  input.addEventListener("compositionend", e => {
    writeText(""); mark(x.nrl_web_compose(0));
    if (e.data) { writeText(e.data); mark(x.nrl_web_text()); }
    input.value = "";
  });
  input.addEventListener("input", e => {
    if (e.isComposing) return;
    if (treeOn) { input.value = ""; return; }
    if (input.value) { writeText(input.value); mark(x.nrl_web_text()); }
    input.value = "";
  });
  input.addEventListener("paste", e => { e.preventDefault(); writeText(e.clipboardData.getData("text/plain")); mark(x.nrl_web_paste()); });
  new ResizeObserver(() => { dirty = true; }).observe(canvas);
  window.addEventListener("focus", () => mark(x.nrl_web_focus(1)));
  window.addEventListener("blur", () => mark(x.nrl_web_focus(0)));
  requestAnimationFrame(draw);
  return { instance, tree };
}
