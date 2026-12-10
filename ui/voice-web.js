/* JARVIS — hold to talk through the browser's microphone (this computer or a phone).
   Audio goes to /api/voice/hear (16 kHz 16-bit mono), the text is sent as a chat
   message, and the reply is played here from /api/voice/say. */
(function () {
  "use strict";

  const t = (k) => (window.JarvisI18n ? window.JarvisI18n.t(k) : k);
  const toast = (msg, kind) => window.JarvisUI?.toast?.(msg, kind);
  window.JarvisI18n?.add({
    wvHold: ["اضغط مطولًا وتكلم", "Hold to talk"],
    wvListening: ["أسمعك… اترك الزر حين تنتهي", "Listening… release when done"],
    wvThinking: ["أكتب ما قلته…", "Writing down what you said…"],
    wvNothing: ["لم أسمع كلامًا واضحًا", "I did not catch that"],
    wvNoMic: ["الميكروفون يحتاج localhost أو HTTPS", "The microphone needs localhost or HTTPS"],
    wvDenied: ["لم يُسمح باستخدام الميكروفون", "Microphone permission was refused"],
  });

  const RATE = 16000;
  let rec = null;      // {ctx, stream, node, chunks, rate}
  let replyWanted = false;

  function token() {
    const raw = (document.querySelector('meta[name="jarvis-token"]')?.content || "").trim();
    return raw && raw !== "__JARVIS_TOKEN__" ? raw : "";
  }

  function headers(extra) {
    const h = Object.assign({}, extra || {});
    if (token()) h.Authorization = `Bearer ${token()}`;
    return h;
  }

  function toPcm16(chunks, rate) {
    const total = chunks.reduce((n, c) => n + c.length, 0);
    const all = new Float32Array(total);
    let at = 0;
    for (const c of chunks) { all.set(c, at); at += c.length; }
    const step = rate / RATE;
    const out = new Int16Array(Math.floor(total / step));
    for (let i = 0; i < out.length; i++) {
      // average the samples that fall into this output sample (a simple low-pass)
      const from = Math.floor(i * step), to = Math.min(total, Math.floor((i + 1) * step));
      let sum = 0;
      for (let j = from; j < to; j++) sum += all[j];
      const v = Math.max(-1, Math.min(1, sum / Math.max(1, to - from)));
      out[i] = v < 0 ? v * 0x8000 : v * 0x7fff;
    }
    return out;
  }

  async function start(btn) {
    if (rec) return;
    if (!navigator.mediaDevices?.getUserMedia || !window.isSecureContext) { toast(t("wvNoMic"), "err"); return; }
    let stream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true } });
    } catch { toast(t("wvDenied"), "err"); return; }
    const ctx = new AudioContext();
    const source = ctx.createMediaStreamSource(stream);
    const chunks = [];
    // ScriptProcessor is deprecated but works everywhere without a separate module file.
    const node = ctx.createScriptProcessor(4096, 1, 1);
    node.onaudioprocess = (e) => chunks.push(new Float32Array(e.inputBuffer.getChannelData(0)));
    source.connect(node);
    node.connect(ctx.destination);
    rec = { ctx, stream, node, chunks, rate: ctx.sampleRate };
    btn.classList.add("primary");
    btn.setAttribute("aria-pressed", "true");
    btn.title = t("wvListening");
  }

  async function stop(btn) {
    if (!rec) return;
    const { ctx, stream, node, chunks, rate } = rec;
    rec = null;
    btn.classList.remove("primary");
    btn.setAttribute("aria-pressed", "false");
    btn.title = t("wvHold");
    node.disconnect();
    stream.getTracks().forEach((tr) => tr.stop());
    await ctx.close().catch(() => {});
    const pcm = toPcm16(chunks, rate);
    if (pcm.length < RATE / 4) return; // under a quarter of a second: a tap, not speech
    btn.disabled = true;
    toast(t("wvThinking"));
    try {
      const res = await fetch("/api/voice/hear", { method: "POST", headers: headers({ "Content-Type": "application/octet-stream" }), body: pcm.buffer });
      const data = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(data.detail || `HTTP ${res.status}`);
      if (!data.text) { toast(t("wvNothing")); return; }
      const input = document.getElementById("chatInput");
      const form = document.getElementById("chatForm");
      if (!input || !form) return;
      document.querySelector('[data-view="chat"]')?.click();
      input.value = data.text;
      input.dispatchEvent(new Event("input"));
      replyWanted = true;
      form.requestSubmit();
    } catch (err) {
      toast(err.message, "err");
    } finally {
      btn.disabled = false;
    }
  }

  async function speak(text) {
    try {
      const res = await fetch("/api/voice/say", { method: "POST", headers: headers({ "Content-Type": "application/json" }), body: JSON.stringify({ text }) });
      if (!res.ok) return;
      const url = URL.createObjectURL(await res.blob());
      const audio = new Audio(url);
      audio.addEventListener("ended", () => URL.revokeObjectURL(url));
      await audio.play();
    } catch { /* the text is on screen anyway */ }
  }

  window.addEventListener("jarvis-event", (e) => {
    const msg = e.detail || {};
    if (msg.type === "assistant_done" && replyWanted) {
      replyWanted = false;
      if (msg.text) speak(msg.text);
    } else if (msg.type === "error" && replyWanted) {
      replyWanted = false;
    }
  });

  function mount() {
    const form = document.getElementById("chatForm");
    if (!form || document.getElementById("webMicBtn")) return;
    const btn = document.createElement("button");
    btn.type = "button";
    btn.id = "webMicBtn";
    btn.className = "hud-btn";
    btn.textContent = "🎙";
    btn.title = t("wvHold");
    btn.setAttribute("aria-label", t("wvHold"));
    btn.setAttribute("aria-pressed", "false");
    const down = (ev) => { ev.preventDefault(); start(btn); };
    const up = (ev) => { ev.preventDefault(); stop(btn); };
    btn.addEventListener("pointerdown", down);
    btn.addEventListener("pointerup", up);
    btn.addEventListener("pointerleave", () => rec && stop(btn));
    btn.addEventListener("keydown", (ev) => { if ((ev.key === " " || ev.key === "Enter") && !ev.repeat) down(ev); });
    btn.addEventListener("keyup", (ev) => { if (ev.key === " " || ev.key === "Enter") up(ev); });
    form.insertBefore(btn, form.querySelector('button[type="submit"]'));
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", mount);
  else mount();
  window.JarvisWebVoice = { toPcm16 };
})();
