/* JARVIS — your own skills (SKILL.md) and adding MCP servers, in the Tools view. */
(function () {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const t = (k) => (window.JarvisI18n ? window.JarvisI18n.t(k) : k);
  const tr = (k, vars) => (window.JarvisI18n?.tr ? window.JarvisI18n.tr(k, vars) : k);
  const lang = () => (document.documentElement.lang === "en" ? 1 : 0);
  const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
  const UI = () => window.JarvisUI || {};
  const toast = (msg, kind) => UI().toast?.(msg, kind);

  window.JarvisI18n?.add({
    skTitle: ["مهاراتي", "MY SKILLS"],
    skHint: ["علّم Jarvis برنامجًا يشغّله، أو رابطًا يتصل به، أو طريقة عمل يتبعها. أو قل له في المحادثة: «أضف مهارة تـ…».",
      "Teach Jarvis a program to run, a web address to call, or a way of working. Or just say in chat: “add a skill that…”."],
    skNew: ["+ مهارة جديدة", "+ New skill"],
    skEmpty: ["لا مهارات بعد. أضف أول واحدة.", "No skills yet. Add the first one."],
    skFolder: ["المجلد", "Folder"],
    skKind_instructions: ["تعليمات", "Instructions"],
    skKind_command: ["برنامج", "Program"],
    skKind_http: ["رابط ويب", "Web request"],
    skKindHelp_instructions: ["نص يقرؤه Jarvis حين تطابق المهمة: خطوات، أسلوب، قواعد.", "Text Jarvis reads when the task matches: steps, style, rules."],
    skKindHelp_command: ["يشغّل برنامجًا بعينه بمعطيات. اكتب المعطيات بين { } مثل {input}.", "Runs one program with arguments. Write inputs in { } like {input}."],
    skKindHelp_http: ["يتصل بعنوان ويب (n8n، Home Assistant، أي API). المفاتيح تُكتب ${NAME} وتوضع في .env.", "Calls a web address (n8n, Home Assistant, any API). Keys are written ${NAME} and live in .env."],
    skName: ["الاسم", "Name"],
    skNamePh: ["مثل compress_video", "e.g. compress_video"],
    skDesc: ["متى يستخدمها Jarvis؟", "When should Jarvis use it?"],
    skDescPh: ["مثل: يضغط ملف فيديو ليصغر حجمه", "e.g. Compresses a video file to make it smaller"],
    skKind: ["النوع", "Kind"],
    skCommand: ["الأمر", "Command"],
    skCommandPh: ["ffmpeg -i {input} -crf 28 {output}", "ffmpeg -i {input} -crf 28 {output}"],
    skParamsFound: ["المعطيات: {p}", "Inputs: {p}"],
    skMethod: ["الطريقة", "Method"],
    skUrl: ["العنوان", "URL"],
    skHeaders: ["ترويسات (سطر لكل واحدة: Name: value)", "Headers (one per line: Name: value)"],
    skBody: ["محتوى JSON (اختياري)", "JSON body (optional)"],
    skInstr: ["تعليمات لـ Jarvis (اختياري للبرامج والروابط)", "Instructions for Jarvis (optional for programs and requests)"],
    skRisk: ["قبل التشغيل", "Before running"],
    skRisk_read: ["لا يسأل (قراءة فقط)", "Never ask (read only)"],
    skRisk_safe: ["لا يسأل (آمن)", "Never ask (safe)"],
    skRisk_write: ["يسألني أولًا", "Ask me first"],
    skRisk_danger: ["موافقة على الشاشة دائمًا", "Always approve on screen"],
    skForm: ["نموذج", "Form"],
    skFile: ["ملف SKILL.md", "SKILL.md file"],
    skFileHint: ["الصق مهارة جاهزة أو عدّل الملف مباشرة.", "Paste a ready skill or edit the file directly."],
    skSave: ["حفظ", "Save"],
    skCancel: ["إلغاء", "Cancel"],
    skEdit: ["تعديل", "Edit"],
    skDelete: ["حذف", "Delete"],
    skDeleteQ: ["حذف المهارة {n}؟", "Delete the skill {n}?"],
    skSaved: ["حُفظت المهارة {n} — جاهزة الآن", "Saved {n} — ready now"],
    skDeleted: ["حُذفت المهارة", "Skill deleted"],
    skDrafts: ["مهارات مقترحة من مهام ناجحة", "Skills proposed from tasks that went well"],
    skDraftHint: ["لا تُحفظ حتى تقرأها وتقبلها. تستطيع تعديل النص قبل القبول.", "Nothing is saved until you read and accept it. You can edit the text first."],
    skAccept: ["قبول", "Accept"],
    skReject: ["رفض", "Reject"],
    skAccepted: ["حُفظت المهارة", "Skill saved"],
    skLearnedUse: ["استُخدمت {n} مرة", "used {n}×"],
    skSaved: ["توفّر {n} نداء أداة في المتوسط", "saves {n} tool calls on average"],
    skOn: ["مفعّلة", "On"],
    skBroken: ["معطوبة", "Broken"],
    skByJarvis: ["كتبها Jarvis", "Written by Jarvis"],
    skNotReady: ["غير جاهزة", "Not ready"],
    skGithub: ["تثبيت من GitHub", "Install from GitHub"],
    skGithubAsk: ["رابط مجلد المهارة على GitHub:", "Link to the skill folder on GitHub:"],
    skGithubCheck: ["راجع المهارة كاملة قبل تثبيتها. تُثبَّت عند هذا الـcommit بالضبط، كنص فقط.", "Read the whole skill before installing. It is pinned to this commit, as text only."],
    skInstall: ["تثبيت", "Install"],
    skFromGithub: ["من GitHub", "From GitHub"],
    skOutside: ["مجلد خارجي (قراءة فقط)", "Outside folder (read only)"],
    skFiles: ["الملفات", "Files"],
    mcpAddTitle: ["ربط تطبيق عبر MCP", "CONNECT AN APP (MCP)"],
    mcpAddHint: ["اختر خادمًا جاهزًا، أو الصق إعداد أي خادم MCP من صفحته (صيغة mcpServers).", "Pick a ready server, or paste any MCP server's config from its page (mcpServers format)."],
    mcpAdd: ["إضافة", "Add"],
    mcpAdded: ["أُضيف {n} — يجري الاتصال", "Added {n} — connecting"],
    mcpNeeds: ["يحتاج {p}", "Needs {p}"],
    mcpSetEnv: ["أضف {p} إلى .env", "Add {p} to .env"],
    mcpPasteTitle: ["لصق إعداد", "Paste a config"],
    mcpPastePh: ['{\n  "mcpServers": {\n    "name": { "command": "npx", "args": ["-y", "package"] }\n  }\n}', '{\n  "mcpServers": {\n    "name": { "command": "npx", "args": ["-y", "package"] }\n  }\n}'],
    mcpNamePh: ["الاسم (إن لصقت خادمًا واحدًا)", "Name (when pasting one server)"],
    mcpKeysNote: ["لا تلصق مفاتيح هنا: اكتب ${GITHUB_TOKEN} وضع القيمة في ملف .env.", "Don't paste keys here: write ${GITHUB_TOKEN} and put the value in .env."],
    mcpRemove: ["إزالة", "Remove"],
    mcpRemoveQ: ["إزالة الخادم {n}؟", "Remove the server {n}?"],
    mcpOff: ["متوقف", "Off"],
    mcpTurnOn: ["تشغيل", "Turn on"],
    mcpTurnOff: ["إيقاف", "Turn off"],
    mcpFromToml: ["من jarvis.toml", "from jarvis.toml"],
  });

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

  const KIND = { instructions: "skKind_instructions", command: "skKind_command", http: "skKind_http" };
  const KIND_HELP = { instructions: "skKindHelp_instructions", command: "skKindHelp_command", http: "skKindHelp_http" };
  const RISK = { read: "skRisk_read", safe: "skRisk_safe", write: "skRisk_write", danger: "skRisk_danger" };

  const state = { skills: null, presets: null, refresh: null };

  /* ------------------------------------------------------------ skills list */
  function renderSkills() {
    const box = $("skillsList");
    if (!box || !state.skills) return;
    const { skills = [], errors = {}, dir = "" } = state.skills;
    const rows = skills.map((s) => `
      <div class="row-card">
        <div class="row-main">
          <div class="row-title" dir="auto">
            ${esc(s.name)}
            <span class="feed-tag">${esc(t(KIND[s.kind]))}</span>
            ${s.origin === "jarvis" ? `<span class="feed-tag">${esc(t("skByJarvis"))}</span>` : ""}
            ${s.origin === "github" ? `<span class="feed-tag">${esc(t("skFromGithub"))}</span>` : ""}
            ${!s.editable ? `<span class="feed-tag" title="${esc(s.source)}">${esc(t("skOutside"))}</span>` : ""}
            ${!s.ready ? `<span class="feed-tag err" title="${esc(s.problem)}">${esc(t("skNotReady"))}</span>` : ""}
          </div>
          <div class="row-sub" dir="auto">${esc(s.description)}</div>
          ${s.problem ? `<div class="row-sub err" dir="auto">${esc(s.problem)}</div>` : ""}
          <div class="row-sub"><code>${esc(s.tool)}</code> · ${esc(t(RISK[s.risk]))}</div>
        </div>
        <div class="row-actions" style="display:flex;gap:6px;align-items:center;flex-wrap:wrap">
          <label class="row-sub" style="display:flex;gap:4px;align-items:center">
            <input type="checkbox" data-sk-toggle="${esc(s.name)}" ${s.enabled ? "checked" : ""}> ${esc(t("skOn"))}
          </label>
          ${s.editable ? `<button class="hud-btn sm" type="button" data-sk-edit="${esc(s.name)}">${esc(t("skEdit"))}</button>
          <button class="hud-btn sm danger" type="button" data-sk-del="${esc(s.name)}">${esc(t("skDelete"))}</button>` : ""}
        </div>
      </div>`);
    const broken = Object.entries(errors).map(([folder, err]) => `
      <div class="row-card"><div class="row-main">
        <div class="row-title" dir="auto">${esc(folder)} <span class="feed-tag err">${esc(t("skBroken"))}</span></div>
        <div class="row-sub err" dir="auto">${esc(err)}</div>
      </div></div>`);
    box.innerHTML = (rows.concat(broken).join("") || `<div class="muted">${esc(t("skEmpty"))}</div>`)
      + `<div class="row-sub" style="margin-top:8px" dir="ltr">${esc(t("skFolder"))}: <code>${esc(dir)}</code></div>`;
  }

  /* --------------------------------------------------- drafts from finished tasks */
  async function renderDrafts() {
    const list = $("skillsList");
    if (!list) return;
    let box = $("skillDrafts");
    if (!box) {
      box = document.createElement("div");
      box.id = "skillDrafts";
      list.parentNode.insertBefore(box, list);
    }
    let data;
    try { data = await api("/api/skills/drafts"); } catch { box.innerHTML = ""; return; }
    const learned = Object.fromEntries((data.learned || []).map((r) => [r.name, r]));
    document.querySelectorAll("[data-sk-edit]").forEach((btn) => {
      const row = learned[btn.dataset.skEdit];
      const sub = btn.closest(".row-card")?.querySelector(".row-sub");
      if (!row || !sub || sub.dataset.learned) return;
      sub.dataset.learned = "1";
      let note = tr("skLearnedUse", { n: row.uses });
      if (row.saved_calls) note += " · " + tr("skSaved", { n: row.saved_calls.toFixed(1) });
      sub.insertAdjacentHTML("beforeend", ` <span class="feed-tag">${esc(note)}</span>`);
    });
    const drafts = data.drafts || [];
    if (!drafts.length) { box.innerHTML = ""; return; }
    box.innerHTML = `<div class="row-title" style="margin:6px 0">${esc(t("skDrafts"))}</div>
      <div class="row-sub" style="margin-bottom:6px">${esc(t("skDraftHint"))}</div>` + drafts.map((d) => `
      <div class="row-card" data-draft="${esc(d.name)}">
        <div class="row-main" style="width:100%">
          <div class="row-title" dir="auto">${esc(d.name)}</div>
          <div class="row-sub" dir="auto">${esc(d.goal)}</div>
          <textarea class="hud-input" rows="8" dir="auto" style="width:100%;font-family:var(--mono,monospace)">${esc(d.text)}</textarea>
        </div>
        <div class="row-actions" style="display:flex;gap:6px">
          <button class="hud-btn sm" type="button" data-draft-ok="${esc(d.name)}">${esc(t("skAccept"))}</button>
          <button class="hud-btn sm danger" type="button" data-draft-no="${esc(d.name)}">${esc(t("skReject"))}</button>
        </div>
      </div>`).join("");
  }

  document.addEventListener("click", async (e) => {
    const el = e.target.closest("[data-draft-ok],[data-draft-no]");
    if (!el) return;
    const name = el.dataset.draftOk || el.dataset.draftNo;
    try {
      if (el.dataset.draftOk) {
        const text = el.closest("[data-draft]")?.querySelector("textarea")?.value || "";
        state.skills = await api(`/api/skills/drafts/${encodeURIComponent(name)}/accept`, { method: "POST", body: JSON.stringify({ text }) });
        renderSkills();
        toast(t("skAccepted"), "ok");
      } else {
        await api(`/api/skills/drafts/${encodeURIComponent(name)}`, { method: "DELETE" });
      }
      renderDrafts();
    } catch (err) { toast(err.message, "err"); }
  });

  /* ------------------------------------------------------------ skill editor */
  function placeholders(text) {
    return [...new Set([...String(text).matchAll(/(?<!\$)\{([A-Za-z_][A-Za-z0-9_]*)\}/g)].map((m) => m[1]))]
      .filter((p) => p !== "dir");
  }

  function headersFrom(text) {
    const out = {};
    String(text).split("\n").forEach((line) => {
      const i = line.indexOf(":");
      if (i > 0) out[line.slice(0, i).trim()] = line.slice(i + 1).trim();
    });
    return out;
  }

  function formSkill(dlg) {
    const v = (sel) => dlg.querySelector(sel)?.value ?? "";
    const kind = v("[name=kind]");
    const skill = {
      name: v("[name=name]").trim(),
      description: v("[name=description]").trim(),
      kind,
      risk: v("[name=risk]"),
      instructions: v("[name=instructions]"),
    };
    let used = [];
    if (kind === "command") {
      skill.command = v("[name=command]").trim();
      used = placeholders(skill.command);
    } else if (kind === "http") {
      const body = v("[name=body]").trim();
      let json;
      if (body) {
        try { json = JSON.parse(body); } catch (e) { throw new Error(`JSON: ${e.message}`); }
      }
      skill.request = { method: v("[name=method]"), url: v("[name=url]").trim(), headers: headersFrom(v("[name=headers]")) };
      if (json !== undefined) skill.request.json = json;
      used = placeholders(skill.request.url + " " + body + " " + v("[name=headers]"));
    }
    skill.params = Object.fromEntries(used.map((p) => [p, { type: "string", required: true }]));
    return skill;
  }

  async function openEditor(name) {
    let fileText = "";
    if (name) {
      try { fileText = (await api(`/api/skills/${encodeURIComponent(name)}/file`)).text; }
      catch (err) { toast(err.message, "err"); return; }
    }
    const dlg = document.createElement("dialog");
    dlg.className = "ui-dialog";
    dlg.style.width = "min(720px, calc(100vw - 32px))";
    const opt = (val, key) => `<option value="${val}">${esc(t(key))}</option>`;
    dlg.innerHTML = `
      <h3>${esc(name ? `${t("skEdit")}: ${name}` : t("skNew").replace("+ ", ""))}</h3>
      <div class="inline-form" role="tablist" style="margin-bottom:10px">
        <button class="hud-btn sm ${name ? "" : "primary"}" type="button" data-tab="form">${esc(t("skForm"))}</button>
        <button class="hud-btn sm ${name ? "primary" : ""}" type="button" data-tab="file">${esc(t("skFile"))}</button>
      </div>
      <form data-pane="form" class="sk-form" style="display:${name ? "none" : "grid"};gap:8px">
        <label class="row-sub">${esc(t("skName"))}<input class="hud-input" name="name" placeholder="${esc(t("skNamePh"))}" dir="ltr" autocomplete="off"></label>
        <label class="row-sub">${esc(t("skDesc"))}<input class="hud-input" name="description" placeholder="${esc(t("skDescPh"))}" dir="auto"></label>
        <label class="row-sub">${esc(t("skKind"))}
          <select class="hud-select" name="kind">${opt("command", "skKind_command")}${opt("http", "skKind_http")}${opt("instructions", "skKind_instructions")}</select>
        </label>
        <div class="row-sub" data-kind-help></div>
        <div data-for="command"><label class="row-sub">${esc(t("skCommand"))}<input class="hud-input" name="command" placeholder="${esc(t("skCommandPh"))}" dir="ltr"></label>
          <div class="row-sub" data-params></div></div>
        <div data-for="http" style="display:grid;gap:8px">
          <div class="inline-form">
            <select class="hud-select" name="method" aria-label="${esc(t("skMethod"))}">${["POST", "GET", "PUT", "PATCH", "DELETE"].map((m) => `<option>${m}</option>`).join("")}</select>
            <input class="hud-input flex-2" name="url" placeholder="https://…/webhook/{text}" dir="ltr" aria-label="${esc(t("skUrl"))}">
          </div>
          <label class="row-sub">${esc(t("skHeaders"))}<textarea class="hud-input" name="headers" rows="2" dir="ltr" placeholder="Authorization: Bearer \${MY_TOKEN}"></textarea></label>
          <label class="row-sub">${esc(t("skBody"))}<textarea class="hud-input" name="body" rows="3" dir="ltr" placeholder='{"text": "{text}"}'></textarea></label>
          <div class="row-sub" data-params></div>
        </div>
        <label class="row-sub">${esc(t("skInstr"))}<textarea class="hud-input" name="instructions" rows="4" dir="auto"></textarea></label>
        <label class="row-sub">${esc(t("skRisk"))}
          <select class="hud-select" name="risk">${opt("write", "skRisk_write")}${opt("read", "skRisk_read")}${opt("safe", "skRisk_safe")}${opt("danger", "skRisk_danger")}</select>
        </label>
      </form>
      <div data-pane="file" style="display:${name ? "block" : "none"}">
        <div class="row-sub" style="margin-bottom:6px">${esc(t("skFileHint"))}</div>
        <textarea class="hud-input" data-file rows="16" dir="ltr" spellcheck="false" style="width:100%;font-family:var(--font-mono, monospace);font-size:12.5px"></textarea>
      </div>
      <div class="err" data-err style="margin-top:8px" dir="auto"></div>
      <div class="ui-dialog-actions">
        <button class="hud-btn" type="button" data-cancel>${esc(t("skCancel"))}</button>
        <button class="hud-btn primary" type="button" data-save>${esc(t("skSave"))}</button>
      </div>`;
    document.body.appendChild(dlg);
    dlg.querySelector("[data-file]").value = fileText || `---\nname: my_skill\ndescription: \nkind: command\ncommand: [echo, "{text}"]\nparams:\n  text: {type: string, required: true}\nrisk: write\n---\n\n`;
    let mode = name ? "file" : "form";

    const sync = () => {
      const kind = dlg.querySelector("[name=kind]").value;
      dlg.querySelectorAll("[data-for]").forEach((el) => { el.style.display = el.dataset.for === kind ? (kind === "http" ? "grid" : "block") : "none"; });
      dlg.querySelector("[data-kind-help]").textContent = t(KIND_HELP[kind]);
      const src = kind === "command" ? dlg.querySelector("[name=command]").value
        : ["url", "headers", "body"].map((n) => dlg.querySelector(`[name=${n}]`).value).join(" ");
      const found = placeholders(src);
      dlg.querySelectorAll(`[data-for=${kind}] [data-params]`).forEach((el) => {
        el.textContent = found.length ? tr("skParamsFound", { p: found.map((p) => `{${p}}`).join(" ") }) : "";
      });
    };
    dlg.querySelector("form").addEventListener("input", sync);
    sync();
    dlg.querySelectorAll("[data-tab]").forEach((b) => b.addEventListener("click", () => {
      mode = b.dataset.tab;
      dlg.querySelectorAll("[data-tab]").forEach((x) => x.classList.toggle("primary", x === b));
      dlg.querySelector("[data-pane=form]").style.display = mode === "form" ? "grid" : "none";
      dlg.querySelector("[data-pane=file]").style.display = mode === "file" ? "block" : "none";
    }));
    dlg.querySelector("[data-cancel]").addEventListener("click", () => dlg.close());
    dlg.addEventListener("close", () => dlg.remove());
    dlg.querySelector("[data-save]").addEventListener("click", async (e) => {
      const btn = e.currentTarget;
      const errBox = dlg.querySelector("[data-err]");
      errBox.textContent = "";
      btn.disabled = true;
      try {
        const body = mode === "file"
          ? { text: dlg.querySelector("[data-file]").value }
          : { skill: formSkill(dlg) };
        if (name) body.original = name;
        const res = await api("/api/skills", { method: "POST", body: JSON.stringify(body) });
        state.skills = res;
        renderSkills();
        dlg.close();
        toast(tr("skSaved", { n: res.name }), "ok");
        state.refresh?.();
      } catch (err) {
        errBox.textContent = err.message;
      } finally {
        btn.disabled = false;
      }
    });
    dlg.showModal();
    (mode === "form" ? dlg.querySelector("[name=name]") : dlg.querySelector("[data-file]")).focus();
  }

  async function installFromGithub() {
    const url = await UI().promptDialog?.({ title: t("skGithub"), body: t("skGithubAsk"), value: "https://github.com/" });
    if (!url || !String(url).trim()) return;
    let shown;
    try {
      shown = await api("/api/skills/install", { method: "POST", body: JSON.stringify({ url: String(url).trim() }) });
    } catch (err) { toast(err.message, "err"); return; }
    const dlg = document.createElement("dialog");
    dlg.className = "ui-dialog";
    dlg.style.width = "min(760px, calc(100vw - 32px))";
    const files = Object.entries(shown.files).map(([n, size]) => `<span class="feed-tag" dir="ltr">${esc(n)} · ${esc(size)} B</span>`).join(" ");
    dlg.innerHTML = `
      <h3 dir="auto">${esc(shown.name)}</h3>
      <div class="row-sub" dir="auto">${esc(shown.description)}</div>
      <div class="row-sub" dir="ltr" style="margin:6px 0"><a href="${esc(shown.source)}" target="_blank" rel="noopener noreferrer">${esc(shown.source)}</a></div>
      <div class="row-sub" style="margin-bottom:6px">${esc(t("skFiles"))}: ${files}</div>
      <div class="row-sub" style="margin-bottom:6px">${esc(t("skGithubCheck"))}</div>
      <pre class="md-code" dir="ltr" style="max-height:50vh;overflow:auto;white-space:pre-wrap"></pre>
      <div class="ui-dialog-actions">
        <button class="hud-btn" type="button" data-cancel>${esc(t("skCancel"))}</button>
        <button class="hud-btn primary" type="button" data-ok>${esc(t("skInstall"))}</button>
      </div>`;
    dlg.querySelector("pre").textContent = shown.text;
    document.body.appendChild(dlg);
    dlg.addEventListener("close", () => dlg.remove());
    dlg.querySelector("[data-cancel]").addEventListener("click", () => dlg.close());
    dlg.querySelector("[data-ok]").addEventListener("click", async (e) => {
      e.currentTarget.disabled = true;
      try {
        const res = await api("/api/skills/install", { method: "POST", body: JSON.stringify({ url: String(url).trim(), commit: shown.commit, digest: shown.digest }) });
        state.skills = res;
        renderSkills();
        dlg.close();
        toast(tr("skSaved", { n: res.name }), "ok");
      } catch (err) { toast(err.message, "err"); e.currentTarget.disabled = false; }
    });
    dlg.showModal();
  }

  /* ------------------------------------------------------------ MCP */
  function renderPresets() {
    const box = $("mcpPresetList");
    if (!box || !state.presets) return;
    const L = lang();
    box.innerHTML = state.presets.presets.map((p) => {
      const warn = [
        p.missing?.length ? tr("mcpNeeds", { p: p.missing.join(", ") }) : "",
        p.unset?.length ? tr("mcpSetEnv", { p: p.unset.join(", ") }) : "",
      ].filter(Boolean).join(" · ");
      return `
      <div class="row-card">
        <div class="row-main">
          <div class="row-title" dir="auto">${esc(p.title[L])}</div>
          <div class="row-sub" dir="auto">${esc(p.about[L])}</div>
          ${warn ? `<div class="row-sub err" dir="auto">${esc(warn)}</div>` : ""}
        </div>
        <button class="hud-btn sm" type="button" data-mcp-preset="${esc(p.id)}">${esc(t("mcpAdd"))}</button>
      </div>`;
    }).join("");
  }

  async function addPreset(id) {
    const preset = state.presets.presets.find((p) => p.id === id);
    if (!preset) return;
    const values = {};
    for (const [key, label] of Object.entries(preset.inputs || {})) {
      const val = await UI().promptDialog?.({ title: preset.title[lang()], body: label[lang()], value: key === "path" ? "~/" : "" });
      if (val == null || !String(val).trim()) return;
      values[key] = String(val).trim();
    }
    await addServer({ preset: id, values });
  }

  async function addServer(body) {
    try {
      const res = await api("/api/mcp/servers", { method: "POST", body: JSON.stringify(body) });
      toast(tr("mcpAdded", { n: res.added.join(", ") }), "ok");
      state.refresh?.();
      return true;
    } catch (err) {
      toast(err.message, "err");
      return false;
    }
  }

  /* Buttons for servers added from here, inside the existing MCP servers list. */
  function decorateServers(servers) {
    const box = $("mcpServersList");
    if (!box) return;
    const cards = box.querySelectorAll(".row-card");
    (servers || []).forEach((s, i) => {
      const card = cards[i];
      if (!card || card.querySelector("[data-mcp-rm]")) return;
      const actions = document.createElement("div");
      actions.style.cssText = "display:flex;gap:6px;flex-wrap:wrap;align-items:center";
      if (s.source === "dashboard") {
        actions.innerHTML = `
          ${!s.enabled ? `<span class="feed-tag">${esc(t("mcpOff"))}</span>` : ""}
          <button class="hud-btn sm" type="button" data-mcp-toggle="${esc(s.name)}" data-on="${s.enabled ? 0 : 1}">${esc(t(s.enabled ? "mcpTurnOff" : "mcpTurnOn"))}</button>
          <button class="hud-btn sm danger" type="button" data-mcp-rm="${esc(s.name)}">${esc(t("mcpRemove"))}</button>`;
      } else {
        actions.innerHTML = `<span class="row-sub" data-mcp-rm="">${esc(t("mcpFromToml"))}</span>`;
      }
      card.appendChild(actions);
    });
  }

  /* ------------------------------------------------------------ load + events */
  async function load(mcpData, refresh) {
    if (!$("skillsList")) return;
    if (refresh) state.refresh = refresh;
    try {
      const [skills, presets] = await Promise.all([api("/api/skills"), api("/api/mcp/presets")]);
      state.skills = skills;
      state.presets = presets;
      renderSkills();
      renderPresets();
      renderDrafts();
      if (mcpData) decorateServers(mcpData.servers);
    } catch (err) {
      toast(err.message, "err");
    }
  }

  function bind() {
    document.addEventListener("click", async (e) => {
      const el = e.target.closest("[data-sk-edit],[data-sk-del],[data-mcp-preset],[data-mcp-toggle],[data-mcp-rm],#skillNewBtn,#skillGithubBtn,#mcpPasteBtn");
      if (!el) return;
      if (el.id === "skillNewBtn") return openEditor("");
      if (el.id === "skillGithubBtn") return installFromGithub();
      if (el.dataset.skEdit) return openEditor(el.dataset.skEdit);
      if (el.dataset.skDel) {
        const n = el.dataset.skDel;
        const ok = await UI().confirmDialog?.({ title: t("skDelete"), body: tr("skDeleteQ", { n }), danger: true, confirmLabel: t("skDelete") });
        if (!ok) return;
        try {
          state.skills = await api(`/api/skills/${encodeURIComponent(n)}`, { method: "DELETE" });
          renderSkills();
          toast(t("skDeleted"), "ok");
        } catch (err) { toast(err.message, "err"); }
        return;
      }
      if (el.dataset.mcpPreset) return addPreset(el.dataset.mcpPreset);
      if (el.dataset.mcpToggle) {
        try {
          await api(`/api/mcp/servers/${encodeURIComponent(el.dataset.mcpToggle)}/enabled`, { method: "POST", body: JSON.stringify({ enabled: el.dataset.on === "1" }) });
          state.refresh?.();
        } catch (err) { toast(err.message, "err"); }
        return;
      }
      if (el.dataset.mcpRm) {
        const n = el.dataset.mcpRm;
        const ok = await UI().confirmDialog?.({ title: t("mcpRemove"), body: tr("mcpRemoveQ", { n }), danger: true, confirmLabel: t("mcpRemove") });
        if (!ok) return;
        try {
          await api(`/api/mcp/servers/${encodeURIComponent(n)}`, { method: "DELETE" });
          state.refresh?.();
        } catch (err) { toast(err.message, "err"); }
        return;
      }
      if (el.id === "mcpPasteBtn") {
        const text = $("mcpPasteInput").value.trim();
        if (!text) return $("mcpPasteInput").focus();
        const ok = await addServer({ json_text: text, name: $("mcpPasteName").value.trim(), risk: $("mcpPasteRisk").value || null });
        if (ok) { $("mcpPasteInput").value = ""; $("mcpPasteName").value = ""; }
      }
    });
    document.addEventListener("change", async (e) => {
      const box = e.target.closest("[data-sk-toggle]");
      if (!box) return;
      try {
        state.skills = await api(`/api/skills/${encodeURIComponent(box.dataset.skToggle)}/enabled`, { method: "POST", body: JSON.stringify({ enabled: box.checked }) });
        renderSkills();
      } catch (err) { box.checked = !box.checked; toast(err.message, "err"); }
    });
  }

  bind();
  window.JarvisSkills = { load };
})();
