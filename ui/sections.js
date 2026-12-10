/* JARVIS Command Center — Workspace (Files & Terminal), Council Debate, Proactive & Apps */
(function () {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const t = (k, fallback) => {
    if (window.JarvisI18n) {
      const val = window.JarvisI18n.t(k);
      if (val && val !== k) return val;
    }
    return fallback !== undefined ? fallback : k;
  };
  const tr = (k, vars) => (window.JarvisI18n?.tr ? window.JarvisI18n.tr(k, vars) : k);

  window.JarvisI18n?.add({
    // Workspace
    wsFilesTitle: ["الملفات والمجلدات", "FILES & DIRECTORY"],
    wsEditorTitle: ["عارض ومحرر الملفات", "FILE VIEWER / EDITOR"],
    wsSelectFileHint: ["اختر ملفًا من القائمة لعرضه أو تعديله.", "Select a file from the browser to view or edit."],
    wsTerminalTitle: ["منفّذ الأوامر الآمن", "SAFE COMMAND RUNNER"],
    wsTerminalEmpty: ["شغّل أمرًا بالأعلى لترى مخرجاته هنا.", "Run a command above to see output here."],
    wsUp: ["↑ أعلى", "↑ Up"],
    wsUpTitle: ["المجلد الأعلى", "Parent directory"],
    wsCwdTitle: ["مجلد المشروع", "Project folder"],
    wsHome: ["المنزل", "Home"],
    wsHiddenTitle: ["إظهار أو إخفاء الملفات المخفية", "Show or hide hidden files"],
    wsRefreshTitle: ["تحديث", "Refresh"],
    wsPathPh: ["/المسار/إلى/المجلد", "/path/to/directory"],
    wsSearchPh: ["ابحث في أسماء الملفات أو محتواها…", "Search files or text…"],
    wsSearchModeLbl: ["نوع البحث", "Search mode"],
    wsModeFiles: ["ملفات", "Files"],
    wsModeText: ["نص", "Text"],
    wsFind: ["بحث", "Find"],
    wsNew: ["+ جديد", "+ New"],
    wsReloadTitle: ["إعادة تحميل الملف", "Reload file"],
    wsContentsPh: ["محتوى الملف…", "File contents…"],
    wsClear: ["مسح", "Clear"],
    wsExecPh: ["شغّل أمرًا (مثل git status أو ls -la أو pytest)…", "Run a shell command (e.g. git status, ls -la, pytest)…"],
    wsRun: ["▶ تشغيل", "▶ Run"],
    loadingTxt: ["جارٍ التحميل…", "Loading…"],
    searchingTxt: ["جارٍ البحث…", "Searching…"],
    wsSearchHead: ["بحث ({m}): {p}", "Search ({m}): {p}"],
    noMatches: ["لا نتائج", "No matches"],
    emptyDir: ["المجلد فارغ.", "Empty directory."],
    dirWord: ["مجلد", "Directory"],
    loadingFile: ["جارٍ فتح {p}…", "Loading {p}…"],
    binaryTag: ["ملف ثنائي", "BINARY"],
    truncatedTag: ["مقتطع", "TRUNCATED"],
    binaryPreview: ["[ملف ثنائي — لا يمكن عرضه كنص]", "[Binary file — text preview unavailable]"],
    wsNeedFile: ["اختر ملفًا نصيًا أو أنشئ واحدًا أولًا.", "Select or create a text file first."],
    savedFile: ["حُفظ {n}", "Saved {n}"],
    wsNewFileTitle: ["ملف جديد", "New file"],
    wsNewFileBody: ["اكتب مسار الملف الجديد:", "Path of the new file:"],
    unsavedTag: ["(غير محفوظ)", "(unsaved)"],
    runningTxt: ["جارٍ التشغيل…", "Running…"],
    noOutput: ["(لا مخرجات)", "(no output)"],
    tagOk: ["تم", "OK"],
    tagErr: ["خطأ", "ERR"],
    tagRun: ["يعمل", "RUN"],
    // Council
    councilLaunchTitle: ["مجلس النماذج — نقاش متعدد", "MULTI-MODEL COUNCIL DEBATE"],
    councilPastRuns: ["جلسات المجلس السابقة", "PAST COUNCIL RUNS"],
    councilDetailTitle: ["الحكم والتفاصيل", "DEBATE VERDICT & DETAILS"],
    councilSelectHint: [
      "اختر جلسة سابقة لعرض المقترحات والانتقادات والحكم النهائي.",
      "Select a past council run to inspect its proposals, critiques, and final verdict.",
    ],
    councilTaskPh: [
      "اطرح سؤالًا معماريًا أو مهمة برمجية أو قرارًا لتتناقش فيه عدة نماذج…",
      "Pose a complex architecture question, code task, or decision for multiple models to debate…",
    ],
    councilModeLbl: ["نوع المجلس", "Council mode"],
    councilModeDebate: ["نقاش", "Debate"],
    councilModeProject: ["مشروع (كود وباتش)", "Project (Code & Patch)"],
    councilRoundsLbl: ["عدد الجولات", "Rounds"],
    councilCwdPh: ["مجلد العمل (اختياري)", "Working directory (optional)"],
    councilLaunch: ["⚔ ابدأ المجلس", "⚔ Launch Council"],
    councilDebating: ["يتناقش", "DEBATING"],
    councilDebatingRounds: ["يتناقش · {n} جولات", "DEBATING · {n} rounds"],
    councilWorking: ["يعمل · {w} نماذج · {r} جولات", "Running · {w} workers · {r} rounds"],
    councilStarted: ["بدأ نقاش المجلس", "Council debate started"],
    councilNeedsProvider: [
      "اربط مزوّد ذكاء واحدًا على الأقل قبل تشغيل المجلس.",
      "Connect at least one AI provider before starting the council.",
    ],
    councilNoRuns: ["لا توجد جلسات بعد.", "No council runs yet."],
    councilLoadingRun: ["جارٍ تحميل تفاصيل الجلسة…", "Loading run details…"],
    councilCheckPatch: ["فحص الباتش", "Check Patch"],
    councilApplyPatch: ["تطبيق الباتش", "Apply Patch"],
    councilApplyTitle: ["تطبيق الباتش؟", "Apply this patch?"],
    councilApplyBody: ["سيعدّل الباتش ملفات في مجلد العمل.", "The patch will change files in the working directory."],
    councilProposal: ["مقترح {i}: {n}", "Proposal {i}: {n}"],
    councilCritique: ["نقد {i}: {n}", "Critique {i}: {n}"],
    councilRoundsN: ["{n} جولات", "{n} rounds"],
    councilFinal: ["الحكم النهائي", "FINAL VERDICT"],
    councilNoVerdict: ["لم يُسجَّل حكم.", "No verdict recorded."],
    councilTranscript: ["النص الكامل للنقاش", "Full Transcript"],
    patchChecked: ["الباتش سليم", "Patch check passed"],
    patchApplied: ["طُبّق الباتش", "Patch applied"],
    patchTag: ["باتش", "PATCH"],
    councilStartTag: ["بدء", "start"],
    councilRoundN: ["الجولة {n}", "round {n}"],
    councilDoneSummary: ["✓ {r} جولات · {p} مقترحات · {s} ث", "✓ {r} rounds · {p} proposals · {s}s"],
    councilFailed: ["فشل المجلس", "Council failed"],
    // Proactive
    proactiveTitle: ["المساعد الاستباقي", "PROACTIVE ASSISTANT"],
    offTag: ["متوقف", "OFF"],
    paEnable: ["تفعيل الاستباقي", "Enable Proactive"],
    paDisable: ["إيقاف الاستباقي", "Disable Proactive"],
    paGamingOn: ["وضع الألعاب / عدم الإزعاج: مفعّل", "Gaming / DND: ON"],
    paGamingOff: ["وضع الألعاب / عدم الإزعاج: متوقف", "Gaming / DND: OFF"],
    paInterval: ["الفاصل:", "Interval:"],
    secondsShort: ["{n} ث", "{n}s"],
    paPrivacy: [
      "يقرأ عنوان النافذة النشطة فقط، وعلى هذا الجهاز فقط. متوقف حتى تفعّله.",
      "Reads only the active window title, on this machine. Off unless you turn it on.",
    ],
    paGamingAuto: ["هناك لعبة في الواجهة — الاقتراحات متوقفة تلقائيًا.", "A game is focused — suggestions are paused automatically."],
    paSuggestion: ["اقتراح استباقي", "Proactive suggestion"],
    paEnabled: ["فُعّل المساعد الاستباقي", "Proactive assistant enabled"],
    paPaused: ["أُوقف المساعد الاستباقي", "Proactive assistant paused"],
    paGamingEnabled: ["فُعّل وضع الألعاب", "Gaming / DND enabled"],
    paGamingDisabled: ["أُوقف وضع الألعاب", "Gaming / DND disabled"],
    paIntervalSet: ["الفاصل الآن {n} ث", "Interval set to {n}s"],
    offerAccepted: ["قُبل الاقتراح", "Offer accepted"],
    offerDismissed: ["تم تجاهل الاقتراح", "Offer dismissed"],
    acceptBtn: ["قبول", "Accept"],
    dismissBtn: ["تجاهل", "Dismiss"],
    // Apps
    appsTitle: ["التطبيقات المكتشفة", "DISCOVERED APPS"],
    appsRescan: ["↻ إعادة الفحص", "↻ Rescan"],
    appsFilterPh: ["ابحث في التطبيقات المثبتة…", "Filter installed apps…"],
    appsGroupLbl: ["مجموعة التطبيقات", "App group"],
    appsAllGroupsN: ["كل المجموعات ({n})", "All groups ({n})"],
    appsGranted: ["مسموح (أذونات مخصصة)", "Allowed (custom permissions)"],
    lvlOff: ["ممنوع", "Off"],
    lvlAsk: ["يسأل", "Ask"],
    lvlOpen: ["يفتح", "Open"],
    lvlControl: ["تحكم", "Control"],
    appsLevelHelp: [
      "{w}: ممنوع = مرفوض · يسأل = حسب وضع الأذونات · يفتح = يفتح دون سؤال · تحكم = يمكنه أيضًا الضغط والكتابة (لا يرسل ولا يحذف ولا يدفع أبدًا)",
      "{w}: Off = refused · Ask = per permission mode · Open = opens without asking · Control = may also press/type (never send/delete/pay)",
    ],
    appsDiscovered: ["اكتُشف {n} تطبيقًا", "Discovered {n} apps"],
    appsLaunch: ["تشغيل", "Launch"],
    appsLaunched: ["شُغّل {n}", "Launched {n}"],
    noMatchingApps: ["لا تطبيقات مطابقة.", "No matching apps."],
  });

  function esc(str) {
    if (window.JarvisViews && window.JarvisViews.esc) return window.JarvisViews.esc(str);
    return String(str ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  function formatMd(str) {
    if (window.JarvisViews && window.JarvisViews.formatMarkdown) {
      return window.JarvisViews.formatMarkdown(str);
    }
    return `<div style="white-space:pre-wrap">${esc(str)}</div>`;
  }

  function formatBytes(n) {
    const num = Number(n) || 0;
    if (num < 1024) return `${num} B`;
    if (num < 1024 * 1024) return `${(num / 1024).toFixed(1)} KB`;
    return `${(num / (1024 * 1024)).toFixed(1)} MB`;
  }

  function getToken() {
    const raw = (document.querySelector('meta[name="jarvis-token"]')?.content || "").trim();
    return raw && raw !== "__JARVIS_TOKEN__" ? raw : "";
  }

  let _api = null;
  let _toast = null;
  let _sendChat = null;
  let _openSettings = null;

  async function api(path, opts = {}) {
    if (typeof _api === "function") return _api(path, opts);
    const headers = Object.assign({ "Content-Type": "application/json" }, opts.headers || {});
    const tok = getToken();
    if (tok) headers.Authorization = `Bearer ${tok}`;
    const res = await fetch(path, { ...opts, headers });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(data.detail || `HTTP ${res.status}`);
    return data;
  }

  function toast(msg, kind = "") {
    if (typeof _toast === "function") {
      _toast(msg, kind);
      return;
    }
    const stack = $("toastStack");
    if (!stack || !msg) return;
    const el = document.createElement("div");
    el.className = "toast";
    el.textContent = String(msg);
    stack.appendChild(el);
    setTimeout(() => el.remove(), 3400);
  }

  /* =========================================================================
     1. WORKSPACE SECTION (FILES BROWSER + FILE EDITOR + TERMINAL RUNNER)
     ========================================================================= */
  const wsState = {
    mounted: false,
    cwd: "",
    home: "",
    currentPath: "",
    parentPath: "",
    showHidden: false,
    activeFile: "",
    activeBinary: false,
    cmdHistory: [],
    cmdHistIdx: -1,
    execLogs: [],
  };

  function ensureWorkspaceDom() {
    const root = $("workspaceSectionRoot");
    if (!root) return null;
    if (wsState.mounted && $("wsFileList")) return root;
    // Rebuilt after a language switch: keep what is being edited.
    const keep = $("wsFileEditor")
      ? { text: $("wsFileEditor").value, title: $("wsEditorTitle")?.textContent, meta: $("wsActiveFileMeta")?.textContent }
      : null;

    root.innerHTML = `
      <div class="split-2 ws-split">
        <!-- LEFT: DIRECTORY BROWSER & SEARCH -->
        <article class="hud-panel ws-browser-panel">
          <header class="panel-head">
            <h2 class="panel-title">${esc(t("wsFilesTitle", "FILES & DIRECTORY"))}</h2>
            <div class="row-actions">
              <button class="hud-btn sm" id="wsUpBtn" type="button" title="${esc(t("wsUpTitle"))}">${esc(t("wsUp"))}</button>
              <button class="hud-btn sm" id="wsCwdBtn" type="button" title="${esc(t("wsCwdTitle"))}">CWD</button>
              <button class="hud-btn sm" id="wsHomeBtn" type="button" title="${esc(t("wsHome"))}">${esc(t("wsHome"))}</button>
              <button class="hud-btn sm" id="wsHiddenBtn" type="button" title="${esc(t("wsHiddenTitle"))}" aria-pressed="${wsState.showHidden}">.dot</button>
              <button class="hud-btn sm" id="wsRefreshBtn" type="button" title="${esc(t("wsRefreshTitle"))}" aria-label="${esc(t("wsRefreshTitle"))}">↻</button>
            </div>
          </header>
          <form class="inline-form ws-bar" id="wsPathForm">
            <input class="hud-input" id="wsPathInput" type="text" dir="ltr" placeholder="${esc(t("wsPathPh"))}" autocomplete="off">
            <button class="hud-btn sm primary" type="submit">${esc(t("openBtn", "Open"))}</button>
          </form>
          <form class="inline-form ws-bar" id="wsSearchForm" style="margin-top:6px">
            <input class="hud-input" id="wsSearchInput" type="search" placeholder="${esc(t("wsSearchPh"))}" autocomplete="off">
            <select class="hud-select" id="wsSearchMode" aria-label="${esc(t("wsSearchModeLbl"))}">
              <option value="files">${esc(t("wsModeFiles"))}</option>
              <option value="text">${esc(t("wsModeText"))}</option>
            </select>
            <button class="hud-btn sm" type="submit">${esc(t("wsFind"))}</button>
          </form>
          <div class="list-stack ws-file-list" id="wsFileList" style="margin-top:8px"></div>
        </article>

        <!-- RIGHT: FILE VIEWER / EDITOR -->
        <article class="hud-panel ws-editor-panel">
          <header class="panel-head">
            <h2 class="panel-title" id="wsEditorTitle">${esc(t("wsEditorTitle", "FILE VIEWER / EDITOR"))}</h2>
            <div class="row-actions">
              <button class="hud-btn sm" id="wsNewFileBtn" type="button">${esc(t("wsNew"))}</button>
              <button class="hud-btn sm" id="wsCopyFileBtn" type="button">${esc(t("copyBtn", "Copy"))}</button>
              <button class="hud-btn sm" id="wsReloadFileBtn" type="button" title="${esc(t("wsReloadTitle"))}" aria-label="${esc(t("wsReloadTitle"))}">↻</button>
              <button class="hud-btn sm primary" id="wsSaveFileBtn" type="button">${esc(t("saveBtn", "Save"))}</button>
            </div>
          </header>
          <div class="row-sub" id="wsActiveFileMeta" style="margin-bottom:6px">${esc(t("wsSelectFileHint", "Select a file from the browser to view or edit."))}</div>
          <textarea class="hud-textarea ws-editor-area" id="wsFileEditor" rows="12" spellcheck="false" dir="auto" placeholder="${esc(t("wsContentsPh"))}"></textarea>
        </article>
      </div>

      <!-- BOTTOM: SAFE COMMAND RUNNER (TERMINAL) -->
      <article class="hud-panel ws-terminal-panel" style="margin-top:10px">
        <header class="panel-head">
          <h2 class="panel-title">${esc(t("wsTerminalTitle", "SAFE COMMAND RUNNER"))}</h2>
          <div class="row-actions">
            <span class="panel-meta" id="wsExecCwdBadge"></span>
            <button class="hud-btn sm" id="wsExecClearBtn" type="button">${esc(t("wsClear"))}</button>
          </div>
        </header>
        <form class="inline-form" id="wsExecForm">
          <input class="hud-input flex-2" id="wsExecInput" type="text" dir="ltr" placeholder="${esc(t("wsExecPh"))}" autocomplete="off">
          <button class="hud-btn primary" id="wsExecRunBtn" type="submit">${esc(t("wsRun"))}</button>
        </form>
        <div class="ws-exec-log" id="wsExecOutput" style="margin-top:8px"></div>
      </article>
    `;

    wsState.mounted = true;
    if (keep && wsState.activeFile) {
      $("wsFileEditor").value = keep.text;
      $("wsFileEditor").disabled = wsState.activeBinary;
      if (keep.title) $("wsEditorTitle").textContent = keep.title;
      if (keep.meta) $("wsActiveFileMeta").textContent = keep.meta;
    }

    $("wsPathForm")?.addEventListener("submit", (e) => {
      e.preventDefault();
      loadDirectory($("wsPathInput")?.value.trim() || "");
    });
    $("wsUpBtn")?.addEventListener("click", () => {
      if (wsState.parentPath) loadDirectory(wsState.parentPath);
    });
    $("wsCwdBtn")?.addEventListener("click", () => loadDirectory(wsState.cwd || ""));
    $("wsHomeBtn")?.addEventListener("click", () => loadDirectory(wsState.home || ""));
    $("wsRefreshBtn")?.addEventListener("click", () => loadDirectory(wsState.currentPath || ""));
    $("wsHiddenBtn")?.classList.toggle("primary", wsState.showHidden);
    $("wsHiddenBtn")?.addEventListener("click", () => {
      wsState.showHidden = !wsState.showHidden;
      $("wsHiddenBtn")?.classList.toggle("primary", wsState.showHidden);
      $("wsHiddenBtn")?.setAttribute("aria-pressed", String(wsState.showHidden));
      loadDirectory(wsState.currentPath || "");
    });

    $("wsSearchForm")?.addEventListener("submit", async (e) => {
      e.preventDefault();
      const pattern = $("wsSearchInput")?.value.trim() || "";
      if (!pattern) {
        loadDirectory(wsState.currentPath || "");
        return;
      }
      const mode = $("wsSearchMode")?.value || "files";
      await runFileSearch(pattern, mode);
    });

    $("wsNewFileBtn")?.addEventListener("click", async () => {
      const base = wsState.currentPath ? `${wsState.currentPath}/` : "";
      const target = window.JarvisUI
        ? await window.JarvisUI.promptDialog({ title: t("wsNewFileTitle"), body: t("wsNewFileBody"), value: `${base}untitled.txt` })
        : window.prompt(t("wsNewFileBody"), `${base}untitled.txt`);
      if (!target || !target.trim()) return;
      wsState.activeFile = target.trim();
      wsState.activeBinary = false;
      if ($("wsEditorTitle")) $("wsEditorTitle").textContent = wsState.activeFile.split("/").pop() || t("wsNewFileTitle");
      if ($("wsActiveFileMeta")) $("wsActiveFileMeta").textContent = `${wsState.activeFile} ${t("unsavedTag")}`;
      const ed = $("wsFileEditor");
      if (ed) {
        ed.disabled = false;
        ed.value = "";
        ed.focus();
      }
    });

    $("wsCopyFileBtn")?.addEventListener("click", () => {
      const ed = $("wsFileEditor");
      if (ed && window.JarvisViews?.copyText) {
        window.JarvisViews.copyText(ed.value, $("wsCopyFileBtn"));
      }
    });

    $("wsReloadFileBtn")?.addEventListener("click", () => {
      if (wsState.activeFile) openFile(wsState.activeFile);
    });

    $("wsSaveFileBtn")?.addEventListener("click", saveActiveFile);

    $("wsExecForm")?.addEventListener("submit", (e) => {
      e.preventDefault();
      runExecCommand();
    });

    $("wsExecInput")?.addEventListener("keydown", (e) => {
      if (e.key === "ArrowUp" && wsState.cmdHistory.length) {
        e.preventDefault();
        wsState.cmdHistIdx = Math.min(wsState.cmdHistory.length - 1, wsState.cmdHistIdx + 1);
        $("wsExecInput").value = wsState.cmdHistory[wsState.cmdHistory.length - 1 - wsState.cmdHistIdx] || "";
      } else if (e.key === "ArrowDown" && wsState.cmdHistIdx >= 0) {
        e.preventDefault();
        wsState.cmdHistIdx -= 1;
        $("wsExecInput").value = wsState.cmdHistIdx < 0
          ? ""
          : (wsState.cmdHistory[wsState.cmdHistory.length - 1 - wsState.cmdHistIdx] || "");
      }
    });

    $("wsExecClearBtn")?.addEventListener("click", () => {
      wsState.execLogs = [];
      renderExecLogs();
    });

    renderExecLogs();
    return root;
  }

  async function loadDirectory(path = "") {
    const listEl = $("wsFileList");
    if (listEl) listEl.innerHTML = `<div class="muted">${esc(t("loadingTxt"))}</div>`;
    try {
      const qs = new URLSearchParams();
      if (path) qs.set("path", path);
      if (wsState.showHidden) qs.set("hidden", "true");
      const data = await api(`/api/desktop/files?${qs.toString()}`);
      wsState.currentPath = data.path || "";
      wsState.parentPath = data.parent || "";
      wsState.cwd = data.cwd || wsState.cwd;
      wsState.home = data.home || wsState.home;

      if ($("wsPathInput")) $("wsPathInput").value = wsState.currentPath;
      if ($("wsExecCwdBadge")) $("wsExecCwdBadge").textContent = wsState.currentPath;
      if ($("wsUpBtn")) $("wsUpBtn").disabled = !wsState.parentPath;

      const entries = data.entries || [];
      if (!listEl) return;
      if (!entries.length) {
        listEl.innerHTML = `<div class="muted">${esc(t("emptyDir"))}</div>`;
        return;
      }

      listEl.innerHTML = entries.map((item) => `
        <button class="row-card ws-entry ${item.is_dir ? "is-dir" : "is-file"}" type="button" data-ws-path="${esc(item.path)}" data-ws-dir="${item.is_dir ? "1" : "0"}">
          <div class="row-main">
            <div class="row-title">${item.is_dir ? "📁" : "📄"} ${esc(item.name)}</div>
            <div class="row-sub">${item.is_dir ? esc(t("dirWord")) : `${formatBytes(item.size)}${item.ext ? ` • ${esc(item.ext)}` : ""}`}</div>
          </div>
        </button>
      `).join("");

      listEl.querySelectorAll(".ws-entry").forEach((btn) => {
        btn.addEventListener("click", () => {
          const p = btn.dataset.wsPath;
          if (btn.dataset.wsDir === "1") loadDirectory(p);
          else openFile(p);
        });
      });
    } catch (err) {
      if (listEl) listEl.innerHTML = `<div class="err">${esc(err.message)}</div>`;
      toast(err.message);
    }
  }

  async function runFileSearch(pattern, mode) {
    const listEl = $("wsFileList");
    if (listEl) listEl.innerHTML = `<div class="muted">${esc(t("searchingTxt"))}</div>`;
    try {
      const qs = new URLSearchParams({ pattern, mode });
      if (wsState.currentPath) qs.set("path", wsState.currentPath);
      const out = await api(`/api/desktop/search?${qs.toString()}`);
      if (!listEl) return;
      listEl.innerHTML = `
        <div class="row-card">
          <div class="row-main">
            <div class="row-title">${esc(tr("wsSearchHead", { m: t(mode === "text" ? "wsModeText" : "wsModeFiles"), p: pattern }))}</div>
            <pre class="md-code" style="margin-top:6px"><code>${esc(out.output || t("noMatches"))}</code></pre>
          </div>
        </div>
      `;
    } catch (err) {
      if (listEl) listEl.innerHTML = `<div class="err">${esc(err.message)}</div>`;
      toast(err.message);
    }
  }

  async function openFile(path) {
    const metaEl = $("wsActiveFileMeta");
    const ed = $("wsFileEditor");
    if (metaEl) metaEl.textContent = tr("loadingFile", { p: path });
    try {
      const data = await api(`/api/desktop/file?path=${encodeURIComponent(path)}`);
      wsState.activeFile = data.path || path;
      wsState.activeBinary = Boolean(data.binary);
      if ($("wsEditorTitle")) $("wsEditorTitle").textContent = data.name || path.split("/").pop() || "File";
      const flags = [];
      flags.push(formatBytes(data.size));
      if (data.binary) flags.push(t("binaryTag"));
      if (data.truncated) flags.push(t("truncatedTag"));
      if (metaEl) metaEl.textContent = `${wsState.activeFile} • ${flags.join(" • ")}`;
      if (ed) {
        if (data.binary) {
          ed.value = t("binaryPreview");
          ed.disabled = true;
        } else {
          ed.disabled = false;
          ed.value = data.content || "";
        }
      }
      if ($("wsSaveFileBtn")) $("wsSaveFileBtn").disabled = Boolean(data.binary);
    } catch (err) {
      if (metaEl) metaEl.textContent = err.message;
      toast(err.message);
    }
  }

  async function saveActiveFile() {
    if (!wsState.activeFile || wsState.activeBinary) {
      toast(t("wsNeedFile"));
      return;
    }
    const ed = $("wsFileEditor");
    const btn = $("wsSaveFileBtn");
    if (!ed) return;
    if (btn) btn.disabled = true;
    try {
      await api("/api/desktop/file", {
        method: "POST",
        body: JSON.stringify({
          path: wsState.activeFile,
          content: ed.value,
          mode: "overwrite",
        }),
      });
      toast(tr("savedFile", { n: wsState.activeFile.split("/").pop() }));
      loadDirectory(wsState.currentPath || "");
    } catch (err) {
      toast(err.message);
    } finally {
      if (btn) btn.disabled = false;
    }
  }

  async function runExecCommand() {
    const inp = $("wsExecInput");
    const btn = $("wsExecRunBtn");
    if (!inp) return;
    const command = inp.value.trim();
    if (!command) return;

    wsState.cmdHistory.push(command);
    wsState.cmdHistIdx = -1;
    inp.value = "";
    if (btn) btn.disabled = true;

    const entry = {
      command,
      cwd: wsState.currentPath || "",
      ok: null,
      output: t("runningTxt"),
      time: new Date().toLocaleTimeString(),
    };
    wsState.execLogs.unshift(entry);
    wsState.execLogs = wsState.execLogs.slice(0, 20);
    renderExecLogs();

    try {
      const res = await api("/api/desktop/exec", {
        method: "POST",
        body: JSON.stringify({
          command,
          cwd: wsState.currentPath || "",
          timeout: 60,
        }),
      });
      entry.ok = Boolean(res.ok);
      entry.output = res.output || t("noOutput");
    } catch (err) {
      entry.ok = false;
      entry.output = err.message;
    } finally {
      if (btn) btn.disabled = false;
      renderExecLogs();
    }
  }

  function renderExecLogs() {
    const out = $("wsExecOutput");
    if (!out) return;
    if (!wsState.execLogs.length) {
      out.innerHTML = `<div class="muted">${esc(t("wsTerminalEmpty", "Run a command above to see output here."))}</div>`;
      return;
    }
    out.innerHTML = wsState.execLogs.map((log) => `
      <div class="row-card" style="flex-direction:column;align-items:stretch">
        <div class="panel-head" style="margin-bottom:4px">
          <span class="row-title" style="font-family:var(--font-mono)">$ ${esc(log.command)}</span>
          <span class="feed-tag ${log.ok === true ? "ok" : log.ok === false ? "err" : "warn"}">
            ${esc(t(log.ok === true ? "tagOk" : log.ok === false ? "tagErr" : "tagRun"))} • ${esc(log.time)}
          </span>
        </div>
        <pre class="md-code"><code>${esc(log.output)}</code></pre>
      </div>
    `).join("");
  }

  async function loadWorkspace(path = "") {
    if (!ensureWorkspaceDom()) return;
    await loadDirectory(path || wsState.currentPath || "");
  }

  /* =========================================================================
     2. COUNCIL DEBATE SECTION (LAUNCH + PAST RUNS + INSPECT DETAILS)
     ========================================================================= */
  const councilState = {
    mounted: false,
    runs: [],
    selectedId: "",
    selectedDetail: null,
    running: false,
    hasProvider: true,
  };

  function ensureCouncilDom() {
    const root = $("councilSectionRoot");
    if (!root) return null;
    if (councilState.mounted && $("councilRunsList")) return root;

    root.innerHTML = `
      <form class="hud-panel stack-form" id="councilLaunchForm">
        <header class="panel-head">
          <h2 class="panel-title">${esc(t("councilLaunchTitle", "MULTI-MODEL COUNCIL DEBATE"))}</h2>
          <span class="feed-tag hidden" id="councilStatusBadge">${esc(t("councilDebating"))}</span>
        </header>
        <div class="row-sub warn hidden" id="councilProviderWarn">
          ${esc(t("councilNeedsProvider"))}
          <button class="hud-btn sm primary" type="button" id="councilConnectBtn">${esc(t("connectProvider", "Connect a provider"))}</button>
        </div>
        <textarea class="hud-textarea" id="councilTaskInput" rows="3" dir="auto" placeholder="${esc(t("councilTaskPh"))}" required></textarea>
        <div class="inline-form">
          <select class="hud-select" id="councilModeSelect" aria-label="${esc(t("councilModeLbl"))}">
            <option value="debate">${esc(t("councilModeDebate"))}</option>
            <option value="project">${esc(t("councilModeProject"))}</option>
          </select>
          <label class="row-actions" style="font-size:12px;color:var(--text-dim)">
            <span>${esc(t("councilRoundsLbl"))}</span>
            <input class="hud-input" id="councilRoundsInput" type="number" min="1" max="5" value="2" style="max-width:80px">
          </label>
          <input class="hud-input" id="councilCwdInput" type="text" dir="ltr" placeholder="${esc(t("councilCwdPh"))}">
          <button class="hud-btn primary" id="councilLaunchBtn" type="submit">${esc(t("councilLaunch"))}</button>
          <button class="hud-btn" id="councilRefreshBtn" type="button">↻ ${esc(t("refreshBtn", "Refresh"))}</button>
        </div>
        <div class="list-stack hidden" id="councilLiveLog" aria-live="polite" style="max-height:260px;overflow:auto"></div>
      </form>

      <div class="split-2" style="margin-top:10px">
        <article class="hud-panel">
          <header class="panel-head">
            <h2 class="panel-title">${esc(t("councilPastRuns", "PAST COUNCIL RUNS"))}</h2>
            <span class="panel-meta" id="councilRunsCount">0</span>
          </header>
          <div class="list-stack" id="councilRunsList"></div>
        </article>

        <article class="hud-panel">
          <header class="panel-head">
            <h2 class="panel-title">${esc(t("councilDetailTitle", "DEBATE VERDICT & DETAILS"))}</h2>
            <div class="row-actions" id="councilPatchActions"></div>
          </header>
          <div class="list-stack" id="councilRunDetail">
            <div class="muted">${esc(t("councilSelectHint", "Select a past council run to inspect its proposals, critiques, and final verdict."))}</div>
          </div>
        </article>
      </div>
    `;

    councilState.mounted = true;

    $("councilLaunchForm")?.addEventListener("submit", async (e) => {
      e.preventDefault();
      const text = $("councilTaskInput")?.value.trim() || "";
      if (!text) return;
      const mode = $("councilModeSelect")?.value || "debate";
      const roundsVal = parseInt($("councilRoundsInput")?.value || "2", 10);
      const cwd = $("councilCwdInput")?.value.trim() || "";
      const btn = $("councilLaunchBtn");
      if (btn) btn.disabled = true;
      try {
        const res = await api("/api/council", {
          method: "POST",
          body: JSON.stringify({
            text,
            mode,
            cwd,
            rounds: Number.isFinite(roundsVal) && roundsVal > 0 ? roundsVal : 2,
          }),
        });
        // "Started" is announced by the council_start event, so it never shows after a failure.
        councilState.running = true;
        updateCouncilStatusBadge(true, tr("councilWorking", { w: (res.workers || []).length, r: res.rounds }));
        if ($("councilTaskInput")) $("councilTaskInput").value = "";
      } catch (err) {
        toast(err.message, "err");
      } finally {
        if (btn) btn.disabled = !councilState.hasProvider;
      }
    });

    $("councilRefreshBtn")?.addEventListener("click", () => loadCouncil());
    $("councilConnectBtn")?.addEventListener("click", () => _openSettings?.("providers"));

    return root;
  }

  function updateCouncilStatusBadge(running, label) {
    const badge = $("councilStatusBadge");
    if (!badge) return;
    badge.classList.toggle("hidden", !running);
    badge.className = `feed-tag ${running ? "ok" : "hidden"}`;
    badge.textContent = label || t("councilDebating");
  }

  /* The council needs at least one working provider: say so before the user tries. */
  async function checkCouncilProviders() {
    try {
      const data = await api("/api/models");
      const ok = (data.providers || []).some((p) => p.configured && !p.error);
      councilState.hasProvider = ok;
      $("councilProviderWarn")?.classList.toggle("hidden", ok);
      const btn = $("councilLaunchBtn");
      if (btn && !councilState.running) btn.disabled = !ok;
    } catch {
      councilState.hasProvider = true; // unknown: let the server decide
    }
  }

  function renderCouncilRunsList() {
    const listEl = $("councilRunsList");
    const cntEl = $("councilRunsCount");
    if (cntEl) cntEl.textContent = String(councilState.runs.length);
    if (!listEl) return;
    if (!councilState.runs.length) {
      listEl.innerHTML = `<div class="muted">${esc(t("councilNoRuns"))}</div>`;
      return;
    }
    listEl.innerHTML = councilState.runs.map((r) => `
      <button class="row-card ${r.id === councilState.selectedId ? "selected" : ""}" type="button" data-council-run="${esc(r.id)}">
        <div class="row-main">
          <div class="row-title">${esc(String(r.task || r.id).slice(0, 90))}</div>
          <div class="row-sub">
            <span class="feed-tag">${esc(t(r.mode === "project" ? "councilModeProject" : "councilModeDebate"))}</span>
            ${r.has_patch ? `<span class="feed-tag ok">${esc(t("patchTag"))}</span>` : ""}
            • ${esc(tr("councilRoundsN", { n: r.rounds || 1 }))} • ${esc(tr("secondsShort", { n: Number(r.seconds || 0).toFixed(1) }))} • ${esc(window.JarvisUI ? window.JarvisUI.fmtWhen(r.created_at) : String(r.created_at || "").slice(0, 16))}
          </div>
        </div>
      </button>
    `).join("");

    listEl.querySelectorAll("[data-council-run]").forEach((btn) => {
      btn.addEventListener("click", () => inspectCouncilRun(btn.dataset.councilRun));
    });
  }

  async function inspectCouncilRun(runId) {
    councilState.selectedId = runId;
    renderCouncilRunsList();
    const detailEl = $("councilRunDetail");
    const patchActEl = $("councilPatchActions");
    if (detailEl) detailEl.innerHTML = `<div class="muted">${esc(t("councilLoadingRun"))}</div>`;
    if (patchActEl) patchActEl.innerHTML = "";

    try {
      const d = await api(`/api/council/runs/${encodeURIComponent(runId)}`);
      councilState.selectedDetail = d;

      if (patchActEl && d.has_patch) {
        patchActEl.innerHTML = `
          <button class="hud-btn sm" type="button" id="councilCheckPatchBtn">${esc(t("councilCheckPatch"))}</button>
          <button class="hud-btn sm primary" type="button" id="councilApplyPatchBtn">${esc(t("councilApplyPatch"))}</button>
        `;
        $("councilCheckPatchBtn")?.addEventListener("click", () => applyCouncilPatch(runId, true));
        $("councilApplyPatchBtn")?.addEventListener("click", () => applyCouncilPatch(runId, false));
      }

      const proposals = Array.isArray(d.proposals) ? d.proposals : [];
      const critiques = Array.isArray(d.critiques) ? d.critiques : [];

      const proposalsHtml = proposals.length
        ? proposals.map((p, i) => `
            <details class="row-card" style="flex-direction:column;align-items:stretch">
              <summary class="row-title" style="cursor:pointer">${esc(tr("councilProposal", { i: i + 1, n: p.member || p.model || "" }))}</summary>
              <div style="margin-top:6px">${formatMd(p.content || p.text || p.proposal || "")}</div>
              ${p.diff ? `<pre class="md-code" style="margin-top:6px"><code>${esc(p.diff)}</code></pre>` : ""}
            </details>
          `).join("")
        : "";

      const critiquesHtml = critiques.length
        ? critiques.map((c, i) => `
            <details class="row-card" style="flex-direction:column;align-items:stretch">
              <summary class="row-title" style="cursor:pointer">${esc(tr("councilCritique", { i: i + 1, n: c.member || c.critic || c.model || "" }))}</summary>
              <div style="margin-top:6px">${formatMd(c.content || c.text || c.critique || "")}</div>
            </details>
          `).join("")
        : "";

      if (detailEl) {
        detailEl.innerHTML = `
          <div class="row-card" style="flex-direction:column;align-items:stretch">
            <div class="row-title">${esc(d.task || "")}</div>
            <div class="row-sub">${esc(t(d.mode === "project" ? "councilModeProject" : "councilModeDebate"))} • ${esc(tr("councilRoundsN", { n: d.rounds || 1 }))} • ${esc(tr("secondsShort", { n: Number(d.seconds || 0).toFixed(1) }))} ${d.cwd ? `• ${esc(d.cwd)}` : ""}</div>
          </div>
          <div class="row-card" style="flex-direction:column;align-items:stretch">
            <div class="panel-label" style="margin-bottom:6px">${esc(t("councilFinal"))}</div>
            <div class="msg-body">${formatMd(d.final || t("councilNoVerdict"))}</div>
          </div>
          ${proposalsHtml}
          ${critiquesHtml}
          ${d.transcript ? `
            <details class="row-card" style="flex-direction:column;align-items:stretch">
              <summary class="row-title" style="cursor:pointer">${esc(t("councilTranscript"))}</summary>
              <pre class="md-code" style="margin-top:6px"><code>${esc(d.transcript)}</code></pre>
            </details>
          ` : ""}
        `;
      }
    } catch (err) {
      if (detailEl) detailEl.innerHTML = `<div class="err">${esc(err.message)}</div>`;
      toast(err.message);
    }
  }

  async function applyCouncilPatch(runId, checkOnly) {
    if (!checkOnly && window.JarvisUI) {
      const ok = await window.JarvisUI.confirmDialog({
        title: t("councilApplyTitle"),
        body: t("councilApplyBody"),
        confirmLabel: t("councilApplyPatch"),
      });
      if (!ok) return;
    }
    try {
      const res = await api(`/api/council/runs/${encodeURIComponent(runId)}/apply`, {
        method: "POST",
        body: JSON.stringify({ check_only: Boolean(checkOnly) }),
      });
      toast(res.output || t(checkOnly ? "patchChecked" : "patchApplied"));
    } catch (err) {
      toast(err.message);
    }
  }

  async function loadCouncil() {
    if (!ensureCouncilDom()) return;
    checkCouncilProviders();
    try {
      const data = await api("/api/council/runs?limit=30");
      councilState.runs = data.runs || [];
      renderCouncilRunsList();
      if (councilState.running) updateCouncilStatusBadge(true);
    } catch (err) {
      const listEl = $("councilRunsList");
      if (listEl) listEl.innerHTML = `<div class="muted">${esc(err.message)}</div>`;
    }
  }

  function councilLog(html, reset = false) {
    const log = $("councilLiveLog");
    if (!log) return;
    if (reset) log.innerHTML = "";
    log.classList.remove("hidden");
    log.insertAdjacentHTML("beforeend", html);
    while (log.children.length > 60) log.firstElementChild.remove();
    log.scrollTop = log.scrollHeight;
  }

  function handleCouncilEvent(msg) {
    if (!msg || !msg.type) return;
    const type = msg.type;
    if (type === "council_start") {
      councilState.running = true;
      updateCouncilStatusBadge(true, tr("councilDebatingRounds", { n: msg.rounds || "?" }));
      councilLog(`<div class="row-sub"><span class="feed-tag ok">${esc(t("councilStartTag"))}</span> ${esc(String(msg.task || "").slice(0, 200))}</div>`, true);
      toast(t("councilStarted"));
    } else if (type === "council_phase") {
      updateCouncilStatusBadge(true, `${msg.label || String(msg.phase || "").toUpperCase()} · ${tr("councilRoundN", { n: msg.round || 1 })}`);
      councilLog(`<div class="row-sub"><span class="feed-tag">${esc(msg.phase)}</span> ${esc(msg.label || "")} · ${esc(tr("councilRoundN", { n: msg.round || 1 }))}</div>`);
    } else if (type === "council_turn") {
      councilLog(`<div class="row-sub muted">… ${esc(msg.member || "")} (${esc(msg.model || "")}) · ${esc(msg.role || "")}</div>`);
    } else if (type === "council_message") {
      const text = String(msg.content || "");
      councilLog(`<div class="row-card"><div class="row-main">
        <div class="row-title">${esc(msg.label || msg.role || "")} · ${esc(msg.member || "")} <span class="muted">${esc(msg.model || "")}</span></div>
        <div class="row-sub" dir="auto">${esc(text.slice(0, 600))}${text.length > 600 ? "…" : ""}</div>
      </div></div>`);
    } else if (type === "council_error") {
      councilState.running = false;
      updateCouncilStatusBadge(false);
      const friendly = window.JarvisUI ? window.JarvisUI.friendlyError(msg.message || "") : msg.message;
      councilLog(`<div class="row-sub err">✕ ${esc(friendly || t("councilFailed"))}</div>`);
      // Same text as the generic "error" toast, so the toast dedupe shows it once.
      toast(friendly || t("councilFailed"), "err");
      if (councilState.mounted) loadCouncil();
    } else if (type === "council_done" || type === "council_end") {
      councilState.running = false;
      updateCouncilStatusBadge(false);
      councilLog(`<div class="row-sub ok">${esc(tr("councilDoneSummary", { r: msg.rounds || "", p: msg.proposals || 0, s: Math.round(msg.seconds || 0) }))}</div>`);
      if (councilState.mounted) {
        loadCouncil().then(() => { if (msg.run_id) inspectCouncilRun(msg.run_id); });
      }
    }
  }

  /* =========================================================================
     3. PROACTIVE ASSISTANT & DISCOVERED APPS SECTION
     ========================================================================= */
  const paState = {
    mountedProactive: false,
    mountedApps: false,
    proactive: null,
    apps: [],
    appsQuery: "",
    appsGroup: "all",
  };

  function getProactiveRoot() {
    if ($("proactiveSectionRoot")) return $("proactiveSectionRoot");
    const combined = $("proactiveAppsSectionRoot");
    if (!combined) return null;
    if (!$("paProactiveWrap")) {
      combined.innerHTML = `
        <div id="paProactiveWrap"></div>
        <div id="paAppsWrap" style="margin-top:10px"></div>
      `;
    }
    return $("paProactiveWrap");
  }

  function getAppsRoot() {
    if ($("appsSectionRoot")) return $("appsSectionRoot");
    const combined = $("proactiveAppsSectionRoot");
    if (!combined) return null;
    if (!$("paAppsWrap")) {
      combined.innerHTML = `
        <div id="paProactiveWrap"></div>
        <div id="paAppsWrap" style="margin-top:10px"></div>
      `;
    }
    return $("paAppsWrap");
  }

  function renderProactivePanel(data) {
    const root = getProactiveRoot();
    if (!root) return;
    paState.proactive = data;
    const enabled = Boolean(data && data.enabled);
    // `gaming` also turns on by itself when a game is focused; the button controls the manual switch.
    const gamingManual = Boolean(data && data.gaming_manual);
    const gamingAuto = Boolean(data && data.gaming) && !gamingManual;
    const interval = Number((data && data.interval) || 60);
    const intervals = [30, 60, 120];
    const offer = data && data.offer;

    root.innerHTML = `
      <article class="hud-panel">
        <header class="panel-head">
          <h2 class="panel-title">${esc(t("proactiveTitle", "PROACTIVE ASSISTANT"))}</h2>
          <span class="feed-tag ${enabled ? "ok" : ""}">${esc(enabled ? t("active", "Active") : t("offTag"))}</span>
        </header>
        <div class="inline-form">
          <button class="hud-btn ${enabled ? "primary" : ""}" id="paToggleEnabledBtn" type="button" aria-pressed="${enabled}">
            ${esc(t(enabled ? "paDisable" : "paEnable"))}
          </button>
          <button class="hud-btn ${gamingManual ? "warn" : ""}" id="paToggleGamingBtn" type="button" aria-pressed="${gamingManual}">
            ${esc(t(gamingManual ? "paGamingOn" : "paGamingOff"))}
          </button>
          <label class="row-actions" style="font-size:12px;color:var(--text-dim)">
            <span>${esc(t("paInterval"))}</span>
            <select class="hud-select" id="paIntervalSelect" ${enabled ? "" : "disabled"}>
              ${intervals.map((s) => `<option value="${s}" ${s === interval ? "selected" : ""}>${esc(tr("secondsShort", { n: s }))}</option>`).join("")}
            </select>
          </label>
        </div>
        <p class="row-sub muted" style="margin-top:6px">${esc(t("paPrivacy"))}</p>
        ${gamingAuto ? `<p class="row-sub warn">${esc(t("paGamingAuto"))}</p>` : ""}
        ${offer ? `
          <div class="row-card" style="margin-top:10px;border-color:var(--cyan)">
            <div class="row-main">
              <div class="row-title">${esc(offer.title || offer.text || offer.message || t("paSuggestion"))}</div>
              <div class="row-sub">${esc(offer.detail || offer.kind || "")}</div>
            </div>
            <div class="row-actions">
              <button class="hud-btn sm primary" type="button" id="paOfferAcceptBtn" data-offer-id="${esc(offer.id)}">${esc(t("acceptBtn"))}</button>
              <button class="hud-btn sm danger" type="button" id="paOfferDismissBtn" data-offer-id="${esc(offer.id)}">${esc(t("dismissBtn"))}</button>
            </div>
          </div>
        ` : ""}
      </article>
    `;

    $("paToggleEnabledBtn")?.addEventListener("click", async () => {
      try {
        const next = await api("/api/proactive", {
          method: "POST",
          body: JSON.stringify({ enabled: !enabled }),
        });
        renderProactivePanel(next);
        toast(t(next.enabled ? "paEnabled" : "paPaused"));
      } catch (err) {
        toast(err.message);
      }
    });

    $("paToggleGamingBtn")?.addEventListener("click", async () => {
      try {
        const next = await api("/api/proactive", {
          method: "POST",
          body: JSON.stringify({ gaming: !gamingManual }),
        });
        renderProactivePanel(next);
        toast(t(next.gaming ? "paGamingEnabled" : "paGamingDisabled"));
      } catch (err) {
        toast(err.message);
      }
    });

    $("paIntervalSelect")?.addEventListener("change", async (e) => {
      const val = parseInt(e.target.value || "60", 10);
      if (!intervals.includes(val)) return;
      try {
        const next = await api("/api/proactive", {
          method: "POST",
          body: JSON.stringify({ interval: val }),
        });
        renderProactivePanel(next);
        toast(tr("paIntervalSet", { n: val }));
      } catch (err) {
        toast(err.message);
      }
    });

    $("paOfferAcceptBtn")?.addEventListener("click", async (e) => {
      const id = e.currentTarget.dataset.offerId;
      try {
        const res = await api(`/api/proactive/offers/${encodeURIComponent(id)}`, {
          method: "POST",
          body: JSON.stringify({ accept: true }),
        });
        // The accepted action is what the assistant should now do.
        if (res && res.action && typeof _sendChat === "function") _sendChat(res.action);
        toast(t("offerAccepted"));
        loadProactive();
      } catch (err) {
        toast(err.message);
      }
    });

    $("paOfferDismissBtn")?.addEventListener("click", async (e) => {
      const id = e.currentTarget.dataset.offerId;
      try {
        await api(`/api/proactive/offers/${encodeURIComponent(id)}`, {
          method: "POST",
          body: JSON.stringify({ accept: false }),
        });
        toast(t("offerDismissed"));
        loadProactive();
      } catch (err) {
        toast(err.message);
      }
    });
  }

  function ensureAppsDom() {
    const root = getAppsRoot();
    if (!root) return null;
    if (paState.mountedApps && $("appsGrid")) return root;

    root.innerHTML = `
      <article class="hud-panel">
        <header class="panel-head">
          <h2 class="panel-title">${esc(t("appsTitle", "DISCOVERED APPS"))}</h2>
          <div class="row-actions">
            <span class="panel-meta" id="appsTotalBadge">0</span>
            <button class="hud-btn sm" id="appsRescanBtn" type="button">${esc(t("appsRescan"))}</button>
          </div>
        </header>
        <div class="inline-form" style="margin-bottom:8px">
          <input class="hud-input flex-2" id="appsSearchInput" type="search" placeholder="${esc(t("appsFilterPh"))}" autocomplete="off" value="${esc(paState.appsQuery)}">
          <select class="hud-select" id="appsGroupSelect" aria-label="${esc(t("appsGroupLbl"))}">
            <option value="all">${esc(tr("appsAllGroupsN", { n: paState.apps.length }))}</option>
          </select>
        </div>
        <div class="cards-grid" id="appsGrid"></div>
      </article>
    `;

    paState.mountedApps = true;

    let searchTimer = 0;
    $("appsSearchInput")?.addEventListener("input", (e) => {
      const raw = e.target.value.trim();
      paState.appsQuery = raw.toLowerCase();
      renderAppsGrid();
      clearTimeout(searchTimer);
      if (!raw) return;
      // The server knows Arabic names and spellings (e.g. «ديسكورد» → Discord).
      searchTimer = setTimeout(async () => {
        try {
          const { ids } = await api(`/api/apps/search?q=${encodeURIComponent(raw)}`);
          if ($("appsSearchInput")?.value.trim() === raw) {
            paState.appsRanked = ids || [];
            paState.appsRankedQuery = raw.toLowerCase();
            renderAppsGrid();
          }
        } catch {
          /* the plain filter stays */
        }
      }, 220);
    });

    $("appsGroupSelect")?.addEventListener("change", (e) => {
      paState.appsGroup = e.target.value;
      renderAppsGrid();
    });

    $("appsRescanBtn")?.addEventListener("click", async () => {
      const btn = $("appsRescanBtn");
      if (btn) btn.disabled = true;
      try {
        const data = await api("/api/apps/rescan", { method: "POST", body: "{}" });
        paState.apps = data.apps || [];
        populateAppGroups();
        renderAppsGrid();
        toast(tr("appsDiscovered", { n: paState.apps.length }));
      } catch (err) {
        toast(err.message);
      } finally {
        if (btn) btn.disabled = false;
      }
    });

    return root;
  }

  function populateAppGroups() {
    const sel = $("appsGroupSelect");
    if (!sel) return;
    const groups = Array.from(new Set(paState.apps.map((a) => a.group).filter(Boolean))).sort();
    sel.innerHTML = `<option value="all">${esc(tr("appsAllGroupsN", { n: paState.apps.length }))}</option>` +
      `<option value="granted">${esc(t("appsGranted"))}</option>` +
      groups.map((g) => `<option value="${esc(g)}">${esc(g)}</option>`).join("");
    sel.value = groups.includes(paState.appsGroup) || paState.appsGroup === "granted" ? paState.appsGroup : "all";
  }

  const LEVEL_KEYS = { off: "lvlOff", ask: "lvlAsk", open: "lvlOpen", control: "lvlControl" };
  const levelLabel = (c) => (LEVEL_KEYS[c] ? t(LEVEL_KEYS[c]) : c);

  function levelPicker(app, agent) {
    const choices = (app.choices && app.choices[agent]) || [];
    const level = (app.levels && app.levels[agent]) || "";
    if (!choices.length) return "";
    const who = agent === "jarvis" ? "Jarvis" : "Hermes";
    return `<label class="row-sub" title="${esc(tr("appsLevelHelp", { w: who }))}">
      ${who}
      <select class="hud-select" data-app-level="${agent}:${esc(app.id)}" aria-label="${who} — ${esc(app.name || app.id)}">
        ${choices.map((c) => `<option value="${esc(c)}" ${c === level ? "selected" : ""}>${esc(levelLabel(c))}</option>`).join("")}
      </select></label>`;
  }

  function renderAppsGrid() {
    const grid = $("appsGrid");
    const badge = $("appsTotalBadge");
    if (!grid) return;
    const q = paState.appsQuery;
    const grp = paState.appsGroup;
    const ranked = paState.appsRanked && paState.appsRankedQuery === q ? paState.appsRanked : null;
    const order = ranked ? new Map(ranked.map((id, i) => [id, i])) : null;
    const filtered = paState.apps.filter((a) => {
      if (grp === "granted") {
        const lv = a.levels || {};
        if ((lv.jarvis || "ask") === "ask" && (lv.hermes || "off") === "off") return false;
      } else if (grp !== "all" && a.group !== grp) return false;
      if (!q) return true;
      if (order && order.has(a.id)) return true;
      const hay = `${a.name || ""} ${a.name_ar || ""} ${a.comment || ""} ${a.id || ""} ${(a.aliases || []).join(" ")}`.toLowerCase();
      return hay.includes(q);
    });
    if (order) {
      filtered.sort((a, b) => (order.has(a.id) ? order.get(a.id) : 1e6) - (order.has(b.id) ? order.get(b.id) : 1e6));
    }

    if (badge) badge.textContent = `${filtered.length} / ${paState.apps.length}`;
    if (!filtered.length) {
      grid.innerHTML = `<div class="muted">${esc(t("noMatchingApps"))}</div>`;
      return;
    }

    grid.innerHTML = filtered.slice(0, 80).map((a) => `
      <div class="row-card app-card">
        <div class="row-main">
          <div class="row-title">${esc(a.name || a.id)} ${a.name_ar && a.name_ar !== a.name ? `<span class="muted">(${esc(a.name_ar)})</span>` : ""}</div>
          <div class="row-sub">${esc(a.group || a.kind || "app")}${a.comment ? ` • ${esc(String(a.comment).slice(0, 64))}` : ""}</div>
        </div>
        <div class="row-actions">
          ${levelPicker(a, "jarvis")}
          ${levelPicker(a, "hermes")}
          <button class="hud-btn sm primary" type="button" data-launch-app="${esc(a.id)}">${esc(t("appsLaunch"))}</button>
        </div>
      </div>
    `).join("");

    grid.querySelectorAll("select[data-app-level]").forEach((sel) => {
      sel.addEventListener("change", async () => {
        const [agent, id] = sel.dataset.appLevel.split(":");
        sel.disabled = true;
        try {
          const out = await api("/api/apps/levels", {
            method: "POST",
            body: JSON.stringify({ ids: [id], agent, level: sel.value }),
          });
          if (out && out.apps) paState.apps = out.apps;
          toast(`${agent === "jarvis" ? "Jarvis" : "Hermes"} → ${levelLabel(sel.value)}`);
        } catch (err) {
          toast(err.message);
        }
        renderAppsGrid();
      });
    });

    grid.querySelectorAll("[data-launch-app]").forEach((btn) => {
      btn.addEventListener("click", async () => {
        const id = btn.dataset.launchApp;
        btn.disabled = true;
        try {
          const res = await api(`/api/apps/${encodeURIComponent(id)}/open`, { method: "POST", body: "{}" });
          toast(res.result || tr("appsLaunched", { n: id }));
        } catch (err) {
          toast(err.message);
        } finally {
          btn.disabled = false;
        }
      });
    });
  }

  async function loadProactive() {
    if (!getProactiveRoot()) return;
    try {
      const data = await api("/api/proactive");
      renderProactivePanel(data);
    } catch (err) {
      toast(err.message);
    }
  }

  async function loadApps() {
    if (!ensureAppsDom()) return;
    try {
      const data = await api("/api/apps");
      paState.apps = data.apps || [];
      populateAppGroups();
      renderAppsGrid();
    } catch (err) {
      const grid = $("appsGrid");
      if (grid) grid.innerHTML = `<div class="err">${esc(err.message)}</div>`;
    }
  }

  async function loadProactiveApps() {
    await Promise.allSettled([loadProactive(), loadApps()]);
  }

  function init(opts = {}) {
    if (opts.api) _api = opts.api;
    if (opts.toast) _toast = opts.toast;
    if (opts.sendChat) _sendChat = opts.sendChat;
    if (opts.openSettings) _openSettings = opts.openSettings;
    // Generated sections are rebuilt in the new language the next time they load.
    window.addEventListener("jarvis:lang", () => {
      wsState.mounted = false;
      councilState.mounted = false;
      paState.mountedApps = false;
    });
  }

  window.JarvisSections = {
    init,
    loadWorkspace,
    loadCouncil,
    handleCouncilEvent,
    loadProactive,
    loadApps,
    loadProactiveApps,
  };
})();
