/* JARVIS — deep research panel in the Workflows view. */
(function () {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const t = (k) => (window.JarvisI18n ? window.JarvisI18n.t(k) : k);
  const tr = (k, vars) => (window.JarvisI18n?.tr ? window.JarvisI18n.tr(k, vars) : k);
  const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
  const toast = (msg, kind) => window.JarvisUI?.toast?.(msg, kind);

  window.JarvisI18n?.add({
    rsTitle: ["بحث معمّق", "DEEP RESEARCH"],
    rsHint: ["عدة جولات بحث وقراءة (حتى 20 صفحة)، ثم تقرير كل معلومة فيه بمرجعها. ما لا يسنده مصدر يُحذف.", "Several rounds of searching and reading (up to 20 pages), then a report where every claim cites its page. Anything a source does not support is removed."],
    rsPh: ["مثل: ما الأوراق المطلوبة لتأشيرة شنغن من الأردن وكم رسومها؟", "e.g. What documents does a Schengen visa from Jordan need, and what does it cost?"],
    rsStart: ["ابدأ البحث", "Start research"],
    rsStop: ["إيقاف", "Stop"],
    rsOpen: ["افتح التقرير", "Open report"],
    rsSaved: ["تقارير محفوظة", "Saved reports"],
    rsPages: ["{n} صفحة", "{n} pages"],
    rsRemoved: ["حُذفت {n} جملة بلا سند", "{n} unsupported sentences removed"],
    rsS_running: ["يعمل", "Running"],
    rsS_done: ["انتهى", "Done"],
    rsS_failed: ["تعذّر", "Failed"],
    rsS_cancelled: ["أُوقف", "Stopped"],
    rsClose: ["إغلاق", "Close"],
  });
  const STATE = { running: "rsS_running", done: "rsS_done", failed: "rsS_failed", cancelled: "rsS_cancelled" };
  let timer = 0;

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

  function mount() {
    const view = $("view-workflows");
    if (!view || $("researchPanel")) return;
    const panel = document.createElement("article");
    panel.className = "hud-panel";
    panel.id = "researchPanel";
    panel.style.marginBottom = "12px";
    panel.innerHTML = `
      <header class="panel-head"><h2 class="panel-title" data-rs="title"></h2></header>
      <p class="row-sub" style="margin:0 0 8px" dir="auto" data-rs="hint"></p>
      <form class="inline-form" id="researchForm">
        <input class="hud-input flex-2" id="researchInput" dir="auto" minlength="5" maxlength="600" required>
        <button class="hud-btn primary" type="submit" data-rs="start"></button>
      </form>
      <div class="list-stack" id="researchJobs" style="margin-top:8px"></div>
      <details style="margin-top:8px"><summary class="row-title" data-rs="saved"></summary>
        <div class="list-stack" id="researchSaved" style="margin-top:6px"></div></details>`;
    (view.querySelector("#startRunForm") || view.querySelector(".subview-header")).after(panel);
    $("researchForm").addEventListener("submit", async (e) => {
      e.preventDefault();
      const q = $("researchInput").value.trim();
      if (q.length < 5) return;
      try {
        await api("/api/research", { method: "POST", body: JSON.stringify({ question: q }) });
        $("researchInput").value = "";
        load();
      } catch (err) { toast(err.message, "err"); }
    });
    panel.addEventListener("click", async (e) => {
      const stop = e.target.closest("[data-rs-stop]");
      const open = e.target.closest("[data-rs-open]");
      if (stop) { await api(`/api/research/${encodeURIComponent(stop.dataset.rsStop)}/cancel`, { method: "POST" }).catch(() => {}); load(); }
      if (open) show(open.dataset.rsOpen);
    });
  }

  function labels() {
    const panel = $("researchPanel");
    if (!panel) return;
    const map = { title: "rsTitle", hint: "rsHint", start: "rsStart", saved: "rsSaved" };
    panel.querySelectorAll("[data-rs]").forEach((el) => { el.textContent = t(map[el.dataset.rs]); });
    $("researchInput").placeholder = t("rsPh");
  }

  async function show(name) {
    let doc;
    try { doc = await api(`/api/research/saved/${encodeURIComponent(name)}`); }
    catch (err) { toast(err.message, "err"); return; }
    const dlg = document.createElement("dialog");
    dlg.className = "ui-dialog";
    dlg.style.width = "min(860px, calc(100vw - 32px))";
    dlg.innerHTML = `<div dir="auto" style="white-space:pre-wrap;line-height:1.8;max-height:70vh;overflow:auto" data-body></div>
      <div class="ui-dialog-actions"><button class="hud-btn primary" type="button" data-close>${esc(t("rsClose"))}</button></div>`;
    // Plain text, with the source links made clickable (they come from search results).
    const body = dlg.querySelector("[data-body]");
    const parts = doc.text.split(/(\[[^\]]{1,160}\]\(https?:\/\/[^)\s]+\))/g);
    parts.forEach((part) => {
      const m = part.match(/^\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)$/);
      if (m) {
        const a = document.createElement("a");
        a.href = m[2]; a.textContent = m[1]; a.target = "_blank"; a.rel = "noopener noreferrer";
        body.appendChild(a);
      } else body.appendChild(document.createTextNode(part));
    });
    document.body.appendChild(dlg);
    dlg.addEventListener("close", () => dlg.remove());
    dlg.querySelector("[data-close]").addEventListener("click", () => dlg.close());
    dlg.showModal();
  }

  async function load() {
    mount();
    labels();
    clearTimeout(timer);
    let data;
    try { data = await api("/api/research"); } catch { return; }
    const jobs = data.jobs || [];
    $("researchJobs").innerHTML = jobs.map((j) => `
      <div class="row-card"><div class="row-main">
        <div class="row-title" dir="auto">${esc(j.question)}
          <span class="feed-tag ${j.state === "done" ? "ok" : j.state === "failed" ? "err" : ""}">${esc(t(STATE[j.state] || "rsS_running"))}</span></div>
        <div class="row-sub" dir="auto">${esc(j.state === "running" ? j.step : j.error || "")} · ${esc(tr("rsPages", { n: j.pages }))}${j.removed ? ` · ${esc(tr("rsRemoved", { n: j.removed }))}` : ""}</div>
      </div>
      ${j.state === "running" ? `<button class="hud-btn sm danger" type="button" data-rs-stop="${esc(j.id)}">${esc(t("rsStop"))}</button>` : ""}
      ${j.state === "done" && j.path ? `<button class="hud-btn sm primary" type="button" data-rs-open="${esc(j.path.split("/").pop())}">${esc(t("rsOpen"))}</button>` : ""}
      </div>`).join("");
    $("researchSaved").innerHTML = (data.saved || []).map((s) => `
      <div class="row-card"><div class="row-main"><div class="row-sub" dir="auto">${esc(s.name)}</div></div>
      <button class="hud-btn sm" type="button" data-rs-open="${esc(s.name)}">${esc(t("rsOpen"))}</button></div>`).join("");
    if (jobs.some((j) => j.state === "running") && document.getElementById("view-workflows")?.classList.contains("active")) {
      timer = setTimeout(load, 3000);
    }
  }

  window.JarvisResearch = { load };
})();
