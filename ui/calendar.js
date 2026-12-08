/* JARVIS — Google Calendar panel in the Calendar view. */
(function () {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const t = (k) => (window.JarvisI18n ? window.JarvisI18n.t(k) : k);
  const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
  const toast = (msg, kind) => window.JarvisUI?.toast?.(msg, kind);
  const tr = (k, vars) => (window.JarvisI18n?.tr ? window.JarvisI18n.tr(k, vars) : k);

  window.JarvisI18n?.add({
    gcalTitle: ["تقويم Google", "GOOGLE CALENDAR"],
    gcalHint: ["يقرأ Jarvis مواعيدك ليجيب «ما مواعيدي غدًا؟» ويضمها إلى موجز الصباح.", "Jarvis reads your events to answer “what's on tomorrow?” and adds them to the morning briefing."],
    gcalConnect: ["ربط التقويم", "Connect calendar"],
    gcalDisconnect: ["فصل", "Disconnect"],
    gcalConnecting: ["أكمل الدخول في نافذة Google…", "Finish signing in in the Google window…"],
    gcalNeedsId: ["أضف GOOGLE_CLIENT_ID وGOOGLE_CLIENT_SECRET إلى .env (نفس Gmail) وفعّل Google Calendar API في مشروعك.", "Add GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET to .env (same as Gmail) and enable the Google Calendar API in your project."],
    gcalReadOnly: ["قراءة فقط", "Read only"],
    gcalCanWrite: ["يمكنه إضافة وتعديل المواعيد (بعد موافقتك)", "Can add and change events (after you approve)"],
    gcalEmpty: ["لا مواعيد في هذه الفترة.", "No events in this period."],
    gcalAllDay: ["طوال اليوم", "All day"],
    gcalR_today: ["اليوم", "Today"],
    gcalR_tomorrow: ["غدًا", "Tomorrow"],
    gcalR_week: ["7 أيام", "7 days"],
    gcalDisconnectQ: ["فصل تقويم Google؟ يُلغى الإذن عند Google أيضًا.", "Disconnect Google Calendar? The permission is revoked at Google too."],
  });

  window.JarvisI18n?.add({
    dgTitle: ["موجز اليوم", "TODAY'S BRIEFING"],
    dgHint: ["مواعيدك وتذكيراتك ومهامك وبريدك والطقس في فقرة واحدة. يُبنى تلقائيًا الساعة {t} إن فعّلت [digest] enabled.", "Your events, reminders, tasks, mail and weather in one read. Built at {t} when [digest] enabled is on."],
    dgBuild: ["اكتب الموجز الآن", "Write it now"],
    dgRebuild: ["تحديث", "Refresh"],
    dgEmpty: ["لم يُكتب موجز اليوم بعد.", "No briefing yet today."],
    dgWorking: ["يكتب Jarvis الموجز…", "Jarvis is writing it…"],
    dgNothing: ["لا شيء يُذكر اليوم.", "Nothing to report today."],
    dgListen: ["▶ استمع", "▶ Listen"],
  });

  const state = { range: "week", timer: 0 };

  async function loadDigest() {
    const view = $("view-calendar");
    if (!view) return;
    let panel = $("digestPanel");
    if (!panel) {
      panel = document.createElement("article");
      panel.className = "hud-panel";
      panel.id = "digestPanel";
      panel.style.marginBottom = "12px";
      ($("gcalPanel") || view.querySelector(".subview-header")).after(panel);
    }
    let d;
    try { d = await api("/api/digest"); } catch { return; }
    const draw = (body, busy) => {
      panel.innerHTML = `
        <header class="panel-head">
          <h2 class="panel-title">${esc(t("dgTitle"))}</h2>
          <span style="display:flex;gap:6px">
            ${d.audio && !busy ? `<button class="hud-btn sm" type="button" id="dgListenBtn">${esc(t("dgListen"))}</button>` : ""}
            <button class="hud-btn sm ${d.written ? "" : "primary"}" type="button" id="dgBuildBtn" ${busy ? "disabled" : ""}>${esc(t(d.written ? "dgRebuild" : "dgBuild"))}</button>
          </span>
        </header>
        <p class="row-sub" style="margin:0 0 8px" dir="auto">${esc(tr("dgHint", { t: d.time || "07:00" }))}</p>
        <div dir="auto" style="white-space:pre-wrap;line-height:1.7;max-height:360px;overflow:auto">${body}</div>`;
      $("dgListenBtn")?.addEventListener("click", async () => {
        // The audio was made when the briefing was written: it plays at once.
        try {
          const tok = getToken();
          const res = await fetch("/api/digest/audio", { headers: tok ? { Authorization: `Bearer ${tok}` } : {} });
          if (!res.ok) throw new Error(`HTTP ${res.status}`);
          const url = URL.createObjectURL(await res.blob());
          const audio = new Audio(url);
          audio.addEventListener("ended", () => URL.revokeObjectURL(url));
          await audio.play();
        } catch (err) { toast(err.message, "err"); }
      });
      $("dgBuildBtn").addEventListener("click", async () => {
        draw(`<span class="muted">${esc(t("dgWorking"))}</span>`, true);
        try {
          const r = await api("/api/digest/build", { method: "POST" });
          d = { ...d, ...r };
          draw(r.written ? esc(r.written) : `<span class="muted">${esc(t("dgNothing"))}</span>`, false);
        } catch (err) { toast(err.message, "err"); draw(d.written ? esc(d.written) : `<span class="muted">${esc(t("dgEmpty"))}</span>`, false); }
      });
    };
    draw(d.written ? esc(d.written) : `<span class="muted">${esc(t("dgEmpty"))}</span>`, false);
  }

  function when(ev) {
    if (ev.all_day) return `${t("gcalAllDay")} · ${ev.start}`;
    const lang = document.documentElement.lang === "en" ? "en" : "ar";
    const s = new Date(ev.start), e = new Date(ev.end);
    const day = new Intl.DateTimeFormat(lang, { weekday: "short", day: "numeric", month: "short" }).format(s);
    const hm = new Intl.DateTimeFormat(lang, { hour: "numeric", minute: "2-digit" });
    return `${day} · ${hm.format(s)}–${hm.format(e)}`;
  }

  function mount() {
    const view = $("view-calendar");
    if (!view || $("gcalPanel")) return;
    const panel = document.createElement("article");
    panel.className = "hud-panel";
    panel.id = "gcalPanel";
    panel.style.marginBottom = "12px";
    view.querySelector(".subview-header").after(panel);
  }

  function render(status, events) {
    const panel = $("gcalPanel");
    if (!panel) return;
    const ranges = ["today", "tomorrow", "week"].map((r) =>
      `<option value="${r}" ${r === state.range ? "selected" : ""}>${esc(t({ today: "gcalR_today", tomorrow: "gcalR_tomorrow", week: "gcalR_week" }[r]))}</option>`).join("");
    let body = "";
    if (!status.configured) body = `<div class="row-sub" dir="auto">${esc(t("gcalNeedsId"))}</div>`;
    else if (status.connecting) body = `<div class="row-sub">${esc(t("gcalConnecting"))}</div>`;
    else if (status.connected) {
      body = (events || []).map((ev) => `
        <div class="row-card"><div class="row-main">
          <div class="row-title" dir="auto">${esc(ev.title)}</div>
          <div class="row-sub" dir="auto">${esc(when(ev))}${ev.where ? ` · ${esc(ev.where)}` : ""}</div>
        </div>${ev.link ? `<a class="hud-btn sm" style="text-decoration:none" href="${esc(ev.link)}" target="_blank" rel="noopener noreferrer">↗</a>` : ""}</div>`).join("")
        || `<div class="muted">${esc(t("gcalEmpty"))}</div>`;
    }
    panel.innerHTML = `
      <header class="panel-head">
        <h2 class="panel-title">${esc(t("gcalTitle"))}</h2>
        <span style="display:flex;gap:6px;align-items:center;flex-wrap:wrap">
          ${status.connected ? `<span class="feed-tag ${status.write ? "" : "ok"}">${esc(t(status.write ? "gcalCanWrite" : "gcalReadOnly"))}</span>
            <select class="hud-select" id="gcalRange" aria-label="${esc(t("gcalTitle"))}">${ranges}</select>
            <button class="hud-btn sm" type="button" id="gcalOff">${esc(t("gcalDisconnect"))}</button>`
          : status.configured && !status.connecting ? `<button class="hud-btn sm primary" type="button" id="gcalOn">${esc(t("gcalConnect"))}</button>` : ""}
        </span>
      </header>
      <p class="row-sub" style="margin:0 0 8px" dir="auto">${esc(t("gcalHint"))}</p>
      ${status.error ? `<div class="err" dir="auto">${esc(status.error)}</div>` : ""}
      <div class="list-stack" style="max-height:340px;overflow:auto">${body}</div>`;
    $("gcalRange")?.addEventListener("change", (e) => { state.range = e.target.value; load(); });
    $("gcalOn")?.addEventListener("click", async () => {
      const tab = window.open("", "_blank");  // inside the click, so it is not blocked
      try {
        const { url } = await api("/api/calendar/connect", { method: "POST" });
        if (tab) { tab.opener = null; tab.location = url; } else location.href = url;
        load();
      } catch (err) { tab?.close(); toast(err.message, "err"); }
    });
    $("gcalOff")?.addEventListener("click", async () => {
      const ok = await window.JarvisUI?.confirmDialog?.({ title: t("gcalDisconnect"), body: t("gcalDisconnectQ"), danger: true, confirmLabel: t("gcalDisconnect") });
      if (!ok) return;
      try { await api("/api/calendar/disconnect", { method: "POST" }); load(); }
      catch (err) { toast(err.message, "err"); }
    });
  }

  function getToken() {
    const raw = (document.querySelector('meta[name="jarvis-token"]')?.content || "").trim();
    return raw && raw !== "__JARVIS_TOKEN__" ? raw : "";
  }

  async function api(path, opts = {}) {
    const headers = Object.assign({ "Content-Type": "application/json" }, opts.headers || {});
    const tok = getToken();
    if (tok) headers.Authorization = `Bearer ${tok}`;
    const res = await fetch(path, { ...opts, headers });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(data.detail || `HTTP ${res.status}`);
    return data;
  }

  async function load() {
    mount();
    clearTimeout(state.timer);
    let status;
    try { status = await api("/api/calendar"); } catch { return; }
    if (!status.enabled) { $("gcalPanel")?.remove(); loadDigest(); return; }
    let events = [];
    if (status.connected) {
      try { events = (await api(`/api/calendar/events?range=${encodeURIComponent(state.range)}`)).events; }
      catch (err) { status.error = err.message; }
    }
    render(status, events);
    loadDigest();
    if (status.connecting) state.timer = setTimeout(load, 2500);
  }

  window.JarvisCalendar = { load };
})();
