/* JARVIS — shared UI helpers: toasts with undo, in-app dialogs, friendly errors, dates. */
(function () {
  "use strict";

  const I = () => window.JarvisI18n;
  const t = (k) => (I() ? I().t(k) : k);
  const tr = (k, v) => (I() && I().tr ? I().tr(k, v) : t(k));
  const isAr = () => I()?.lang === "ar";

  I()?.add({
    uiConfirm: ["تأكيد", "Confirm"],
    uiCancel: ["إلغاء", "Cancel"],
    uiOk: ["حسنًا", "OK"],
    uiDelete: ["حذف", "Delete"],
    uiUndo: ["تراجع", "Undo"],
    uiDeleted: ["حُذف: {n}", "Deleted: {n}"],
    uiToday: ["اليوم", "Today"],
    uiTomorrow: ["غدًا", "Tomorrow"],
    uiYesterday: ["أمس", "Yesterday"],
    errNoProvider: [
      "لا يوجد مزوّد ذكاء جاهز لهذا النموذج. افتح الإعدادات ← المزوّدون واربط واحدًا.",
      "No AI provider is ready for this model. Open Settings → Providers and connect one.",
    ],
    errNoKey: ["مفتاح API غير موجود. أضفه من الإعدادات ← المزوّدون.", "API key missing. Add it in Settings → Providers."],
    errEmptyTask: ["اكتب نص المهمة أولًا.", "Write the task text first."],
    errEmpty: ["الحقل فارغ.", "This field is empty."],
    errDenied: ["رُفض الإذن.", "Permission was denied."],
    errNetwork: ["تعذّر الاتصال بـ Jarvis. تأكد أنه يعمل.", "Could not reach Jarvis. Make sure it is running."],
    errRate: ["المزوّد مشغول أو تجاوزت الحد. جرّب بعد قليل.", "The provider is busy or rate-limited. Try again shortly."],
    errNotFound: ["العنصر غير موجود (ربما حُذف).", "Item not found (it may have been deleted)."],
    connectProvider: ["اربط مزودًا", "Connect a provider"],
    errDetails: ["التفاصيل", "Details"],
    clearMemoryTitle: ["مسح كل الذاكرة؟", "Clear all memory?"],
    clearMemoryBody: [
      "سيُحذف {n} من الحقائق المحفوظة نهائيًا، ولا يمكن التراجع عن ذلك.",
      "{n} stored facts will be deleted for good. This cannot be undone.",
    ],
    deleteNoteTitle: ["حذف الملاحظة؟", "Delete this note?"],
    deleteNoteBody: ["ستُحذف الملاحظة «{n}» نهائيًا.", "The note “{n}” will be deleted for good."],
    memEmptyGraph: ["لا توجد ذكريات بعد", "No memories yet"],
    noAgentsYet: ["لا يوجد وكلاء يعملون الآن.", "No agents are running."],
    startAgentCta: ["تشغيل وكيل", "Start an agent"],
    agentRunning: ["يعمل", "Running"],
    agentStopped: ["متوقف", "Stopped"],
    noProvidersYet: ["لم يُربط أي مزوّد ذكاء بعد.", "No AI provider is connected yet."],
    connectedCount: ["{n} متصل", "{n} connected"],
    noneConnected: ["غير متصل", "None connected"],
    runningCount: ["{n} قيد التشغيل", "{n} running"],
    storedCount: ["{n} محفوظة", "{n} stored"],
    inUse: ["قيد الاستخدام", "In use"],
    reminderWord: ["تذكير", "Reminder"],
    taskWord: ["مهمة", "Task"],
    scheduledWord: ["مجدول", "Scheduled"],
    permStrict: ["صارم", "Strict"],
    permBalanced: ["متوازن", "Balanced"],
    permFull: ["كامل", "Full"],
    feedTagApprove: ["موافقة", "APPROVE"],
    feedTagTask: ["مهمة", "TASK"],
    feedTagTool: ["أداة", "TOOL"],
    feedTagErr: ["خطأ", "ERROR"],
    feedTagLive: ["مباشر", "LIVE"],
    feedNominal: ["كل أنظمة Jarvis تعمل بشكل طبيعي", "All JARVIS subsystems nominal"],
    feedNeedsApproval: ["بانتظار موافقتك", "Waiting for your approval"],
    feedFailed: ["فشل", "failed"],
    ev_tool_call: ["استدعاء أداة", "Tool call"],
    ev_tool_result: ["نتيجة أداة", "Tool result"],
    ev_error: ["خطأ", "Error"],
    ev_user_text: ["رسالة منك", "Your message"],
    ev_assistant_done: ["رد Jarvis", "Jarvis replied"],
    ev_council_start: ["بدأ نقاش المجلس", "Council debate started"],
    ev_council_phase: ["المجلس: مرحلة جديدة", "Council: new phase"],
    ev_council_turn: ["المجلس: دور متحدث", "Council: speaker turn"],
    ev_council_message: ["المجلس: رسالة", "Council: message"],
    ev_council_done: ["انتهى نقاش المجلس", "Council debate finished"],
    ev_council_error: ["فشل نقاش المجلس", "Council debate failed"],
    ev_agent_start: ["بدأ وكيل", "Agent started"],
    ev_agent_done: ["انتهى وكيل", "Agent finished"],
    ev_agent_error: ["فشل وكيل", "Agent failed"],
    ev_add_task: ["أُضيفت مهمة", "Task added"],
    ev_reminder: ["تذكير", "Reminder"],
    ev_task_run: ["تشغيل مهمة", "Task run"],
    ev_model_fallback: ["انتقل إلى نموذج احتياطي", "Switched to a fallback model"],
    ev_log: ["سجل", "Log"],
    ev_event: ["حدث", "Event"],
    // Keys the other modules used with an English fallback only.
    copyBtn: ["نسخ", "Copy"],
    openBtn: ["فتح", "Open"],
    renameBtn: ["إعادة تسمية", "Rename"],
    renamePrompt: ["العنوان الجديد للمحادثة:", "New conversation title:"],
    renameTitle: ["إعادة تسمية المحادثة", "Rename conversation"],
    mcpNoServers: ["لا توجد خوادم MCP خارجية مهيأة.", "No external MCP servers configured."],
    aiDefaultsRestored: ["استُعيدت إعدادات الذكاء الافتراضية", "AI defaults restored"],
    allProviders: ["كل المزوّدين", "All Providers"],
    audarBootstrapped: ["جُهّزت مراجع لهجات Audar", "Audar dialect references prepared"],
    audarNotInstalled: ["محرك Audar المحلي غير مثبت", "Audar local engine not installed"],
    audarReady: ["Audar جاهز", "Audar Ready"],
    charsLeft: ["حرفًا متبقيًا", "chars left"],
    defaultModelLbl: ["الافتراضي", "Default"],
    fallbackExists: ["النموذج موجود أصلًا في الاحتياطي", "Model is already in fallbacks"],
    fallbacksSaved: ["حُدّثت النماذج الاحتياطية", "Fallback models updated"],
    fullNotRestored: ["لا يُستعاد وضع الأذونات الكامل تلقائيًا أبدًا", "Full permission mode is never restored silently"],
    micBootingSub: ["جارٍ تجهيز الميكروفون ونماذج الكلام", "Warming up microphone & speech models"],
    micClickInterrupt: ["اضغط «إيقاف» لمقاطعة الكلام", "Click Stop to interrupt speech"],
    micHandsFree: ["الميكروفون يعمل — استماع دون استخدام اليدين", "MIC ACTIVE — Hands-Free Listening"],
    micHandsFreeSub: ["الاستماع المستمر مفعّل", "Hands-free loop active"],
    micSpeaking: ["Jarvis يتحدث — الصوت يعمل", "JARVIS SPEAKING — Audio Active"],
    micSpeakNow: ["تحدث الآن — الميكروفون يلتقط الصوت", "Speak now — microphone is capturing audio"],
    micStarting: ["جارٍ تشغيل الميكروفون…", "MIC STARTING — Initializing..."],
    micStartingShort: ["جارٍ التشغيل…", "Starting..."],
    micStopped: ["أُوقف الميكروفون", "Microphone stopped"],
    micThinking: ["الميكروفون يعمل — جارٍ المعالجة…", "MIC ACTIVE — Processing..."],
    modelSwitched: ["النموذج", "Model"],
    noFallbacks: ["لا توجد نماذج احتياطية مهيأة.", "No fallback models configured."],
    noneLbl: ["لا شيء", "None"],
    personaAuto: ["تلقائي", "Auto"],
    profileSaved: ["حُفظت إعدادات الصوت والملف الشخصي", "Voice & profile settings saved"],
    providersRefreshed: ["حُدّثت قائمة المزوّدين", "Providers refreshed"],
    savedModelLbl: ["المحفوظ", "Saved"],
    selectAudioFile: ["اختر ملف صوت (WAV) أولًا", "Choose a WAV/audio clip first"],
    selectFallbackPh: ["اختر نموذجًا احتياطيًا…", "Select fallback model..."],
    selectVoiceFirst: ["اختر معرّف الصوت أولًا", "Select a target voice ID first"],
    speechInterrupted: ["قوطع الكلام", "Speech interrupted"],
    stopBtn: ["إيقاف", "Stop"],
    stopMicBtn: ["إيقاف الميكروفون", "Stop Mic"],
    submodelDefault: ["الافتراضي", "Default"],
    systemDefaultDevice: ["جهاز النظام الافتراضي", "System Default"],
    testingVoice: ["جارٍ اختبار الصوت…", "Testing voice..."],
    useBtn: ["استخدام", "Use"],
    voiceCloned: ["نُسخ الصوت", "Voice cloned"],
    voiceLockedMsg: ["انتقل إلى الوضع المخصص لنسخ صوت", "Switch to Custom mode to clone a voice"],
    voicesCount: ["أصوات", "voices"],
    voiceTestOk: ["جارٍ تشغيل العينة", "Playing sample"],
    navGroupMain: ["الرئيسية", "Main"],
    navGroupAuto: ["الأتمتة", "Automation"],
    navGroupPersonal: ["شخصي", "Personal"],
    navGroupBuild: ["البناء", "Build"],
    navGroupSystem: ["النظام", "System"],
    voiceCardToggle: ["طي أو فتح بطاقة الصوت", "Collapse or expand the voice card"],
    searchNoResults: ["لا نتائج لـ «{q}»", "No results for “{q}”"],
    searchGroupPages: ["الأقسام", "Pages"],
    searchGroupTasks: ["المهام", "Tasks"],
    searchGroupNotes: ["الملاحظات", "Notes"],
    searchGroupConvs: ["المحادثات", "Conversations"],
    searchGroupMemory: ["الذاكرة", "Memory"],
    memorySub: ["حقائق طويلة المدى وخريطة معرفية", "Long-term semantic facts & knowledge graph"],
    diskLbl: ["القرص", "Disk"],
    coreSub: ["نواة الذكاء", "AI CORE"],
    operatorDefault: ["المشغّل", "Operator"],
    agentNeedsProvider: [
      "اربط مزوّد ذكاء واحدًا على الأقل قبل تشغيل وكيل.",
      "Connect at least one AI provider before launching an agent.",
    ],
    providerModelsTitle: ["نماذج {n}", "{n} models"],
    providerModelsBody: [
      "اختر النموذج الذي يستخدمه Jarvis في المحادثة.",
      "Choose the model Jarvis uses for chat.",
    ],
    providerSettings: ["إعدادات المزوّدين", "Provider settings"],
    modelNowActive: ["النموذج النشط الآن: {n}", "Active model is now: {n}"],
    moveUp: ["نقل لأعلى", "Move up"],
    moveDown: ["نقل لأسفل", "Move down"],
    removeBtn: ["إزالة", "Remove"],
    noteSavedAs: ["حُفظت باسم: {n}", "Saved as: {n}"],
    taskAdded: ["أُضيفت المهمة", "Task added"],
    factAdded: ["حُفظت الحقيقة في الذاكرة", "Fact saved to memory"],
    reminderAdded: ["ضُبط التذكير", "Reminder set"],
    approvalMore: ["+{n} أخرى", "+{n} more"],
    approvedToast: ["تمت الموافقة", "Approved"],
    deniedToast: ["تم الرفض", "Denied"],
    deleteModeTitle: ["حذف هذا الوضع؟", "Delete this mode?"],
    deleteModeBody: ["سيُحذف الوضع «{n}» وخطواته.", "The mode “{n}” and its steps will be deleted."],
  });

  /* ---------- toasts ---------- */
  const recent = new Map(); // text -> time, to drop duplicates

  function toast(msg, kind = "", opts = {}) {
    const stack = document.getElementById("toastStack");
    if (!stack || !msg) return null;
    const text = String(msg);
    const now = Date.now();
    if (!opts.action && recent.has(text) && now - recent.get(text) < 3000) return null;
    recent.set(text, now);
    if (recent.size > 50) recent.clear();

    const el = document.createElement("div");
    el.className = "toast" + (kind ? ` ${kind}` : "");
    el.setAttribute("role", kind === "err" ? "alert" : "status");
    const span = document.createElement("span");
    span.textContent = text;
    el.appendChild(span);
    let closed = false;
    const close = () => { if (!closed) { closed = true; el.remove(); } };
    if (opts.action) {
      el.classList.add("has-action");
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "toast-action";
      btn.textContent = opts.action.label;
      btn.addEventListener("click", () => { close(); opts.action.fn(); });
      el.appendChild(btn);
    }
    stack.appendChild(el);
    setTimeout(close, opts.timeout || (kind === "err" ? 6000 : 3600));
    return { el, close };
  }

  /**
   * Remove something now, really delete it a few seconds later unless the user undoes.
   * hide(): take it off the screen. restore(): put it back. commit(): the real delete.
   */
  function undoable({ label, hide, restore, commit, delay = 5000 }) {
    hide?.();
    let done = false;
    const timer = setTimeout(async () => {
      done = true;
      try { await commit(); } catch (err) { restore?.(); toast(friendlyError(err), "err"); }
    }, delay);
    const flush = () => { if (!done) { clearTimeout(timer); done = true; Promise.resolve(commit()).catch(() => {}); } };
    window.addEventListener("beforeunload", flush, { once: true });
    toast(tr("uiDeleted", { n: label || "" }), "", {
      timeout: delay,
      action: {
        label: t("uiUndo"),
        fn: () => {
          if (done) return;
          done = true;
          clearTimeout(timer);
          window.removeEventListener("beforeunload", flush);
          restore?.();
        },
      },
    });
  }

  /* ---------- dialogs ---------- */
  function buildDialog({ title, body, input, multiline, value, placeholder, confirmLabel, danger }) {
    const dlg = document.createElement("dialog");
    dlg.className = "ui-dialog";
    dlg.setAttribute("aria-labelledby", "uiDlgTitle");
    const form = document.createElement("form");
    form.method = "dialog";
    const h = document.createElement("h3");
    h.id = "uiDlgTitle";
    h.textContent = title || "";
    form.appendChild(h);
    if (body) {
      const p = document.createElement("p");
      p.className = "ui-dialog-body";
      p.textContent = body;
      form.appendChild(p);
    }
    let field = null;
    if (input) {
      field = document.createElement(multiline ? "textarea" : "input");
      field.className = multiline ? "hud-textarea" : "hud-input";
      field.dir = "auto";
      if (multiline) field.rows = 4;
      field.value = value || "";
      field.placeholder = placeholder || "";
      form.appendChild(field);
    }
    const row = document.createElement("div");
    row.className = "ui-dialog-actions";
    const cancel = document.createElement("button");
    cancel.type = "button";
    cancel.className = "hud-btn";
    cancel.textContent = t("uiCancel");
    const ok = document.createElement("button");
    ok.type = "submit";
    ok.value = "ok";
    ok.className = "hud-btn " + (danger ? "danger" : "primary");
    ok.textContent = confirmLabel || t("uiConfirm");
    row.append(cancel, ok);
    form.appendChild(row);
    dlg.appendChild(form);
    document.body.appendChild(dlg);
    return { dlg, form, field, cancel, ok };
  }

  function openDialog(opts) {
    return new Promise((resolve) => {
      const { dlg, form, field, cancel } = buildDialog(opts);
      let result = null;
      cancel.addEventListener("click", () => dlg.close());
      form.addEventListener("submit", (e) => {
        if (field) {
          e.preventDefault();
          const v = field.value.trim();
          if (!v) { field.focus(); return; }
          result = v;
          dlg.close();
        } else {
          result = true;
        }
      });
      if (field && opts.multiline) {
        field.addEventListener("keydown", (e) => {
          if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) form.requestSubmit();
        });
      }
      dlg.addEventListener("close", () => {
        dlg.remove();
        resolve(field ? result : Boolean(result));
      });
      dlg.showModal();
      (field || (opts.danger ? cancel : form.querySelector("[type=submit]")))?.focus();
      if (field && !opts.multiline) field.select();
    });
  }

  /** A list to choose from: resolves to the chosen item's value, or null. */
  function pickDialog({ title, body, items, actionLabel }) {
    return new Promise((resolve) => {
      const dlg = document.createElement("dialog");
      dlg.className = "ui-dialog";
      dlg.setAttribute("aria-labelledby", "uiPickTitle");
      const h = document.createElement("h3");
      h.id = "uiPickTitle";
      h.textContent = title || "";
      dlg.appendChild(h);
      if (body) {
        const p = document.createElement("p");
        p.className = "ui-dialog-body";
        p.textContent = body;
        dlg.appendChild(p);
      }
      const list = document.createElement("div");
      list.className = "ui-pick-list";
      let result = null;
      (items || []).forEach((it) => {
        const row = document.createElement("div");
        row.className = "ui-pick-row" + (it.current ? " current" : "");
        const name = document.createElement("span");
        name.className = "ui-pick-name";
        name.dir = "auto";
        name.textContent = it.label;
        row.appendChild(name);
        if (it.current) {
          const tag = document.createElement("span");
          tag.className = "feed-tag ok";
          tag.textContent = t("inUse");
          row.appendChild(tag);
        } else {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "hud-btn sm primary";
          btn.textContent = actionLabel || t("useBtn");
          btn.addEventListener("click", () => { result = it.value; dlg.close(); });
          row.appendChild(btn);
        }
        list.appendChild(row);
      });
      dlg.appendChild(list);
      const actions = document.createElement("div");
      actions.className = "ui-dialog-actions";
      const close = document.createElement("button");
      close.type = "button";
      close.className = "hud-btn";
      close.textContent = t("uiCancel");
      close.addEventListener("click", () => dlg.close());
      actions.appendChild(close);
      dlg.appendChild(actions);
      document.body.appendChild(dlg);
      dlg.addEventListener("close", () => { dlg.remove(); resolve(result); });
      dlg.showModal();
      (list.querySelector("button") || close).focus();
    });
  }

  const confirmDialog = (opts) => openDialog({ ...opts, input: false });
  const promptDialog = (opts) => openDialog({ ...opts, input: true });

  /* ---------- errors ---------- */
  const ERROR_RULES = [
    // Only messages that come from the AI provider layer; other "not configured" errors
    // (mail, voice…) keep their own text.
    [/unknown provider|no model can be called|^provider '[^']+' is not configured$/i, "errNoProvider"],
    [/^[\w.-]+: missing API key\b/i, "errNoKey"],
    [/^empty task text$/i, "errEmptyTask"],
    [/^empty (message|text|name|title|note)$/i, "errEmpty"],
    [/^permission denied by the user$/i, "errDenied"],
    [/failed to fetch|networkerror|load failed/i, "errNetwork"],
    [/HTTP 429\b|rate.?limit/i, "errRate"],
    [/^HTTP 404$|^not found$/i, "errNotFound"],
  ];

  function friendlyError(err) {
    const raw = String(err?.message ?? err ?? "").trim();
    for (const [re, key] of ERROR_RULES) {
      if (re.test(raw)) return t(key);
    }
    return raw || t("statusError");
  }

  function isProviderError(err) {
    const raw = String(err?.message ?? err ?? "");
    return ERROR_RULES.slice(0, 2).some(([re]) => re.test(raw));
  }

  /* ---------- dates ---------- */
  function dayDiff(a, b) {
    const d = (x) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
    return Math.round((d(a) - d(b)) / 86400000);
  }

  function fmtWhen(value) {
    if (!value) return "";
    const date = typeof value === "number" ? new Date(value < 1e12 ? value * 1000 : value) : new Date(value);
    if (Number.isNaN(date.getTime())) return String(value);
    const locale = isAr() ? "ar" : "en";
    const time = new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit" }).format(date);
    const diff = dayDiff(date, new Date());
    if (diff === 0) return `${t("uiToday")} ${time}`;
    if (diff === 1) return `${t("uiTomorrow")} ${time}`;
    if (diff === -1) return `${t("uiYesterday")} ${time}`;
    const sameYear = date.getFullYear() === new Date().getFullYear();
    const day = new Intl.DateTimeFormat(locale, {
      weekday: Math.abs(diff) < 7 ? "long" : undefined,
      day: Math.abs(diff) < 7 ? undefined : "numeric",
      month: Math.abs(diff) < 7 ? undefined : "short",
      year: sameYear ? undefined : "numeric",
    }).format(date);
    return `${day} ${time}`;
  }

  function fmtRelative(value) {
    const date = new Date(value);
    if (Number.isNaN(date.getTime())) return "";
    const sec = Math.round((date.getTime() - Date.now()) / 1000);
    const rtf = new Intl.RelativeTimeFormat(isAr() ? "ar" : "en", { numeric: "auto" });
    const abs = Math.abs(sec);
    if (abs < 60) return rtf.format(sec, "second");
    if (abs < 3600) return rtf.format(Math.round(sec / 60), "minute");
    if (abs < 86400) return rtf.format(Math.round(sec / 3600), "hour");
    return rtf.format(Math.round(sec / 86400), "day");
  }

  /** "snake_case_event" -> "Snake case event" */
  function humanize(name) {
    const s = String(name || "").replace(/[_-]+/g, " ").trim();
    return s ? s[0].toUpperCase() + s.slice(1) : "";
  }

  /** A readable, translated name for an internal event / tool name. */
  function eventLabel(name) {
    const key = `ev_${name}`;
    const val = t(key);
    return val && val !== key ? val : humanize(name);
  }

  function permLabel(mode) {
    const key = `perm${String(mode || "")[0]?.toUpperCase() || ""}${String(mode || "").slice(1)}`;
    const val = t(key);
    return val && val !== key ? val : String(mode || "");
  }

  window.JarvisUI = {
    eventLabel,
    permLabel,
    toast,
    undoable,
    confirmDialog,
    promptDialog,
    pickDialog,
    friendlyError,
    isProviderError,
    fmtWhen,
    fmtRelative,
    humanize,
  };
})();
