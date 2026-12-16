/* JARVIS Command Center — Lightweight Core Controller (Zero WebGL / Low-CPU) */
(function () {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const t = (k) => (window.JarvisI18n ? window.JarvisI18n.t(k) : k);
  const V = window.JarvisViews;

  const TOKEN = (document.querySelector('meta[name="jarvis-token"]')?.content || "").trim();

  const state = {
    view: "overview",
    sysState: "idle",
    model: "",
    permissions: "balanced",
    voiceActive: false,
    voiceBooting: false,
    autoSpeak: false,
    attachScreen: false,
    attachments: [],
    incognito: false,
    messages: [],
    streaming: "",
    activity: [],
    pendingConfirmations: [],
    modelsData: null,
    tasks: [],
    reminders: [],
    agents: [],
    memoryFacts: [],
    memoryGraph: null,
    conversations: null,
    notes: [],
    toolsData: null,
    auditData: null,
    mcpData: null,
    modesData: null,
    runsData: null,
    profileData: null,
    toolCallsCount: 0,
  };

  function UI() {
    return window.JarvisUI;
  }

  function toast(msg, kind = "", opts = {}) {
    return window.JarvisUI?.toast(msg, kind, opts);
  }

  async function api(path, opts = {}) {
    const headers = Object.assign({ "Content-Type": "application/json" }, opts.headers || {});
    if (TOKEN && TOKEN !== "__JARVIS_TOKEN__") {
      headers.Authorization = `Bearer ${TOKEN}`;
    }
    let res;
    try {
      res = await fetch(path, { ...opts, headers });
    } catch (err) {
      throw new Error(window.JarvisUI?.friendlyError(err) || String(err));
    }
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      const raw = typeof data.detail === "string" ? data.detail : `HTTP ${res.status}`;
      const err = new Error(window.JarvisUI?.friendlyError(raw) || raw);
      err.raw = raw;
      err.status = res.status;
      throw err;
    }
    return data;
  }

  /* ==================== CLOCK & TELEMETRY (VISIBILITY-AWARE) ==================== */
  function updateClock() {
    if (document.hidden) return;
    const now = new Date();
    const locale = window.JarvisI18n?.lang === "ar" ? "ar-SA" : "en-GB";
    const dateEl = $("clockDate");
    const timeEl = $("clockTime");
    if (dateEl) {
      dateEl.textContent = now.toLocaleDateString(locale, {
        weekday: "long",
        day: "numeric",
        month: "long",
        year: "numeric",
      });
    }
    if (timeEl) {
      timeEl.textContent = now.toLocaleTimeString("en-US", {
        hour: "2-digit",
        minute: "2-digit",
        second: "2-digit",
        hour12: true,
      }).toLowerCase();
    }
  }

  async function pollResources() {
    if (document.hidden) return;
    try {
      const res = await api("/api/system/resources");
      V.renderResources(res);
    } catch {
      /* silent */
    }
  }

  /* ==================== NAVIGATION ==================== */
  function switchView(viewName) {
    if (viewName === "approvals") {
      openSettings("approvals");
      return;
    }
    state.view = viewName;
    document.querySelectorAll(".view").forEach((v) => {
      v.classList.toggle("active", v.dataset.viewPanel === viewName);
    });
    document.querySelectorAll(".nav-item").forEach((btn) => {
      const on = btn.dataset.view === viewName;
      btn.classList.toggle("active", on);
      if (on) btn.setAttribute("aria-current", "page");
      else btn.removeAttribute("aria-current");
    });
    $("sidebar")?.classList.remove("open");
    window.JarvisExtras?.onViewChange(viewName);
    window.JarvisDesk?.onViewChange(viewName);
    window.JarvisStudio?.onViewChange(viewName);
    window.JarvisGames?.onViewChange(viewName);
    loadViewData(viewName);
  }

  async function refreshConversations(query = "") {
    const qs = query ? `?q=${encodeURIComponent(query)}` : "";
    state.conversations = await api(`/api/conversations${qs}`);
    if ($("convBadge")) {
      $("convBadge").textContent = String((state.conversations.conversations || []).length);
    }
    V.renderConversations(state.conversations, {
      onActivate: activateConversation,
      onDelete: deleteConversation,
      onRefresh: () => refreshConversations($("convSearchInput")?.value || ""),
    });
  }

  function auditQuery() {
    const params = new URLSearchParams({ limit: "50" });
    const q = $("auditSearchInput")?.value?.trim() || "";
    const decision = $("auditDecisionSelect")?.value || "";
    if (q) params.set("q", q);
    if (decision) params.set("decision", decision);
    return `/api/audit?${params.toString()}`;
  }

  async function refreshAudit() {
    try {
      state.auditData = await api(auditQuery());
      V.renderToolsAndAudit(state.toolsData || {}, state.auditData, state.mcpData);
    } catch (err) {
      toast(err.message);
    }
  }

  function renderWorkflowsView() {
    const recording = (state.modesData && state.modesData.recording) || "";
    const btn = $("teachModeBtn");
    const input = $("modeNameInput");
    const hint = $("teachModeHint");
    if (btn) btn.textContent = recording ? t("teachModeDone") : t("teachModeBtn");
    if (btn) btn.classList.toggle("danger", Boolean(recording));
    if (input) {
      if (recording) input.value = recording;
      input.disabled = Boolean(recording);
    }
    if (hint) {
      hint.textContent = recording
        ? (window.JarvisI18n?.tr ? window.JarvisI18n.tr("teachModeRecording", { n: recording }) : recording)
        : t("teachModeHint");
      hint.classList.toggle("warn", Boolean(recording));
    }
    V.renderWorkflows(state.modesData, state.runsData, {
      onRunMode: runMode,
      onCancelRun: cancelRun,
      onRefresh: () => loadViewData("workflows"),
    });
  }

  /* true / false once the provider list is known, null before. */
  function providerReady() {
    if (!state.modelsData) return null;
    return (state.modelsData.providers || []).some((p) => p.configured && !p.error);
  }

  function syncAgentProviderWarn() {
    const ready = providerReady();
    const missing = ready === false;
    $("agentProviderWarn")?.classList.toggle("hidden", !missing);
    const btn = $("spawnAgentForm")?.querySelector("[type=submit]");
    if (btn) btn.disabled = missing;
  }

  function fillAgentModelOptions() {
    const list = $("agentModelOptions");
    if (!list || !state.modelsData) return;
    const refs = [];
    for (const p of state.modelsData.providers || []) {
      for (const m of p.models || []) refs.push(`${p.name}/${m}`);
    }
    list.innerHTML = refs.slice(0, 400).map((r) => `<option value="${V.esc(r)}"></option>`).join("");
  }

  let liveRefreshTimer = 0;
  function refreshViewSoon(viewName) {
    if (state.view !== viewName) return;
    clearTimeout(liveRefreshTimer);
    liveRefreshTimer = setTimeout(() => loadViewData(viewName), 350);
  }

  async function loadViewData(viewName) {
    try {
      if (viewName === "chat") {
        V.renderChat(state.messages, state.streaming, chatHandlers());
      } else if (viewName === "agents") {
        const d = await api("/api/agents");
        state.agents = d.agents || [];
        V.renderAgentsFull(state.agents, stopAgent);
        syncBadgesAndMeta();
        fillAgentModelOptions();
        syncAgentProviderWarn();
      } else if (viewName === "tasks") {
        const d = await api("/api/desktop/tasks");
        state.tasks = d.tasks || [];
        V.renderTasksFull(state.tasks, { onCompleteTask: completeTask });
      } else if (viewName === "calendar") {
        const d = await api("/api/reminders");
        state.reminders = d.reminders || [];
        V.renderRemindersFull(state.reminders, {
          onDelete: deleteReminder,
          onRefresh: () => loadViewData("calendar"),
        });
        window.JarvisCalendar?.load();
      } else if (viewName === "memory") {
        await refreshMemory($("memorySearchInput")?.value || "");
      } else if (viewName === "conversations") {
        await refreshConversations($("convSearchInput")?.value || "");
      } else if (viewName === "knowledge") {
        const q = $("notesSearchInput")?.value?.trim() || "";
        const qs = q ? `?query=${encodeURIComponent(q)}` : "";
        const d = await api(`/api/notes${qs}`);
        state.notes = d.notes || [];
        V.renderNotes(state.notes, openNote);
      } else if (viewName === "tools") {
        const [tools, audit, mcp] = await Promise.all([
          api("/api/tools"),
          api(auditQuery()),
          api("/api/mcp").catch(() => null),
        ]);
        state.toolsData = tools;
        state.auditData = audit;
        state.mcpData = mcp;
        V.renderToolsAndAudit(tools, audit, mcp);
        window.JarvisSkills?.load(mcp, () => loadViewData("tools"));
        const sel = $("permissionModeSelect");
        if (sel && tools.permissions) sel.value = tools.permissions;
      } else if (viewName === "workflows") {
        const [modes, runs] = await Promise.all([api("/api/modes"), api("/api/runs")]);
        state.modesData = modes;
        state.runsData = runs;
        renderWorkflowsView();
        window.JarvisResearch?.load();
      } else if (viewName === "workspace") {
        window.JarvisSections?.loadWorkspace();
      } else if (viewName === "council") {
        window.JarvisSections?.loadCouncil();
      } else if (viewName === "proactive") {
        window.JarvisSections?.loadProactiveApps();
      } else if (viewName === "desk") {
        await window.JarvisDesk?.open();
      } else if (viewName === "studio") {
        await window.JarvisStudio?.open();
      } else if (viewName === "games") {
        await window.JarvisGames?.open();
      } else {
        await window.JarvisExtras?.loadView(viewName);
      }
    } catch (err) {
      toast(err.message);
    }
  }

  /* ==================== STATUS & OVERVIEW SYNC ==================== */
  function setSystemState(st) {
    const normalized = String(st || "idle").toLowerCase();
    state.sysState = normalized;
    document.body.dataset.state = normalized;
    const dot = $("systemStatusDot");
    const val = $("systemStatusVal");
    const ovCore = $("ovCoreState");
    const voiceText = $("voiceStateText");

    if (dot) {
      dot.className = "status-dot " + (normalized === "error" ? "err" : normalized === "idle" ? "optimal" : "busy");
    }
    if (val) {
      val.textContent = normalized === "idle" ? t("statusOptimal") : normalized === "error" ? t("statusError") : t("statusBusy");
    }
    if (ovCore) {
      const stateLabels = {
        idle: t("active"),
        listening: t("voiceListening"),
        thinking: t("voiceThinking"),
        speaking: t("voiceSpeaking"),
        error: t("statusError"),
      };
      ovCore.textContent = stateLabels[normalized] || t("statusBusy");
    }
    if (voiceText) {
      const map = {
        listening: t("voiceListening"),
        thinking: t("voiceThinking"),
        speaking: t("voiceSpeaking"),
      };
      voiceText.textContent = map[normalized] || (state.voiceActive ? t("voiceListening") : t("voiceStandby"));
    }
    window.JarvisVoiceModel?.updateMicState(normalized, state.voiceActive, state.voiceBooting);
  }

  function syncBadgesAndMeta() {
    const openTasks = (state.tasks || []).filter((x) => !x.done).length;
    if ($("tasksBadge")) $("tasksBadge").textContent = String(openTasks);
    const runningAgents = (state.agents || []).filter((a) => a.status === "running").length;
    if ($("agentsBadge")) {
      $("agentsBadge").textContent = String(runningAgents);
      $("agentsBadge").classList.toggle("hidden", runningAgents === 0);
    }
    if ($("ovAgentsVal")) $("ovAgentsVal").textContent = window.JarvisI18n.tr("runningCount", { n: runningAgents });
    if ($("ovVoiceVal")) $("ovVoiceVal").textContent = state.voiceActive ? t("online") : t("standby");
    const permText = UI()?.permLabel(state.permissions) || state.permissions;
    if ($("ovSystemVal")) $("ovSystemVal").textContent = permText;
    if ($("dockPermVal")) $("dockPermVal").textContent = permText;
    if ($("operatorRole")) $("operatorRole").textContent = permText;
    if ($("dockModelVal")) $("dockModelVal").textContent = state.model || "—";
    if ($("coreModelBadge")) $("coreModelBadge").textContent = state.model || "v3.0.0";
    if ($("chatModelSubtitle")) $("chatModelSubtitle").textContent = state.model || "—";
    if ($("incognitoBadge")) $("incognitoBadge").classList.toggle("hidden", !state.incognito);
    if ($("statTurns")) $("statTurns").textContent = String((state.messages || []).length);
    if ($("statToolCalls")) $("statToolCalls").textContent = String(state.toolCallsCount);

    V.renderFeed(state, {
      onConfirm: resolveConfirmation,
      onJump: switchView,
      onOpenApprovals: () => openSettings("approvals"),
    });
    V.renderOverviewAgents(state.agents, () => switchView("agents"));
    V.renderMissionTimeline(state.tasks, state.reminders);
    V.renderApprovals(state.pendingConfirmations, resolveConfirmation);
  }

  /* ==================== ACTIONS ==================== */
  async function speakText(text) {
    if (!text) return;
    try {
      await api("/api/voice/speak", { method: "POST", body: JSON.stringify({ text }) });
    } catch (err) {
      toast(err.message);
    }
  }

  /* ==================== GLOBAL SEARCH (Ctrl+K) ==================== */
  function setupGlobalSearch() {
    const input = $("globalSearchInput");
    if (!input) return;
    const box = document.createElement("div");
    box.className = "gsearch-results hidden";
    box.id = "globalSearchResults";
    box.setAttribute("role", "listbox");
    input.parentElement.appendChild(box);
    input.setAttribute("role", "combobox");
    input.setAttribute("aria-controls", box.id);
    input.setAttribute("aria-expanded", "false");
    input.setAttribute("aria-autocomplete", "list");

    let items = [];
    let active = -1;
    let timer = 0;
    let seq = 0;
    // Arabic spelling variants match each other: أ/إ/آ → ا, ة → ه, ى → ي, no diacritics.
    const lower = (s) => String(s || "")
      .toLowerCase()
      .replace(/[ً-ْـ]/g, "")
      .replace(/[أإآ]/g, "ا")
      .replace(/ة/g, "ه")
      .replace(/ى/g, "ي");

    const close = () => {
      box.classList.add("hidden");
      input.setAttribute("aria-expanded", "false");
      input.removeAttribute("aria-activedescendant");
      active = -1;
    };
    const choose = (i) => {
      const it = items[i];
      if (!it) return;
      close();
      input.value = "";
      it.go();
    };
    const highlight = (i) => {
      active = i;
      box.querySelectorAll("[role=option]").forEach((el, j) => el.classList.toggle("active", j === i));
      const el = box.querySelector(`#gs-opt-${i}`);
      if (el) {
        input.setAttribute("aria-activedescendant", el.id);
        el.scrollIntoView({ block: "nearest" });
      }
    };
    const render = (q) => {
      if (!items.length) {
        box.innerHTML = `<div class="gsearch-empty">${V.esc(window.JarvisI18n.tr("searchNoResults", { q }))}</div>`;
      } else {
        let lastGroup = "";
        box.innerHTML = items.map((it, i) => {
          const head = it.group !== lastGroup ? `<div class="gsearch-group">${V.esc(t(it.group))}</div>` : "";
          lastGroup = it.group;
          return `${head}<div class="gsearch-item" role="option" id="gs-opt-${i}" data-i="${i}" tabindex="-1">
            <span class="gsearch-title" dir="auto">${V.esc(it.title)}</span>
            ${it.sub ? `<span class="gsearch-sub" dir="auto">${V.esc(it.sub)}</span>` : ""}
          </div>`;
        }).join("");
      }
      box.classList.remove("hidden");
      input.setAttribute("aria-expanded", "true");
      box.querySelectorAll("[data-i]").forEach((el) => {
        el.addEventListener("mousedown", (e) => { e.preventDefault(); choose(Number(el.dataset.i)); });
      });
      highlight(items.length ? 0 : -1);
    };

    const search = async (q) => {
      const my = ++seq;
      const ql = lower(q);
      const found = [];
      // Sections: jump straight to a page.
      document.querySelectorAll(".nav-item[data-view]").forEach((btn) => {
        const label = btn.querySelector("[data-i18n]")?.textContent || btn.textContent;
        if (lower(label).includes(ql)) {
          found.push({ group: "searchGroupPages", title: label.trim(), go: () => switchView(btn.dataset.view) });
        }
      });
      (state.tasks || []).filter((x) => lower(x.text).includes(ql)).slice(0, 4).forEach((x) => {
        found.push({ group: "searchGroupTasks", title: x.text, sub: x.done ? t("done") : "", go: () => switchView("tasks") });
      });
      const [notes, convs, mem] = await Promise.all([
        api(`/api/notes?query=${encodeURIComponent(q)}`).catch(() => null),
        api(`/api/conversations?q=${encodeURIComponent(q)}`).catch(() => null),
        api(`/api/memory?query=${encodeURIComponent(q)}&limit=5`).catch(() => null),
      ]);
      if (my !== seq) return; // a newer search is running
      ((notes && notes.notes) || []).slice(0, 4).forEach((n) => {
        const title = n.title || n;
        found.push({
          group: "searchGroupNotes", title, sub: n.preview || "",
          go: () => { switchView("knowledge"); openNote(title); },
        });
      });
      // The list endpoint returns every conversation; keep those whose title or turns match.
      const allConvs = (convs && convs.conversations) || [];
      const byId = new Map(allConvs.map((c) => [String(c.id), c]));
      const hits = [];
      allConvs.filter((c) => lower(c.title).includes(ql)).forEach((c) => hits.push({ c, sub: UI()?.fmtWhen(c.updated_at) || "" }));
      ((convs && convs.matches) || []).forEach((m) => {
        const c = byId.get(String(m.conversation_id));
        if (c && !hits.some((h) => h.c === c)) hits.push({ c, sub: String(m.content || "").slice(0, 80) });
      });
      hits.slice(0, 4).forEach(({ c, sub }) => {
        found.push({ group: "searchGroupConvs", title: c.title || c.id, sub, go: () => activateConversation(c.id) });
      });
      ((mem && mem.facts) || []).slice(0, 5).forEach((f) => {
        found.push({
          group: "searchGroupMemory", title: f.text, sub: f.tags || "",
          go: () => {
            switchView("memory");
            if ($("memorySearchInput")) $("memorySearchInput").value = q;
            refreshMemory(q);
          },
        });
      });
      items = found;
      render(q);
    };

    input.addEventListener("input", () => {
      clearTimeout(timer);
      const q = input.value.trim();
      if (!q) { close(); return; }
      timer = setTimeout(() => search(q), 180);
    });
    input.addEventListener("keydown", (e) => {
      if (box.classList.contains("hidden")) return;
      if (e.key === "ArrowDown") { e.preventDefault(); highlight(Math.min(items.length - 1, active + 1)); }
      else if (e.key === "ArrowUp") { e.preventDefault(); highlight(Math.max(0, active - 1)); }
      else if (e.key === "Enter") { e.preventDefault(); choose(active); }
      else if (e.key === "Escape") { e.stopPropagation(); close(); }
    });
    input.addEventListener("blur", () => setTimeout(close, 120));
  }

  /* With a provider name: show its models with a "Use" button each. Otherwise the settings. */
  async function openProviders(providerName) {
    const p = typeof providerName === "string"
      ? (state.modelsData?.providers || []).find((x) => x.name === providerName)
      : null;
    if (!p || !p.configured || p.error || !(p.models || []).length || !UI()) {
      openSettings("providers");
      return;
    }
    const ref = await UI().pickDialog({
      title: window.JarvisI18n.tr("providerModelsTitle", { n: p.name }),
      body: t("providerModelsBody"),
      items: p.models.slice(0, 60).map((m) => {
        const value = `${p.name}/${m}`;
        return { label: m, value, current: value === state.model };
      }),
    });
    if (!ref) return;
    try {
      await window.JarvisVoiceModel?.selectModel(ref, "");
      toast(window.JarvisI18n.tr("modelNowActive", { n: ref }));
    } catch (err) {
      toast(err.message, "err");
    }
  }

  function syncScreenAttachBtn() {
    const btn = $("chatScreenToggle");
    if (!btn) return;
    if (state.incognito) state.attachScreen = false;
    const on = Boolean(state.attachScreen && !state.incognito);
    btn.classList.toggle("active", on);
    btn.setAttribute("aria-pressed", String(on));
    const tipKey = state.incognito ? "screenAttachIncognito" : on ? "screenAttachOnTip" : "screenAttachTip";
    btn.dataset.i18nTitle = tipKey;
    btn.title = t(tipKey);
    btn.setAttribute("aria-label", `${t("screenAttachLabel")}${on ? " (ON)" : ""}`);
  }

  function chatHandlers() {
    return { onSpeak: speakText, onFix: () => openSettings("providers") };
  }

  async function sendChat(text, opts = {}) {
    const clean = text.trim();
    const pending = opts.attachments || [];
    if (!clean && !pending.length) return;
    state.streaming = "";
    const payload = { text: clean };
    if (opts.attachScreen) payload.attach_screen = true;
    const images = pending.filter((a) => a.image).map((a) => a.data);
    const files = pending.filter((a) => !a.image).map((a) => ({ name: a.name, data: a.data }));
    if (images.length) payload.images = images;
    if (files.length) payload.files = files;
    try {
      await api("/api/chat", { method: "POST", body: JSON.stringify(payload) });
      return true;
    } catch (err) {
      toast(err.message, "err");
      return false;
    }
  }

  /* Pictures and files waiting to go with the next message. */
  const MAX_ATTACHMENT = 25 * 1024 * 1024;
  const PICTURE_TYPES = ["image/png", "image/jpeg", "image/webp", "image/bmp", "image/gif"];

  function addAttachments(fileList) {
    for (const file of Array.from(fileList || [])) {
      if (file.size > MAX_ATTACHMENT) {
        toast(window.JarvisI18n.tr("attachTooLarge", { n: file.name }), "warn");
        continue;
      }
      const reader = new FileReader();
      reader.onload = () => {
        state.attachments.push({
          name: file.name || "pasted.png",
          image: PICTURE_TYPES.includes(file.type),
          data: String(reader.result || ""),
        });
        renderPending();
      };
      reader.readAsDataURL(file);
    }
  }

  /* The message box grows with its text up to its CSS max-height, then scrolls. */
  function fitChatInput() {
    const box = $("chatInput");
    if (!box) return;
    box.style.height = "auto";
    const limit = parseFloat(getComputedStyle(box).maxHeight) || 200;
    const height = Math.min(box.scrollHeight + 2, limit);
    box.style.height = `${height}px`;
    box.classList.toggle("scrolls", box.scrollHeight + 2 > limit);
  }

  function renderPending() {
    const box = $("chatPending");
    if (!box) return;
    box.hidden = !state.attachments.length;
    box.innerHTML = state.attachments.map((a, i) => `
      <span class="chat-chip">
        ${a.image ? `<img src="${a.data}" alt="">` : `<span class="chat-chip-icon" aria-hidden="true">📄</span>`}
        <span class="chat-chip-name">${V.esc(a.name)}</span>
        <button type="button" data-drop-attachment="${i}" title="${V.esc(t("attachRemove"))}" aria-label="${V.esc(t("attachRemove"))}">×</button>
      </span>`).join("");
    box.querySelectorAll("[data-drop-attachment]").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.attachments.splice(Number(btn.dataset.dropAttachment), 1);
        renderPending();
      });
    });
  }

  async function resolveConfirmation(id, approved) {
    try {
      await api("/api/confirm", { method: "POST", body: JSON.stringify({ id, approved }) });
      state.pendingConfirmations = state.pendingConfirmations.filter((c) => c.id !== id);
      syncBadgesAndMeta();
      toast(approved ? t("approvedToast") : t("deniedToast"));
    } catch (err) {
      toast(err.message, "err");
      syncBadgesAndMeta(); // re-enable the buttons
    }
  }

  async function triggerVoice() {
    if (window.JarvisVoiceModel) {
      if (state.voiceActive || state.sysState === "listening" || state.sysState === "speaking") {
        await window.JarvisVoiceModel.stopOrInterruptMic();
      } else {
        await window.JarvisVoiceModel.triggerPtt();
      }
      return;
    }
    try {
      if (state.voiceActive) {
        await api("/api/voice/interrupt", { method: "POST", body: "{}" });
        toast(t("voiceInterrupted"));
      } else {
        await api("/api/voice/ptt", { method: "POST", body: "{}" });
        toast(t("voiceListening"));
      }
    } catch (err) {
      toast(err.message);
    }
  }

  const labelOf = (item) => {
    const s = String(item?.text || item?.title || item?.content || item?.name || "").trim();
    return s.length > 40 ? `${s.slice(0, 40)}…` : s;
  };

  /*
   * Deletes wait a few seconds so they can be undone. Items waiting are hidden at render
   * time (not removed from state), so undoing one delete never brings back another, and a
   * refresh from the server never shows an item that is about to go.
   */
  const pendingDeletes = new Set();
  const notPending = (kind) => (x) => !pendingDeletes.has(`${kind}:${x.id}`);
  const views = {
    tasks: () => { V.renderTasksFull(state.tasks, { onCompleteTask: completeTask }); syncBadgesAndMeta(); },
    reminders: () => {
      V.renderRemindersFull(state.reminders, { onDelete: deleteReminder, onRefresh: () => loadViewData("calendar") });
      syncBadgesAndMeta();
    },
    memory: () => V.renderMemoryFacts(state.memoryFacts, {
      onDelete: deleteMemoryFact,
      onRefresh: () => refreshMemory($("memorySearchInput")?.value || ""),
    }),
    convs: () => V.renderConversations(state.conversations, {
      onActivate: activateConversation,
      onDelete: deleteConversation,
      onRefresh: () => refreshConversations($("convSearchInput")?.value || ""),
    }),
  };
  {
    const wrap = (name, kind, pick) => {
      const raw = V[name];
      V[name] = (data, ...rest) => raw(pick(data, notPending(kind)), ...rest);
    };
    const filterList = (list, keep) => (Array.isArray(list) ? list.filter(keep) : list);
    wrap("renderTasksFull", "tasks", filterList);
    wrap("renderRemindersFull", "reminders", filterList);
    wrap("renderMemoryFacts", "memory", filterList);
    wrap("renderConversations", "convs", (data, keep) =>
      data && Array.isArray(data.conversations) ? { ...data, conversations: data.conversations.filter(keep) } : data);
  }

  function deleteLater(kind, id, list, commit) {
    const key = `${kind}:${id}`;
    if (pendingDeletes.has(key)) return;
    UI().undoable({
      label: labelOf((list || []).find((x) => String(x.id) === String(id))),
      hide: () => { pendingDeletes.add(key); views[kind](); },
      restore: () => { pendingDeletes.delete(key); views[kind](); },
      commit: async () => {
        try {
          await commit();
        } finally {
          pendingDeletes.delete(key);
        }
        views[kind]();
      },
    });
  }

  async function completeTask(id, remove) {
    if (remove) {
      deleteLater("tasks", id, state.tasks, async () => {
        const d = await api(`/api/desktop/tasks/${id}/complete`, { method: "POST", body: JSON.stringify({ remove: true }) });
        if (d.tasks) state.tasks = d.tasks;
      });
      return;
    }
    try {
      const d = await api(`/api/desktop/tasks/${id}/complete`, {
        method: "POST",
        body: JSON.stringify({ remove }),
      });
      state.tasks = d.tasks || [];
      V.renderTasksFull(state.tasks, { onCompleteTask: completeTask });
      syncBadgesAndMeta();
    } catch (err) {
      toast(err.message);
    }
  }

  async function deleteReminder(id) {
    deleteLater("reminders", id, state.reminders, async () => {
      await api(`/api/reminders/${id}`, { method: "DELETE" });
      state.reminders = state.reminders.filter((r) => String(r.id) !== String(id));
    });
  }

  async function stopAgent(id) {
    try {
      await api(`/api/agents/${encodeURIComponent(id)}/stop`, { method: "POST", body: "{}" });
      loadViewData("agents");
    } catch (err) {
      toast(err.message);
    }
  }

  async function refreshMemory(query = "") {
    try {
      const [mem, graph] = await Promise.all([
        api(`/api/memory?query=${encodeURIComponent(query)}&limit=60`),
        api("/api/memory/graph?limit=120"),
      ]);
      state.memoryFacts = mem.facts || [];
      state.memoryGraph = graph;
      const total = (mem.stats && mem.stats.facts) || state.memoryFacts.length;
      if ($("ovMemoryVal")) $("ovMemoryVal").textContent = window.JarvisI18n.tr("storedCount", { n: total });
      if ($("statMemories")) $("statMemories").textContent = String(total);
      V.renderMemoryFacts(state.memoryFacts, {
        onDelete: deleteMemoryFact,
        onRefresh: () => refreshMemory($("memorySearchInput")?.value || ""),
      });
      V.renderMemoryGraph("memMiniGraph", graph, true);
      V.renderMemoryGraph("memFullGraph", graph, false);
    } catch {
      /* memory may be disabled */
    }
  }

  async function deleteMemoryFact(id) {
    deleteLater("memory", id, state.memoryFacts, async () => {
      await api(`/api/memory/${id}`, { method: "DELETE" });
      refreshMemory($("memorySearchInput")?.value || "");
    });
  }

  async function activateConversation(id) {
    try {
      await api(`/api/conversations/${encodeURIComponent(id)}/activate`, { method: "POST", body: "{}" });
      switchView("chat");
    } catch (err) {
      toast(err.message);
    }
  }

  async function deleteConversation(id) {
    deleteLater("convs", id, state.conversations?.conversations, async () => {
      await api(`/api/conversations/${encodeURIComponent(id)}`, { method: "DELETE" });
      refreshConversations($("convSearchInput")?.value || "").catch(() => {});
    });
  }

  async function openNote(title) {
    try {
      const d = await api(`/api/notes/${encodeURIComponent(title)}`);
      if ($("noteTitleInput")) $("noteTitleInput").value = d.title || title;
      if ($("noteBodyInput")) $("noteBodyInput").value = d.text || "";
      $("deleteNoteBtn")?.classList.remove("hidden");
    } catch (err) {
      toast(err.message);
    }
  }

  async function runMode(name) {
    try {
      const d = await api(`/api/modes/${encodeURIComponent(name)}/run`, { method: "POST", body: "{}" });
      toast(d.output || `Mode ${name} started`);
    } catch (err) {
      toast(err.message);
    }
  }

  async function cancelRun(id) {
    try {
      await api(`/api/runs/${encodeURIComponent(id)}/cancel`, { method: "POST", body: "{}" });
      loadViewData("workflows");
    } catch (err) {
      toast(err.message);
    }
  }

  /* ==================== SETTINGS MODAL ==================== */
  function openSettings(tab = "voice") {
    $("settingsModal")?.classList.remove("hidden");
    document.querySelectorAll("#settingsTabs .tab-btn").forEach((b) =>
      b.classList.toggle("active", b.dataset.stab === tab)
    );
    document.querySelectorAll(".stab-panel").forEach((p) =>
      p.classList.toggle("active", p.dataset.panel === tab)
    );
    if (tab === "voice") {
      window.JarvisVoiceModel?.loadProfile();
      window.JarvisVoiceModel?.loadDevices();
      window.JarvisVoiceModel?.loadCredits(false);
    } else if (tab === "providers") {
      window.JarvisVoiceModel?.loadModels(false);
    } else if (tab === "hermes") {
      window.JarvisExtras?.loadHermes();
    }
  }

  function closeSettings() {
    $("settingsModal")?.classList.add("hidden");
  }

  /* ==================== WEBSOCKET ==================== */
  let ws = null;
  let wsDelay = 1000;

  function connectWs() {
    const proto = location.protocol === "https:" ? "wss:" : "ws:";
    const qs = TOKEN && TOKEN !== "__JARVIS_TOKEN__" ? `?token=${encodeURIComponent(TOKEN)}` : "";
    ws = new WebSocket(`${proto}//${location.host}/ws${qs}`);

    ws.onopen = () => { wsDelay = 1000; };
    ws.onclose = () => {
      setTimeout(connectWs, wsDelay);
      wsDelay = Math.min(wsDelay * 1.6, 12000);
    };
    ws.onmessage = (ev) => {
      let msg;
      try { msg = JSON.parse(ev.data); } catch { return; }
      handleEvent(msg);
    };
  }

  function handleEvent(msg) {
    const type = msg.type;
    // Other scripts (browser voice) listen without touching this file.
    try { window.dispatchEvent(new CustomEvent("jarvis-event", { detail: msg })); } catch { /* old browser */ }
    if (type === "hello") {
      state.model = msg.model || "";
      state.permissions = msg.permissions || "balanced";
      state.voiceActive = Boolean(msg.voice_active);
      state.voiceBooting = Boolean(msg.voice_booting);
      state.incognito = Boolean(msg.incognito);
      state.messages = msg.messages || [];
      state.activity = msg.activity || [];
      state.pendingConfirmations = msg.pending_confirmations || [];
      if ($("toolsBadge")) $("toolsBadge").textContent = String(msg.tools || 0);
      setSystemState(msg.state || "idle");
      if (state.model) window.JarvisVoiceModel?.setCurrentModel(state.model);
      syncScreenAttachBtn();
      syncBadgesAndMeta();
      V.renderChat(state.messages, "", chatHandlers());
    } else if (type === "state") {
      setSystemState(msg.state);
    } else if (type === "user_text") {
      state.messages.push({ role: "user", content: msg.text, attachments: msg.attachments || [] });
      state.streaming = "";
      state.awaitingReply = true;
      V.renderChat(state.messages, "", chatHandlers());
      syncBadgesAndMeta();
    } else if (type === "assistant_delta") {
      state.streaming += msg.text || "";
      V.renderChat(state.messages, state.streaming, chatHandlers());
      if (state.view === "overview") {
        $("coreTicker")?.classList.remove("hidden");
        if ($("coreTickerBody")) $("coreTickerBody").textContent = state.streaming;
      }
    } else if (type === "assistant_done") {
      const reply = msg.text || state.streaming;
      if (reply) state.messages.push({ role: "assistant", content: reply });
      state.streaming = "";
      state.awaitingReply = false;
      V.renderChat(state.messages, "", chatHandlers());
      syncBadgesAndMeta();
      if (state.autoSpeak && reply && !state.voiceActive) {
        api("/api/voice/speak", { method: "POST", body: JSON.stringify({ text: reply }) }).catch(() => {});
      }
    } else if (type === "tool_call" || type === "assistant_tool") {
      state.toolCallsCount += 1;
      state.activity.push({ type: "tool_call", tool: msg.tool, message: msg.tool });
      syncBadgesAndMeta();
    } else if (type === "tool_result") {
      state.activity.push({ type: "tool_result", tool: msg.tool, ok: msg.ok });
      syncBadgesAndMeta();
    } else if (type === "confirm_request") {
      if (!state.pendingConfirmations.some((c) => c.id === msg.id)) state.pendingConfirmations.push(msg);
      syncBadgesAndMeta(); // shows the floating approval card
    } else if (type === "confirm_result") {
      // Answered by voice, another tab, or timed out: drop it from the list here too.
      const before = state.pendingConfirmations.length;
      state.pendingConfirmations = state.pendingConfirmations.filter((c) => c.id !== msg.id);
      if (state.pendingConfirmations.length !== before) syncBadgesAndMeta();
      state.activity.push({ type: "tool_result", tool: msg.tool, ok: Boolean(msg.approved) });
    } else if (type === "reminders_changed" || type === "reminder") {
      api("/api/reminders").then((d) => {
        state.reminders = d.reminders || [];
        syncBadgesAndMeta();
        if (state.view === "calendar") {
          V.renderRemindersFull(state.reminders, { onDelete: deleteReminder, onRefresh: () => loadViewData("calendar") });
        }
      }).catch(() => {});
    } else if (type === "agent_start" || type === "agent_done" || type === "agent_error") {
      api("/api/agents").then((d) => {
        state.agents = d.agents || [];
        syncBadgesAndMeta();
        if (state.view === "agents") V.renderAgentsFull(state.agents, stopAgent);
      }).catch(() => {});
    } else if (type === "task_run") {
      refreshViewSoon("workflows");
    } else if (type === "voice_timing") {
      // From the end of your speech: words read, first word written, first sound, the reply itself.
      const box = $("voiceTiming");
      const s = (ms) => (ms == null ? "–" : `${(ms / 1000).toFixed(1)}s`);
      if (box) {
        box.hidden = false;
        box.textContent = `${t("timingRead")} ${s(msg.transcribed_ms)} · ${t("timingThink")} ${s(msg.first_word_ms)} · ${t("timingVoice")} ${s(msg.reply_sound_ms ?? msg.first_sound_ms)}`;
        box.title = t("timingTip");
      }
    } else if (type === "voice") {
      state.voiceActive = Boolean(msg.active);
      state.voiceBooting = Boolean(msg.loading);
      setSystemState(state.sysState);
      syncBadgesAndMeta();
    } else if (type === "model") {
      state.model = msg.model || state.model;
      syncBadgesAndMeta();
      if (state.modelsData) {
        V.renderLlmStatus(state.modelsData, state.model, openProviders);
      }
    } else if (type === "permissions") {
      state.permissions = msg.mode || state.permissions;
      const sel = $("permissionModeSelect");
      if (sel) sel.value = state.permissions;
      syncBadgesAndMeta();
    } else if (type === "incognito") {
      state.incognito = Boolean(msg.active);
      syncScreenAttachBtn();
      syncBadgesAndMeta();
    } else if (type === "conversation_changed" || type === "history_cleared") {
      state.messages = msg.messages || [];
      state.streaming = "";
      V.renderChat(state.messages, "", chatHandlers());
      syncBadgesAndMeta();
      api("/api/conversations").then((c) => {
        state.conversations = c;
        if ($("convBadge")) $("convBadge").textContent = String((c.conversations || []).length);
      }).catch(() => {});
    } else if (type === "error") {
      state.activity.push({ type: "error", message: msg.message });
      syncBadgesAndMeta();
      if (state.awaitingReply) {
        // The reply failed: say so in the chat, next to the message it belongs to.
        state.awaitingReply = false;
        if (state.streaming) {
          state.messages.push({ role: "assistant", content: state.streaming });
          state.streaming = "";
        }
        state.messages.push({ role: "error", content: msg.message || "" });
        V.renderChat(state.messages, "", chatHandlers());
        if (state.view !== "chat") toast(window.JarvisUI?.friendlyError(msg.message) || msg.message, "err");
      } else {
        toast(window.JarvisUI?.friendlyError(msg.message) || msg.message, "err");
      }
    }

    // Forward to modular controllers
    window.JarvisVoiceModel?.handleEvent(msg);
    window.JarvisExtras?.handleEvent(msg);
    window.JarvisDesk?.handleEvent(msg);
    window.JarvisStudio?.handleEvent(msg);
    window.JarvisGames?.handleEvent(msg);
    if (type === "studio_open") switchView("studio");
    if (type === "studio_done") {
      const { id, prompt, video } = msg.sound || msg.picture;
      const kind = msg.sound ? "sounds" : video ? "videos" : "pictures";
      const url = `/api/studio/${kind}/${encodeURIComponent(id)}`;
      state.messages.push({ role: "assistant", content: prompt, attachments: [{ url, name: prompt, image: kind === "pictures", video: kind === "videos", audio: kind === "sounds" }] });
      V.renderChat(state.messages, state.streaming, chatHandlers());
    }
    if (String(type || "").startsWith("council")) {
      window.JarvisSections?.handleCouncilEvent(msg);
    }
  }

  /* ==================== INITIAL DATA BOOTSTRAP ==================== */
  async function bootstrap() {
    window.JarvisI18n?.apply();
    updateClock();
    setInterval(updateClock, 1000);

    window.JarvisSections?.init({ api, toast, sendChat, openSettings });
    window.JarvisExtras?.init({
      api,
      toast,
      switchView,
      openSettings,
      closeSettings,
      sendChat,
    });

    connectWs();
    pollResources();
    setInterval(pollResources, 5000);

    const vmPromise = window.JarvisVoiceModel
      ? window.JarvisVoiceModel.init({
          api,
          toast,
          onModelChange(model, _ai, modelsData) {
            if (model) state.model = model;
            if (modelsData) state.modelsData = modelsData;
            fillAgentModelOptions();
            syncAgentProviderWarn();
            syncBadgesAndMeta();
            if (state.modelsData) {
              V.renderLlmStatus(state.modelsData, state.model, openProviders);
            }
          },
          onPermissionsChange(mode) {
            if (!mode) return;
            state.permissions = mode;
            const sel = $("permissionModeSelect");
            if (sel) sel.value = mode;
            syncBadgesAndMeta();
          },
          onProfileChange(profileData) {
            state.profileData = profileData;
            const eff = (profileData && profileData.effective) || {};
            if ($("operatorName")) {
              $("operatorName").textContent = eff.user_name || t("operatorDefault");
              // A real name must not be replaced by the translation on a language switch.
              if (eff.user_name) $("operatorName").removeAttribute("data-i18n");
            }
          },
        })
      : Promise.resolve(null);

    const results = await Promise.allSettled([
      vmPromise,
      api("/api/desktop/tasks"),
      api("/api/reminders"),
      api("/api/agents"),
      api("/api/conversations"),
      refreshMemory(),
    ]);

    if (results[0].status === "fulfilled" && results[0].value) {
      const vm = results[0].value;
      if (vm.modelsData) {
        state.modelsData = vm.modelsData;
        if (vm.model) state.model = vm.model;
        V.renderLlmStatus(state.modelsData, state.model, openProviders);
        syncAgentProviderWarn();
      }
    }
    if (results[1].status === "fulfilled") state.tasks = results[1].value.tasks || [];
    if (results[2].status === "fulfilled") state.reminders = results[2].value.reminders || [];
    if (results[3].status === "fulfilled") state.agents = results[3].value.agents || [];
    if (results[4].status === "fulfilled") {
      state.conversations = results[4].value;
      if ($("convBadge")) $("convBadge").textContent = String((state.conversations.conversations || []).length);
    }
    syncBadgesAndMeta();
  }

  /* ==================== EVENT BINDINGS ==================== */
  function bindButtonKeyActivation(el, fn) {
    if (!el) return;
    el.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        fn();
      }
    });
  }

  function bindEvents() {
    document.querySelectorAll(".nav-item").forEach((b) =>
      b.addEventListener("click", () => switchView(b.dataset.view))
    );
    document.querySelectorAll("[data-jump]").forEach((b) =>
      b.addEventListener("click", () => switchView(b.dataset.jump))
    );
    $("brandHome")?.addEventListener("click", () => switchView("overview"));
    bindButtonKeyActivation($("brandHome"), () => switchView("overview"));
    $("coreOrbWrap")?.addEventListener("click", () => switchView("chat"));
    bindButtonKeyActivation($("coreOrbWrap"), () => switchView("chat"));
    $("coreTickerClose")?.addEventListener("click", () => $("coreTicker")?.classList.add("hidden"));

    $("mobileMenuBtn")?.addEventListener("click", () => $("sidebar")?.classList.toggle("open"));
    $("langToggleBtn")?.addEventListener("click", () => window.JarvisI18n?.toggle());
    $("focusModeBtn")?.addEventListener("click", () => document.body.classList.toggle("focus-mode"));
    $("fullscreenBtn")?.addEventListener("click", () => {
      if (!document.fullscreenElement) document.documentElement.requestFullscreen?.().catch(() => {});
      else document.exitFullscreen?.().catch(() => {});
    });

    // Settings & Quick Jumps
    $("settingsBtn")?.addEventListener("click", () => openSettings("voice"));
    $("operatorBtn")?.addEventListener("click", () => openSettings("voice"));
    $("openVoiceSettings")?.addEventListener("click", () => openSettings("voice"));

    // The voice card can fold away so the whole menu fits on shorter screens.
    const setVoiceCard = (collapsed) => {
      $("voiceCard")?.classList.toggle("collapsed", collapsed);
      const btn = $("voiceCardCollapseBtn");
      if (btn) {
        btn.setAttribute("aria-expanded", String(!collapsed));
        btn.textContent = collapsed ? "▸" : "▾";
      }
    };
    let voiceCollapsed = false;
    try { voiceCollapsed = localStorage.getItem("jarvis_voice_card") === "collapsed"; } catch { /* private mode */ }
    setVoiceCard(voiceCollapsed);
    $("voiceCardCollapseBtn")?.addEventListener("click", () => {
      voiceCollapsed = !voiceCollapsed;
      setVoiceCard(voiceCollapsed);
      try { localStorage.setItem("jarvis_voice_card", voiceCollapsed ? "collapsed" : "open"); } catch { /* ignore */ }
    });
    $("ovVoiceJump")?.addEventListener("click", () => openSettings("voice"));
    $("ovLlmJump")?.addEventListener("click", () => openSettings("providers"));
    $("manageProvidersBtn")?.addEventListener("click", () => openSettings("providers"));
    $("chatModelSettingsBtn")?.addEventListener("click", () => openSettings("providers"));
    $("notifBtn")?.addEventListener("click", () => openSettings("approvals"));
    $("closeSettingsBtn")?.addEventListener("click", closeSettings);
    $("settingsModal")?.addEventListener("click", (e) => {
      if (e.target === $("settingsModal")) closeSettings();
    });
    document.querySelectorAll("#settingsTabs .tab-btn").forEach((b) =>
      b.addEventListener("click", () => openSettings(b.dataset.stab))
    );

    // Quick Commands
    $("qcNewTask")?.addEventListener("click", () => { switchView("tasks"); $("taskTextInput")?.focus(); });
    $("qcCalendar")?.addEventListener("click", () => switchView("calendar"));
    $("qcVoice")?.addEventListener("click", triggerVoice);
    $("qcWorkflow")?.addEventListener("click", () => switchView("workflows"));

    // Voice & Bottom Talk Bar
    $("voiceOrbBtn")?.addEventListener("click", triggerVoice);
    $("talkMicBtn")?.addEventListener("click", triggerVoice);
    $("talkBarForm")?.addEventListener("submit", (e) => {
      e.preventDefault();
      const inp = $("talkBarInput");
      if (!inp || !inp.value.trim()) return;
      if (state.view !== "overview" && state.view !== "chat") {
        switchView("chat");
      }
      sendChat(inp.value);
      inp.value = "";
    });
    $("execBriefingBtn")?.addEventListener("click", () => {
      switchView("chat");
      sendChat("Give me a concise executive briefing of my active tasks, upcoming reminders, and system status.");
    });

    // Chat View
    $("chatScreenToggle")?.addEventListener("click", () => {
      if (state.incognito) {
        state.attachScreen = false;
        syncScreenAttachBtn();
        toast(t("screenAttachIncognito"), "warn");
        return;
      }
      state.attachScreen = !state.attachScreen;
      syncScreenAttachBtn();
      toast(t(state.attachScreen ? "screenAttachOnTip" : "screenAttachTip"));
    });
    syncScreenAttachBtn();
    $("chatForm")?.addEventListener("submit", async (e) => {
      e.preventDefault();
      const inp = $("chatInput");
      if (!inp || (!inp.value.trim() && !state.attachments.length)) return;
      const attachments = state.attachments;
      const text = inp.value;
      state.attachments = [];
      inp.value = "";
      fitChatInput();
      renderPending();
      const sent = await sendChat(text, { attachScreen: Boolean(state.attachScreen && !state.incognito), attachments });
      if (!sent) {
        // Nothing was lost: put the message back.
        state.attachments = attachments.concat(state.attachments);
        if (!inp.value) inp.value = text;
        fitChatInput();
        renderPending();
      }
    });
    $("chatAttachBtn")?.addEventListener("click", async () => {
      // In the desktop window the picker opens in a program of its own: GTK's picker
      // inside the window can take the whole app down.
      if (!window.JARVIS_DESKTOP) {
        $("chatFileInput")?.click();
        return;
      }
      try {
        const picked = await api("/api/desktop/pick", { method: "POST", body: "{}" });
        state.attachments.push(...(picked.files || []));
        for (const s of picked.skipped || []) {
          toast(s.reason === "too_large" ? window.JarvisI18n.tr("attachTooLarge", { n: s.name }) : `${s.name}: ${s.reason}`, "warn");
        }
        renderPending();
      } catch (err) {
        toast(`${err.message} — ${t("attachPasteInstead")}`, "err");
      }
    });
    $("chatFileInput")?.addEventListener("change", (e) => {
      addAttachments(e.target.files);
      e.target.value = "";
    });
    // Enter sends; Shift+Enter starts a new line (as does Enter while a word is composed).
    $("chatInput")?.addEventListener("keydown", (e) => {
      if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
        e.preventDefault();
        $("chatForm")?.requestSubmit();
      }
    });
    $("chatInput")?.addEventListener("input", fitChatInput);
    $("chatInput")?.addEventListener("paste", (e) => {
      const files = e.clipboardData?.files;
      if (files && files.length) {
        e.preventDefault();
        addAttachments(files);
      }
    });
    const chatView = $("view-chat");
    chatView?.addEventListener("dragover", (e) => {
      if (Array.from(e.dataTransfer?.types || []).includes("Files")) {
        e.preventDefault();
        chatView.classList.add("dropping");
      }
    });
    chatView?.addEventListener("dragleave", (e) => {
      if (!chatView.contains(e.relatedTarget)) chatView.classList.remove("dropping");
    });
    chatView?.addEventListener("drop", (e) => {
      if (!e.dataTransfer?.files?.length) return;
      e.preventDefault();
      chatView.classList.remove("dropping");
      addAttachments(e.dataTransfer.files);
    });
    $("chatSpeakToggle")?.addEventListener("click", () => {
      state.autoSpeak = !state.autoSpeak;
      $("chatSpeakToggle").textContent = state.autoSpeak ? t("autoSpeakOn") : t("autoSpeakOff");
    });
    $("chatNewConvBtn")?.addEventListener("click", async () => {
      try {
        await api("/api/clear", { method: "POST", body: "{}" });
        const c = await api("/api/conversations").catch(() => null);
        if (c && $("convBadge")) $("convBadge").textContent = String((c.conversations || []).length);
      } catch (e) {
        toast(e.message);
      }
    });

    // Sub-View Forms
    /* Empty or spaces-only: say so here instead of a server error. */
    const requireText = (id, key = "errEmpty") => {
      const el = $(id);
      if (el && !el.value.trim()) {
        toast(t(key), "warn");
        el.value = "";
        el.focus();
        return false;
      }
      return true;
    };

    $("spawnAgentForm")?.addEventListener("submit", async (e) => {
      e.preventDefault();
      if (!requireText("agentTaskInput")) return;
      try {
        await api("/api/agents", {
          method: "POST",
          body: JSON.stringify({
            name: $("agentNameInput").value.trim() || null,
            task: $("agentTaskInput").value.trim(),
            model: $("agentModelInput")?.value.trim() || null,
          }),
        });
        $("agentNameInput").value = "";
        $("agentTaskInput").value = "";
        loadViewData("agents");
      } catch (err) { toast(err.message); }
    });
    $("refreshAgentsBtn")?.addEventListener("click", () => loadViewData("agents"));
    $("agentConnectBtn")?.addEventListener("click", openProviders);

    $("addTaskForm")?.addEventListener("submit", async (e) => {
      e.preventDefault();
      if (!requireText("taskTextInput", "errEmptyTask")) return;
      try {
        const d = await api("/api/desktop/tasks", {
          method: "POST",
          body: JSON.stringify({ text: $("taskTextInput").value.trim(), due: $("taskDueInput").value.trim() }),
        });
        state.tasks = d.tasks || [];
        $("taskTextInput").value = "";
        $("taskDueInput").value = "";
        V.renderTasksFull(state.tasks, { onCompleteTask: completeTask });
        syncBadgesAndMeta();
        toast(t("taskAdded"));
      } catch (err) { toast(err.message, "err"); }
    });

    $("addReminderForm")?.addEventListener("submit", async (e) => {
      e.preventDefault();
      if (!requireText("reminderSentenceInput")) return;
      try {
        await api("/api/reminders", {
          method: "POST",
          body: JSON.stringify({
            sentence: $("reminderSentenceInput").value.trim(),
            repeat: $("reminderRepeatSelect")?.value || "",
          }),
        });
        $("reminderSentenceInput").value = "";
        if ($("reminderRepeatSelect")) $("reminderRepeatSelect").value = "";
        loadViewData("calendar");
        toast(t("reminderAdded"));
      } catch (err) { toast(err.message, "err"); }
    });

    $("addMemoryForm")?.addEventListener("submit", async (e) => {
      e.preventDefault();
      if (!requireText("memoryTextInput")) return;
      try {
        await api("/api/memory", {
          method: "POST",
          body: JSON.stringify({ text: $("memoryTextInput").value.trim(), tags: $("memoryTagsInput").value.trim() }),
        });
        $("memoryTextInput").value = "";
        $("memoryTagsInput").value = "";
        refreshMemory($("memorySearchInput")?.value || "");
        toast(t("factAdded"));
      } catch (err) { toast(err.message, "err"); }
    });
    $("memorySearchInput")?.addEventListener("input", (e) => refreshMemory(e.target.value));
    $("clearMemoryBtn")?.addEventListener("click", async () => {
      const total = Number($("statMemories")?.textContent) || state.memoryFacts.length;
      const ok = await UI().confirmDialog({
        title: t("clearMemoryTitle"),
        body: window.JarvisI18n.tr("clearMemoryBody", { n: total }),
        confirmLabel: t("clearMemoryBtn"),
        danger: true,
      });
      if (!ok) return;
      try {
        await api("/api/memory/clear", { method: "POST", body: "{}" });
        toast(t("memoryCleared"));
        refreshMemory("");
      } catch (err) { toast(err.message); }
    });

    $("convSearchInput")?.addEventListener("input", (e) => refreshConversations(e.target.value));
    $("createConvBtn")?.addEventListener("click", async () => {
      await api("/api/conversations", { method: "POST", body: JSON.stringify({ title: "" }) }).catch((e) => toast(e.message));
      switchView("chat");
    });
    $("toggleIncognitoBtn")?.addEventListener("click", async () => {
      try {
        const d = await api("/api/incognito", { method: "POST", body: JSON.stringify({ active: !state.incognito }) });
        state.incognito = Boolean(d.active);
        syncBadgesAndMeta();
      } catch (err) { toast(err.message); }
    });

    $("notesSearchInput")?.addEventListener("input", () => loadViewData("knowledge"));
    $("saveNoteForm")?.addEventListener("submit", async (e) => {
      e.preventDefault();
      try {
        const typed = $("noteTitleInput").value.trim();
        if (!typed) {
          toast(t("errEmpty"), "warn");
          $("noteTitleInput").focus();
          return;
        }
        const res = await api("/api/notes", {
          method: "POST",
          body: JSON.stringify({ title: typed, text: $("noteBodyInput").value }),
        });
        // The store may clean the name (e.g. drops "/" and ".."): show the name it was saved as.
        const saved = res.title || typed;
        $("noteTitleInput").value = saved;
        $("deleteNoteBtn")?.classList.remove("hidden");
        toast(saved !== typed ? window.JarvisI18n.tr("noteSavedAs", { n: saved }) : t("noteSaved"));
        loadViewData("knowledge");
      } catch (err) { toast(err.message); }
    });
    $("deleteNoteBtn")?.addEventListener("click", async () => {
      const title = $("noteTitleInput").value.trim();
      if (!title) return;
      const ok = await UI().confirmDialog({
        title: t("deleteNoteTitle"),
        body: window.JarvisI18n.tr("deleteNoteBody", { n: title }),
        confirmLabel: t("uiDelete"),
        danger: true,
      });
      if (!ok) return;
      try {
        await api(`/api/notes/${encodeURIComponent(title)}`, { method: "DELETE" });
        $("noteTitleInput").value = "";
        $("noteBodyInput").value = "";
        $("deleteNoteBtn").classList.add("hidden");
        loadViewData("knowledge");
      } catch (err) { toast(err.message); }
    });

    $("permissionModeSelect")?.addEventListener("change", async (e) => {
      try {
        await api("/api/permissions", { method: "POST", body: JSON.stringify({ mode: e.target.value }) });
        toast(`${t("securityModeUpdated")}: ${UI()?.permLabel(e.target.value) || e.target.value}`);
      } catch (err) {
        toast(err.message);
        e.target.value = state.permissions;
      }
    });
    $("auditSearchInput")?.addEventListener("input", () => refreshAudit());
    $("auditDecisionSelect")?.addEventListener("change", () => refreshAudit());

    $("teachModeForm")?.addEventListener("submit", async (e) => {
      e.preventDefault();
      const btn = $("teachModeBtn");
      const recording = (state.modesData && state.modesData.recording) || "";
      if (btn) btn.disabled = true;
      try {
        if (recording) {
          const d = await api("/api/modes/teach/done", { method: "POST", body: "{}" });
          const n = (d.steps || []).length;
          toast(window.JarvisI18n?.tr ? window.JarvisI18n.tr("teachModeSaved", { n }) : `✓ ${n}`);
          if ($("modeNameInput")) $("modeNameInput").value = "";
        } else {
          const name = $("modeNameInput")?.value.trim() || "";
          if (!name) return;
          await api(`/api/modes/${encodeURIComponent(name)}/teach`, { method: "POST", body: "{}" });
        }
      } catch (err) {
        toast(err.message);
      } finally {
        if (btn) btn.disabled = false;
        loadViewData("workflows");
      }
    });
    $("reloadMcpBtn")?.addEventListener("click", async () => {
      try {
        await api("/api/mcp/reload", { method: "POST", body: "{}" });
        toast(t("mcpReloaded"));
        loadViewData("tools");
      } catch (err) { toast(err.message); }
    });

    $("startRunForm")?.addEventListener("submit", async (e) => {
      e.preventDefault();
      try {
        await api("/api/runs", { method: "POST", body: JSON.stringify({ goal: $("runGoalInput").value.trim() }) });
        $("runGoalInput").value = "";
        loadViewData("workflows");
      } catch (err) { toast(err.message); }
    });

    // Global Keyboard Shortcuts (Ctrl+K search, Escape closes modals/sidebar)
    document.addEventListener("keydown", (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        $("globalSearchInput")?.focus();
      } else if (e.key === "Escape") {
        if ($("settingsModal") && !$("settingsModal").classList.contains("hidden")) {
          closeSettings();
        }
        $("sidebar")?.classList.remove("open");
      }
    });
    setupGlobalSearch();

    window.addEventListener("jarvis:lang", () => {
      updateClock();
      setSystemState(state.sysState);
      syncBadgesAndMeta();
      if ($("chatSpeakToggle")) {
        $("chatSpeakToggle").textContent = state.autoSpeak ? t("autoSpeakOn") : t("autoSpeakOff");
      }
      syncScreenAttachBtn();
      // Redraw what is on screen so generated text follows the new language too.
      V.renderChat(state.messages, state.streaming, chatHandlers());
      if (state.modelsData) V.renderLlmStatus(state.modelsData, state.model, openProviders);
      refreshMemory($("memorySearchInput")?.value || "");
      if (state.view && state.view !== "overview") loadViewData(state.view);
    });
  }

  document.addEventListener("DOMContentLoaded", () => {
    bindEvents();
    bootstrap();
  });
})();
