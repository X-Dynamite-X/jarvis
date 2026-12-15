/* JARVIS Command Center — Task Center, Security, Mail, Hermes settings and live alerts.
 * Mounted into the section roots of index.html; app.js forwards views and events here. */
(function () {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const I18N = window.JarvisI18n;

  I18N?.add({
    // navigation & headers
    navBoard: ["مركز المهام", "Task Center"],
    boardSub: ["Hermes · مهام Jarvis · الوكلاء · المجلس", "Hermes · Jarvis tasks · agents · council"],
    navSecurity: ["الأمان", "Security"],
    securitySub: ["مراقبة الجدار الناري والمنافذ ومحاولات الدخول", "Firewall, open ports and login attempts"],
    navInbox: ["البريد", "Mail"],
    inboxSub: ["يقرأ Gmail ويقترح مهامًا وتذكيرات (قراءة فقط)", "Reads Gmail and proposes tasks and reminders (read-only)"],
    tabHermes: ["Hermes", "Hermes"],

    // task center
    boardPh: ["اكتب المهمة كما تقولها…", "Write the task the way you would say it…"],
    boardSend: ["أرسل", "Send"],
    boardSent: ["✓ أُرسلت", "✓ Sent"],
    kindHermes: ["Hermes — بحث طويل في الخلفية", "Hermes — long research in the background"],
    kindTask: ["Jarvis — مهمة بخطوات على هذا الجهاز", "Jarvis — a task in steps on this computer"],
    kindAgent: ["وكيل موازٍ — سؤال مستقل", "Parallel agent — a separate question"],
    hintHermes: ["يعمل في حاويته المعزولة ويبحث في الويب. اليوم: {r} من {l}.", "Works in its isolated container and searches the web. Today: {r} of {l}."],
    hintHermesOff: ["Hermes مطفأ: شغّله من الإعدادات ← Hermes.", "Hermes is off: switch it on in Settings → Hermes."],
    hintTask: ["يخطط بخطوات وينفّذها بأدوات هذا الجهاز ثم يتحقق. النموذج: {m}", "Plans steps, does them with this computer's tools, then checks. Model: {m}"],
    hintAgent: ["نسخة مستقلة من Jarvis تجيب بلا أن تقطع محادثتك. النموذج: {m}", "A separate Jarvis that answers without interrupting you. Model: {m}"],
    filterAll: ["الكل", "All"],
    filterRunning: ["قيد العمل", "Running"],
    k_hermes: ["Hermes", "Hermes"],
    k_task: ["مهمة Jarvis", "Jarvis task"],
    k_agent: ["وكيل", "Agent"],
    k_council: ["المجلس", "Council"],
    bs_running: ["يعمل", "Running"],
    bs_waiting: ["ينتظرك", "Waiting for you"],
    bs_done: ["تم", "Done"],
    bs_failed: ["لم تكتمل", "Not completed"],
    bs_stopped: ["أُوقفت", "Stopped"],
    bResult: ["النتيجة", "Result"],
    bStop: ["إيقاف", "Stop"],
    bContinue: ["أكمل", "Continue"],
    bPause: ["إيقاف مؤقت", "Pause"],
    bResume: ["متابعة", "Resume"],
    bSteer: ["وجّه", "Steer"],
    bSteerPh: ["مثال: ركّز على السعر", "e.g. focus on the price"],
    bAnswer: ["أجب", "Answer"],
    bDelete: ["حذف", "Delete"],
    bCopy: ["نسخ", "Copy"],
    bCopied: ["✓ نُسخت النتيجة", "✓ Result copied"],
    bCouncil: ["افتح في المجلس", "Open in Council"],
    bFellBack: ["(بديل)", "(fallback)"],
    boardEmpty: ["لا شيء هنا بعد.", "Nothing here yet."],

    // security
    secScore: ["مؤشر الحماية", "Defense score"],
    secRescan: ["⟳ إعادة الفحص", "⟳ Rescan"],
    secFirewall: ["الجدار الناري", "Firewall"],
    secExposed: ["خدمات مكشوفة", "Exposed services"],
    secConn: ["اتصالات / خارجية", "Connections / external"],
    secAuth: ["فشل الدخول / sudo (24س)", "Failed logins / sudo (24h)"],
    secFindings: ["المخاطر المكتشفة", "Findings"],
    secPorts: ["المنافذ المفتوحة", "Open ports"],
    secNoFindings: ["لا مخاطر ظاهرة.", "No visible risks."],
    secNoPorts: ["لا منافذ مكشوفة للشبكة.", "No ports exposed to the network."],
    secCheckedAt: ["آخر فحص {t}", "Checked {t}"],
    lvl_LOW: ["منخفض", "Low"],
    lvl_GUARDED: ["محمي", "Guarded"],
    lvl_ELEVATED: ["مرتفع نسبيًا", "Elevated"],
    lvl_MEDIUM: ["متوسط", "Medium"],
    lvl_HIGH: ["مرتفع", "High"],
    lvl_CRITICAL: ["حرج", "Critical"],

    // inbox
    inboxConnect: ["ربط Gmail", "Connect Gmail"],
    inboxSort: ["تصنيف المهم", "Find what matters"],
    inboxOff: ["فصل", "Disconnect"],
    inboxNoId: ["أضف GOOGLE_CLIENT_ID و GOOGLE_CLIENT_SECRET في ملف .env أولًا.", "Add GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET to .env first."],
    inboxReady: ["متصل — قراءة فقط", "Connected, read-only"],
    inboxIdle: ["غير متصل", "Not connected"],
    inboxWait: ["أكمل تسجيل الدخول في الصفحة المفتوحة…", "Finish signing in on the opened page…"],
    inboxNone: ["لا شيء مهم.", "Nothing important."],
    inboxSorted: ["فحصت {n} رسالة ووجدت {k} اقتراحًا.", "Checked {n} emails, {k} suggestions."],
    inboxSortedNone: ["فحصت {n} رسالة من آخر {d} يوم: كلها نشرات أو إشعارات، لا شيء يحتاج مهمة أو تذكيرًا.", "Checked {n} emails from the last {d} days: newsletters and notices only, nothing to act on."],
    inboxAccept: ["أضف", "Add"],
    inboxDismiss: ["تجاهل", "Dismiss"],
    mailTitle: ["البريد الذي يقرؤه Jarvis", "Mail Jarvis can read"],
    mailHint: ["يقرأ Jarvis المرسل والعنوان والتاريخ ومقتطفًا قصيرًا فقط، لا نص الرسالة كاملًا.", "Jarvis reads the sender, subject, date and a short snippet only, never the full body."],
    mailSearchPh: ["ابحث في البريد (مثل from:bank أو فاتورة)", "Search mail (e.g. from:bank or invoice)"],
    mailFolderLbl: ["المجلد", "Folder"],
    mailF_inbox: ["الوارد", "Inbox"],
    mailF_unread: ["غير المقروء", "Unread"],
    mailF_important: ["المهم", "Important"],
    mailF_sent: ["المرسل", "Sent"],
    mailF_all: ["كل البريد", "All mail"],
    mailDaysLbl: ["المدة", "Period"],
    mailD_1: ["آخر يوم", "Last day"],
    mailD_7: ["آخر أسبوع", "Last week"],
    mailD_30: ["آخر شهر", "Last month"],
    mailD_365: ["آخر سنة", "Last year"],
    mailD_0: ["كل الوقت", "Any time"],
    mailFind: ["عرض", "Show"],
    mailMore: ["المزيد", "Load more"],
    mailEmpty: ["لا رسائل هنا.", "No messages here."],
    mailOpen: ["افتح في Gmail", "Open in Gmail"],
    mailRead: ["اقرأ", "Read"],
    mailFrom: ["من", "From"],
    mailTo: ["إلى", "To"],
    mailCc: ["نسخة", "Cc"],
    mailClose: ["إغلاق", "Close"],
    mailImages: ["إظهار الصور", "Show images"],
    mailImagesNote: ["الصور الخارجية محجوبة لأنها قد تُعلم المرسل أنك فتحت الرسالة.", "Outside images are blocked: they can tell the sender you opened the message."],
    mailAttach: ["المرفقات", "Attachments"],
    mailNoBody: ["هذه الرسالة بلا نص.", "This message has no text."],
    mailLoading: ["جارٍ فتح الرسالة…", "Opening the message…"],
    mailUnread: ["جديد", "New"],
    mailCount: ["{n} رسالة", "{n} messages"],
    mk_task: ["مهمة", "Task"],
    mk_reminder: ["تذكير", "Reminder"],
    mk_note: ["ملاحظة", "Note"],
    mk_ignore: ["تجاهل", "Ignore"],

    // hermes
    hermesTitle: ["وكيل Hermes في الخلفية", "Hermes background agent"],
    hermesHint: ["مطفأ: لا يستهلك شيئًا. مشغّل: ينام ولا يعمل إلا عند وجود مهمة، ثم ينام من جديد.", "Off: uses nothing. On: it sleeps, works only when there is a task, then sleeps again."],
    hermesOn: ["تشغيل Hermes", "Hermes on"],
    hermesInstall: ["تثبيت (نحو 3.3 GB)", "Install (about 3.3 GB)"],
    hermesStart: ["شغّله الآن", "Start now"],
    hermesStop: ["أوقف الحاوية", "Stop the container"],
    hermesPlace: ["مكان التشغيل", "Where it runs"],
    hermesHere: ["هذا الجهاز (Docker)", "This computer (Docker)"],
    hermesThere: ["جهاز آخر عبر SSH (Podman)", "Another machine over SSH (Podman)"],
    hermesRemote: ["عنوان الجهاز الآخر", "Address of the other machine"],
    hermesModelsTitle: ["النماذج، من الأفضل إلى الأقل", "Models, best first"],
    hermesModelsHint: ["يبدأ Hermes بالأول، وإذا لم يستطع الرد انتقل إلى التالي تلقائيًا.", "Hermes begins with the first; if it cannot answer it moves to the next by itself."],
    hermesTest: ["اختبر النماذج", "Test the models"],
    hermesTesting: ["يختبر النماذج…", "Testing the models…"],
    hermesTested: ["انتهى الاختبار: {n} من {t} جاهزة", "Test finished: {n} of {t} ready"],
    ht_ok: ["✓ جاهز · {s} ث", "✓ Ready · {s} s"],
    ht_no_tools: ["يرد لكنه لم يستخدم الأدوات", "Answers, but did not use the tool"],
    ht_busy: ["مشغول الآن أو بلغ حده", "Busy now or over its limit"],
    ht_credit: ["يطلب رصيدًا", "Asks for credit"],
    ht_key: ["المفتاح مفقود أو مرفوض", "Key missing or refused"],
    ht_missing: ["لا يوجد نموذج بهذا الاسم", "No model with this name"],
    ht_error: ["تعذّر الاتصال ({d})", "Could not be reached ({d})"],
    hermesProvider: ["مزود النموذج", "Model provider"],
    hermesChoose: ["اختر…", "Choose…"],
    hermesCustom: ["خادم مخصص أو محلي", "Custom or local server"],
    hermesKeyMissing: ["المفتاح {k} غير موجود في .env. أضفه ثم أعد تشغيل Jarvis.", "{k} is missing from .env. Add it and restart Jarvis."],
    hermesKeyReady: ["المفتاح {k} موجود.", "{k} is set."],
    hermesKeyCustom: ["المفتاح اختياري: {k} في .env.", "Optional key: {k} in .env."],
    hermesModel: ["اسم النموذج (سياق 64 ألف على الأقل)", "Model name (64k context or more)"],
    hermesUrl: ["رابط الخادم المتوافق مع OpenAI", "OpenAI-compatible server URL"],
    hermesAdd: ["أضف إلى القائمة", "Add to the list"],
    hermesAccess: ["ما يُسمح له به داخل حاويته", "What it may do inside its container"],
    hermesResearch: ["بحث وقراءة ويب فقط (الأقل خطرًا)", "Web search and reading only (safest)"],
    hermesBrowse: ["بحث ومتصفح", "Search and a browser"],
    hermesWork: ["بحث وملفات وطرفية في مجلد العمل", "Search, files and a terminal in its work folder"],
    hermesAccessResearch: ["لا ملفات ولا طرفية.", "No files and no terminal."],
    hermesAccessBrowse: ["يحتاج 2 GB ذاكرة على الأقل.", "Needs at least 2 GB of memory."],
    hermesAccessWork: ["الأوامر الخطرة تسألك، لكن أمرًا داخل الحاوية يستطيع قراءة مفتاح النموذج، والحاوية تصل إلى الإنترنت وشبكتك.", "Risky commands ask you, but a command inside the container can read the model key, and the container reaches the internet and your network."],
    hermesMemory: ["أقصى ذاكرة (GB)", "Memory limit (GB)"],
    hermesCpus: ["أقصى أنوية", "CPU limit"],
    hermesIdle: ["ينام بعد (دقيقة)", "Sleeps after (minutes)"],
    hermesTurns: ["أقصى خطوات للمهمة", "Steps per task"],
    hermesDaily: ["أقصى مهام في اليوم", "Tasks per day"],
    hermesSave: ["حفظ إعدادات Hermes", "Save Hermes settings"],
    hermesSaved: ["✓ حُفظت إعدادات Hermes", "✓ Hermes settings saved"],
    hermesNeedsApproval: ["هذا التغيير يحتاج موافقتك في «الموافقات المعلقة».", "This change needs your approval under Pending Approvals."],
    hermesUsage: ["اليوم: {r} من {l} مهام · {t} توكن", "Today: {r} of {l} tasks · {t} tokens"],
    hermesFolder: ["مجلد العمل: {p}", "Work folder: {p}"],
    hermesOpenBoard: ["افتح مركز المهام ✦", "Open the Task Center ✦"],
    hermesRemoveModel: ["إزالة", "Remove"],
    hs_off: ["مطفأ", "Off"],
    hs_not_installed: ["مشغّل، لكنه غير مثبت بعد", "On, but not installed yet"],
    hs_needs_setup: ["يحتاج إعدادًا", "Needs setup"],
    hs_sleeping: ["مشغّل ونائم (لا يستهلك ذاكرة)", "On and sleeping (uses no memory)"],
    hs_starting: ["يستيقظ…", "Waking up…"],
    hs_stopping: ["يتوقف…", "Stopping…"],
    hs_installing: ["يُنزَّل الآن…", "Downloading…"],
    hs_ready: ["يعمل وجاهز", "Running and ready"],
    hs_unreachable: ["الجهاز الآخر غير متاح", "The other machine is not reachable"],
    hr_starting: ["يبدأ", "Starting"],
    hr_running: ["يعمل", "Running"],
    hr_waiting: ["ينتظر موافقتك", "Waiting for your approval"],
    hr_done: ["تم", "Done"],
    hr_failed: ["لم تكتمل", "Not completed"],
    hr_stopped: ["أُوقفت", "Stopped"],

    // live alerts
    offerYes: ["نفّذ", "Do it"],
    offerNo: ["ليس الآن", "Not now"],
    reminderFired: ["⏰ تذكير: {t}", "⏰ Reminder: {t}"],
    timerFired: ["⏱ انتهى المؤقت: {t}", "⏱ Timer done: {t}"],
    downloadDone: ["⬇ اكتمل التنزيل: {n}", "⬇ Download finished: {n}"],
    runWaiting: ["مهمة Jarvis تسألك: {q}", "A Jarvis task asks you: {q}"],
    agentFinished: ["✓ أنهى الوكيل {n}", "✓ Agent {n} finished"],
    agentFailed: ["✕ فشل الوكيل {n}", "✕ Agent {n} failed"],
    approvalResolved: ["{tool}: {r}", "{tool}: {r}"],
    approvedWord: ["تمت الموافقة", "approved"],
    deniedWord: ["رُفض", "denied"],
  });

  const t = (k) => (I18N ? I18N.t(k) : k);
  const tr = (k, vars) => (I18N?.tr ? I18N.tr(k, vars) : t(k));

  let api = null;
  let toast = (m) => console.info(m);
  let hooks = {};

  function esc(str) {
    return String(str ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  function when(seconds) {
    if (!seconds) return "";
    const date = new Date(seconds * 1000);
    const same = date.toDateString() === new Date().toDateString();
    const locale = I18N?.lang === "ar" ? "ar" : "en";
    return date.toLocaleString(locale, same ? { timeStyle: "short" } : { dateStyle: "medium", timeStyle: "short" });
  }

  async function post(path, body) {
    return api(path, { method: "POST", body: JSON.stringify(body || {}) });
  }

  /* ======================================================================
     1. TASK CENTER (Hermes · Jarvis runs · agents · council)
     ====================================================================== */
  const board = { data: null, filter: "all", mounted: false, openOutputs: new Set() };
  const ACTIVE = new Set(["running", "waiting"]);

  function ensureBoardDom() {
    const root = $("boardSectionRoot");
    if (!root) return null;
    if (board.mounted && $("boardList")) return root;
    root.innerHTML = `
      <form class="hud-panel stack-form" id="boardForm">
        <textarea class="hud-textarea" id="boardText" rows="3" maxlength="8000" required placeholder="${esc(t("boardPh"))}"></textarea>
        <div class="inline-form">
          <select class="hud-select flex-2" id="boardKind" aria-label="${esc(t("navBoard"))}">
            <option value="hermes">${esc(t("kindHermes"))}</option>
            <option value="task">${esc(t("kindTask"))}</option>
            <option value="agent">${esc(t("kindAgent"))}</option>
          </select>
          <button class="hud-btn primary" type="submit" id="boardSendBtn">${esc(t("boardSend"))}</button>
        </div>
        <p class="row-sub" id="boardKindHint"></p>
      </form>
      <div class="inline-form x-filters" id="boardFilters" role="group"></div>
      <div class="list-stack" id="boardList"></div>
    `;
    board.mounted = true;
    $("boardKind").addEventListener("change", boardHint);
    $("boardForm").addEventListener("submit", async (e) => {
      e.preventDefault();
      const text = $("boardText").value.trim();
      if (!text) return;
      const btn = $("boardSendBtn");
      btn.disabled = true;
      try {
        applyBoard(await post("/api/board/start", { kind: $("boardKind").value, text }));
        $("boardText").value = "";
        toast(t("boardSent"));
      } catch (err) {
        toast(err.message);
      } finally {
        btn.disabled = false;
      }
    });
    return root;
  }

  function boardHint() {
    const el = $("boardKindHint");
    if (!el) return;
    const kind = $("boardKind").value;
    const d = board.data;
    if (kind === "hermes") {
      const u = d?.hermes?.usage;
      el.textContent = d?.hermes?.enabled ? tr("hintHermes", { r: u?.runs ?? 0, l: u?.limit ?? "?" }) : t("hintHermesOff");
      el.classList.toggle("warn", !d?.hermes?.enabled);
    } else {
      el.textContent = tr(kind === "task" ? "hintTask" : "hintAgent", { m: d?.model || "—" });
      el.classList.remove("warn");
    }
  }

  function boardActions(item) {
    const live = ACTIVE.has(item.state);
    const id = esc(item.id);
    const b = (label, act, cls = "") =>
      `<button class="hud-btn sm ${cls}" type="button" data-b-act="${act}" data-b-id="${id}" data-b-kind="${esc(item.kind)}">${esc(label)}</button>`;
    const out = [];
    if (item.kind === "hermes") {
      out.push(live ? b(t("bStop"), "hermes-stop", "danger") : b(t("bDelete"), "hermes-del"));
    } else if (item.kind === "task") {
      if (live) {
        const paused = item.raw_state === "paused";
        out.push(b(t(paused ? "bResume" : "bPause"), paused ? "run-resume" : "run-pause"));
        out.push(b(t("bStop"), "run-cancel", "danger"));
      } else if (item.raw_state === "interrupted" || item.raw_state === "done_unverified") {
        out.push(b(t("bContinue"), "run-continue", "primary"));
      }
    } else if (item.kind === "agent") {
      out.push(live ? b(t("bStop"), "agent-stop", "danger") : b(t("bDelete"), "agent-del"));
    } else if (item.kind === "council") {
      out.push(b(t("bCouncil"), "council-open"));
    }
    if (item.output) out.push(b(t("bCopy"), "copy"));
    return out.join("");
  }

  function boardCard(item) {
    const key = `${item.kind}:${item.id}`;
    const stTag = item.state === "done" ? "ok" : item.state === "failed" ? "err" : ACTIVE.has(item.state) ? "warn" : "";
    const open = ACTIVE.has(item.state) || board.openOutputs.has(key);
    let extra = "";
    if (item.kind === "hermes" && item.raw_state === "running") {
      extra += `<form class="inline-form x-inline" data-b-form="steer" data-b-id="${esc(item.id)}">
        <input class="hud-input flex-2" required placeholder="${esc(t("bSteerPh"))}">
        <button class="hud-btn sm" type="submit">${esc(t("bSteer"))}</button></form>`;
    }
    if (item.kind === "task" && item.raw_state === "waiting") {
      extra += `<form class="inline-form x-inline" data-b-form="answer" data-b-id="${esc(item.id)}">
        <input class="hud-input flex-2" required placeholder="${esc(item.error || t("bAnswer"))}">
        <button class="hud-btn sm primary" type="submit">${esc(t("bAnswer"))}</button></form>`;
    }
    return `
      <div class="row-card x-board-card" data-key="${esc(key)}">
        <div class="row-main">
          <div class="row-sub">
            <span class="feed-tag">${esc(t(`k_${item.kind}`))}</span>
            <span class="feed-tag ${stTag}">${esc(t(`bs_${item.state}`))}</span>
            <span class="muted">${esc(when(item.created))}</span>
          </div>
          <div class="row-title" dir="auto">${esc(item.title)}</div>
          ${item.detail ? `<div class="row-sub" dir="auto">${esc(item.detail)}</div>` : ""}
          ${item.model ? `<div class="row-sub">${esc(item.model)}${item.fell_back ? ` ${esc(t("bFellBack"))}` : ""}</div>` : ""}
          ${item.error && item.raw_state !== "waiting" ? `<div class="row-sub err">${esc(item.error)}</div>` : ""}
          ${item.output ? `<details class="x-output" data-key="${esc(key)}" ${open ? "open" : ""}><summary>${esc(t("bResult"))}</summary><pre dir="auto">${esc(item.output)}</pre></details>` : ""}
          ${extra}
        </div>
        <div class="row-actions">${boardActions(item)}</div>
      </div>`;
  }

  function renderBoard() {
    if (!ensureBoardDom() || !board.data) return;
    // Never re-render under the cursor while the user types an answer or a steer.
    const focused = document.activeElement;
    if (focused && focused.closest && focused.closest("#boardList form")) return;

    const items = board.data.items || [];
    const counts = { all: items.length, running: items.filter((i) => ACTIVE.has(i.state)).length };
    for (const k of ["hermes", "task", "agent", "council"]) counts[k] = items.filter((i) => i.kind === k).length;
    const filters = [
      ["all", t("filterAll")], ["running", t("filterRunning")], ["hermes", "Hermes"],
      ["task", t("k_task")], ["agent", t("k_agent")], ["council", t("k_council")],
    ];
    $("boardFilters").innerHTML = filters.map(([k, label]) =>
      `<button class="hud-btn sm ${board.filter === k ? "primary" : ""}" type="button" data-b-filter="${k}" aria-pressed="${board.filter === k}">${esc(label)} <b>${counts[k] || ""}</b></button>`
    ).join("");
    $("boardFilters").querySelectorAll("[data-b-filter]").forEach((btn) =>
      btn.addEventListener("click", () => { board.filter = btn.dataset.bFilter; renderBoard(); })
    );

    const shown = items.filter((i) =>
      board.filter === "all" ? true : board.filter === "running" ? ACTIVE.has(i.state) : i.kind === board.filter
    );
    const list = $("boardList");
    list.innerHTML = shown.map(boardCard).join("") || `<div class="muted">${esc(t("boardEmpty"))}</div>`;
    list.querySelectorAll("details.x-output").forEach((d) =>
      d.addEventListener("toggle", () => {
        if (d.open) board.openOutputs.add(d.dataset.key);
        else board.openOutputs.delete(d.dataset.key);
      })
    );
    list.querySelectorAll("[data-b-act]").forEach((btn) => btn.addEventListener("click", () => boardAct(btn)));
    list.querySelectorAll("form[data-b-form]").forEach((form) =>
      form.addEventListener("submit", async (e) => {
        e.preventDefault();
        const input = form.querySelector("input");
        const text = input.value.trim();
        if (!text) return;
        const id = encodeURIComponent(form.dataset.bId);
        const ok = form.dataset.bForm === "steer"
          ? await boardCall(`/api/hermes/tasks/${id}/steer`, "POST", { text })
          : await boardCall(`/api/runs/${id}/answer`, "POST", { answer: text });
        if (ok) { input.value = ""; input.blur(); loadBoard(); }
      })
    );

    const runBadge = $("boardBadge");
    if (runBadge) {
      runBadge.textContent = String(counts.running);
      runBadge.classList.toggle("hidden", !counts.running);
    }
    boardHint();
  }

  async function boardCall(path, method = "POST", body = {}) {
    try {
      const out = await api(path, method === "DELETE" ? { method } : { method, body: JSON.stringify(body) });
      if (out && out.items) applyBoard(out);
      else loadBoard();
      return true;
    } catch (err) {
      toast(err.message);
      return false;
    }
  }

  async function boardAct(btn) {
    const id = encodeURIComponent(btn.dataset.bId);
    const act = btn.dataset.bAct;
    const item = (board.data?.items || []).find((i) => String(i.id) === btn.dataset.bId && i.kind === btn.dataset.bKind);
    btn.disabled = true;
    switch (act) {
      case "hermes-stop": await boardCall(`/api/hermes/tasks/${id}/stop`, "POST", { text: "" }); break;
      case "hermes-del": await boardCall(`/api/board/hermes/${id}`, "DELETE"); break;
      case "run-pause": await boardCall(`/api/runs/${id}/pause`); break;
      case "run-resume": await boardCall(`/api/runs/${id}/resume`); break;
      case "run-cancel": await boardCall(`/api/runs/${id}/cancel`); break;
      case "run-continue": await boardCall(`/api/runs/${id}/continue`); break;
      case "agent-stop": await boardCall(`/api/agents/${id}/stop`); break;
      case "agent-del": await boardCall(`/api/board/agent/${id}`, "DELETE"); break;
      case "council-open": hooks.switchView?.("council"); break;
      case "copy":
        try {
          await navigator.clipboard.writeText(item?.output || "");
          toast(t("bCopied"));
        } catch (err) {
          toast(err.message);
        }
        break;
      default: break;
    }
    btn.disabled = false;
  }

  function applyBoard(data) {
    board.data = data;
    renderBoard();
  }

  async function loadBoard() {
    try {
      applyBoard(await api("/api/board"));
    } catch (err) {
      const list = $("boardList");
      if (list) list.innerHTML = `<div class="err">${esc(err.message)}</div>`;
    }
  }

  let boardTimer = 0;
  function boardSoon() {
    clearTimeout(boardTimer);
    boardTimer = setTimeout(() => {
      if (board.mounted || $("boardBadge")) loadBoard();
    }, 400);
  }

  /* ======================================================================
     2. SECURITY
     ====================================================================== */
  const RISKY_PORTS = new Set([21, 23, 135, 139, 445, 1433, 3306, 3389, 5432, 5900, 6379, 9200, 11211, 27017]);
  const sec = { mounted: false, timer: 0, last: null };

  function ensureSecurityDom() {
    const root = $("securitySectionRoot");
    if (!root) return null;
    if (sec.mounted && $("secGauge")) return root;
    root.innerHTML = `
      <div class="split-2">
        <article class="hud-panel">
          <header class="panel-head">
            <h2 class="panel-title">${esc(t("secScore"))}</h2>
            <button class="hud-btn sm" id="secRescanBtn" type="button">${esc(t("secRescan"))}</button>
          </header>
          <div class="x-sec-top">
            <svg class="x-sec-gauge" id="secGauge" viewBox="0 0 120 120" aria-hidden="true">
              <circle cx="60" cy="60" r="50" class="gauge-bg"></circle>
              <circle cx="60" cy="60" r="50" class="gauge-arc" id="secGaugeArc" stroke-dasharray="314.16" stroke-dashoffset="314.16" transform="rotate(-90 60 60)"></circle>
              <text x="60" y="58" text-anchor="middle" class="x-sec-score" id="secScore">--</text>
              <text x="60" y="78" text-anchor="middle" class="x-sec-level" id="secLevel"></text>
            </svg>
            <div class="list-stack flex-2" id="secStats"></div>
          </div>
          <p class="row-sub" id="secCheckedAt"></p>
        </article>
        <article class="hud-panel">
          <header class="panel-head"><h2 class="panel-title">${esc(t("secFindings"))}</h2></header>
          <div class="list-stack" id="secFindings"></div>
          <header class="panel-head" style="margin-top:10px"><h2 class="panel-title">${esc(t("secPorts"))}</h2></header>
          <div class="x-chips" id="secPorts"></div>
        </article>
      </div>`;
    sec.mounted = true;
    $("secRescanBtn").addEventListener("click", () => loadSecurity(true));
    return root;
  }

  function renderSecurity(data) {
    if (!ensureSecurityDom()) return;
    sec.last = data;
    const score = Math.max(0, Math.min(100, Math.round(data.score ?? 0)));
    const lvl = String(data.level || "").toUpperCase();
    const color = lvl === "CRITICAL" || lvl === "HIGH" ? "var(--red)"
      : lvl === "ELEVATED" || lvl === "MEDIUM" ? "var(--amber)"
      : lvl === "GUARDED" ? "var(--cyan)" : "var(--green)";
    const arc = $("secGaugeArc");
    arc.style.strokeDashoffset = String(314.16 * (1 - score / 100));
    arc.style.stroke = color;
    $("secScore").textContent = String(score);
    $("secLevel").textContent = lvl ? t(`lvl_${lvl}`) : "";

    const exposed = (data.listening || []).filter((s) => s.proto === "tcp" && s.scope !== "loopback");
    const ports = [...new Map(exposed.map((s) => [s.port, s])).values()].sort((a, b) => a.port - b.port);
    const fwOn = /enabled|active/i.test(data.firewall || "");
    const failed = data.failed_logins_24h || 0;
    const sudo = data.sudo_failures_24h || 0;
    const stat = (label, value, cls) =>
      `<div class="row-card"><div class="row-main"><div class="row-sub">${esc(label)}</div></div><strong class="${cls}">${esc(value)}</strong></div>`;
    $("secStats").innerHTML = [
      stat(t("secFirewall"), String(data.firewall || "--").toUpperCase(), fwOn ? "ok" : "err"),
      stat(t("secExposed"), String(ports.length), ports.some((p) => RISKY_PORTS.has(p.port)) ? "err" : ports.length ? "warn" : "ok"),
      stat(t("secConn"), `${data.connections ?? 0} / ${data.external_connections ?? 0}`, ""),
      stat(t("secAuth"), `${failed} / ${sudo}`, failed >= 20 ? "err" : sudo >= 3 ? "warn" : "ok"),
    ].join("");
    $("secCheckedAt").textContent = tr("secCheckedAt", {
      t: new Date((data.checked_at || Date.now() / 1000) * 1000).toLocaleTimeString("en-GB"),
    });

    const findings = data.findings || [];
    $("secFindings").innerHTML = findings.length
      ? findings.slice(0, 12).map((f) => {
          const sev = String(f.severity || "info").toLowerCase();
          const cls = sev === "critical" || sev === "high" ? "err" : sev === "medium" ? "warn" : "";
          return `<div class="row-card"><div class="row-main">
              <div class="row-title"><span class="feed-tag ${cls}">${esc(sev)}</span> ${esc(f.title)}</div>
              ${f.fix || f.detail ? `<div class="row-sub">${esc(f.fix || f.detail)}</div>` : ""}
            </div></div>`;
        }).join("")
      : `<div class="muted">${esc(t("secNoFindings"))}</div>`;

    $("secPorts").innerHTML = ports.length
      ? ports.slice(0, 40).map((p) =>
          `<span class="feed-tag ${RISKY_PORTS.has(p.port) ? "err" : ""}" title="${esc(p.process || p.host || "")}">${esc(p.port)}${p.service ? "/" + esc(p.service) : ""}</span>`
        ).join("")
      : `<span class="muted">${esc(t("secNoPorts"))}</span>`;

    const badge = $("securityBadge");
    if (badge) {
      const red = lvl === "HIGH" || lvl === "CRITICAL";
      badge.textContent = "!";
      badge.classList.toggle("hidden", !red);
    }
  }

  async function loadSecurity(force = false) {
    ensureSecurityDom();
    const btn = $("secRescanBtn");
    if (btn && force) btn.disabled = true;
    try {
      renderSecurity(await api(`/api/security/status${force ? "?refresh=true" : ""}`));
    } catch (err) {
      const f = $("secFindings");
      if (f) f.innerHTML = `<div class="err">${esc(err.message)}</div>`;
    } finally {
      if (btn) btn.disabled = false;
    }
  }

  /* ======================================================================
     3. MAIL (Gmail inbox proposals)
     ====================================================================== */
  const inbox = { mounted: false, timer: 0, mail: [], next: "", loading: false, connected: false };

  function ensureInboxDom() {
    const root = $("inboxSectionRoot");
    if (!root) return null;
    if (inbox.mounted && $("inboxList")) return root;
    root.innerHTML = `
      <article class="hud-panel">
        <header class="panel-head">
          <span class="row-sub" id="inboxState"></span>
          <div class="row-actions">
            <button class="hud-btn sm primary" id="inboxConnectBtn" type="button">${esc(t("inboxConnect"))}</button>
            <button class="hud-btn sm primary hidden" id="inboxSortBtn" type="button">${esc(t("inboxSort"))}</button>
            <button class="hud-btn sm danger hidden" id="inboxOffBtn" type="button">${esc(t("inboxOff"))}</button>
          </div>
        </header>
        <div class="list-stack" id="inboxList"></div>
      </article>
      <article class="hud-panel hidden" id="mailPanel" style="margin-top:12px">
        <header class="panel-head">
          <span class="panel-label">${esc(t("mailTitle"))}</span>
          <span class="row-sub" id="mailCount"></span>
        </header>
        <p class="row-sub" style="margin:0 0 8px">${esc(t("mailHint"))}</p>
        <form class="inline-form" id="mailForm">
          <input class="hud-input" id="mailQuery" type="search" dir="auto" placeholder="${esc(t("mailSearchPh"))}" autocomplete="off">
          <select class="hud-select" id="mailFolder" aria-label="${esc(t("mailFolderLbl"))}">
            ${["inbox", "unread", "important", "sent", "all"].map((f) => `<option value="${f}">${esc(t(`mailF_${f}`))}</option>`).join("")}
          </select>
          <select class="hud-select" id="mailDays" aria-label="${esc(t("mailDaysLbl"))}">
            ${[1, 7, 30, 365, 0].map((d) => `<option value="${d}"${d === 7 ? " selected" : ""}>${esc(t(`mailD_${d}`))}</option>`).join("")}
          </select>
          <button class="hud-btn sm primary" type="submit">${esc(t("mailFind"))}</button>
        </form>
        <div class="list-stack" id="mailList" style="margin-top:8px"></div>
        <button class="hud-btn sm hidden" id="mailMoreBtn" type="button" style="margin-top:8px">${esc(t("mailMore"))}</button>
      </article>`;
    inbox.mounted = true;
    $("inboxConnectBtn").addEventListener("click", async () => {
      // Open the tab inside the click so the browser does not block it.
      const tab = window.open("", "_blank");
      try {
        const { url } = await post("/api/inbox/connect");
        if (tab) { tab.opener = null; tab.location = url; } else location.href = url;
        loadInbox();
      } catch (err) {
        tab?.close();
        toast(err.message);
      }
    });
    $("inboxSortBtn").addEventListener("click", async (e) => {
      e.currentTarget.disabled = true;
      try {
        // Same period as the mail list below (1–30 days; "any time" = the last 30).
        const days = Math.min(30, Number($("mailDays")?.value) || 30);
        const r = await post(`/api/inbox/sort?days=${days}`);
        renderMail(r.proposals, true);
        toast(r.proposals.length
          ? tr("inboxSorted", { n: r.checked, k: r.proposals.length })
          : tr("inboxSortedNone", { n: r.checked, d: r.days }));
      } catch (err) {
        toast(err.message);
      }
      $("inboxSortBtn").disabled = false;
    });
    $("mailForm").addEventListener("submit", (e) => { e.preventDefault(); loadMail(false); });
    $("mailFolder").addEventListener("change", () => loadMail(false));
    $("mailDays").addEventListener("change", () => loadMail(false));
    $("mailMoreBtn").addEventListener("click", () => loadMail(true));
    $("inboxOffBtn").addEventListener("click", async () => {
      try { await post("/api/inbox/disconnect"); } catch (err) { toast(err.message); }
      loadInbox();
    });
    return root;
  }

  function renderMail(items, show) {
    const list = $("inboxList");
    if (!list) return;
    if (!show) { list.innerHTML = ""; return; }
    list.innerHTML = (items || []).map((p) => `
      <div class="row-card">
        <div class="row-main">
          <div class="row-title" dir="auto">${esc(p.text)}</div>
          <div class="row-sub"><span class="feed-tag">${esc(t(`mk_${p.kind}`))}</span>${p.when ? ` ${esc(when(p.when))}` : ""} · ${esc(p.sender || "")}</div>
        </div>
        <div class="row-actions">
          <button class="hud-btn sm primary" type="button" data-mail="${esc(p.mail_id)}" data-mail-act="accept">${esc(t("inboxAccept"))}</button>
          <button class="hud-btn sm" type="button" data-mail="${esc(p.mail_id)}" data-mail-act="dismiss">${esc(t("inboxDismiss"))}</button>
        </div>
      </div>`).join("") || `<div class="muted">${esc(t("inboxNone"))}</div>`;
    list.querySelectorAll("[data-mail]").forEach((b) =>
      b.addEventListener("click", async () => {
        b.disabled = true;
        try {
          await post(`/api/inbox/${encodeURIComponent(b.dataset.mail)}/${b.dataset.mailAct}`);
        } catch (err) {
          toast(err.message);
        }
        loadInbox();
      })
    );
  }

  function mailDate(raw) {
    const ms = Date.parse(raw || "");
    return Number.isNaN(ms) ? raw || "" : when(ms / 1000);
  }

  function renderMailList() {
    const list = $("mailList");
    if (!list) return;
    list.innerHTML = inbox.mail.map((m) => {
      const unread = (m.labels || []).includes("UNREAD");
      const link = `https://mail.google.com/mail/u/0/#all/${encodeURIComponent(m.thread || m.id)}`;
      return `
      <div class="row-card">
        <div class="row-main">
          <div class="row-title" dir="auto">${unread ? `<span class="feed-tag">${esc(t("mailUnread"))}</span> ` : ""}${esc(m.subject || "—")}</div>
          <div class="row-sub" dir="auto">${esc(m.sender)} · ${esc(mailDate(m.date))}</div>
          <div class="row-sub" dir="auto">${esc(m.snippet)}</div>
        </div>
        <div class="row-actions">
          <button class="hud-btn sm primary" type="button" data-read-mail="${esc(m.id)}">${esc(t("mailRead"))}</button>
          <a class="hud-btn sm" style="text-decoration:none" href="${esc(link)}" target="_blank" rel="noopener noreferrer">${esc(t("mailOpen"))}</a>
        </div>
      </div>`;
    }).join("") || `<div class="muted">${esc(t("mailEmpty"))}</div>`;
    list.querySelectorAll("[data-read-mail]").forEach((b) =>
      b.addEventListener("click", () => openMail(b.dataset.readMail)));
    $("mailCount").textContent = inbox.mail.length ? tr("mailCount", { n: inbox.mail.length }) : "";
    $("mailMoreBtn").classList.toggle("hidden", !inbox.next);
  }

  function fmtSize(n) {
    if (!n) return "";
    return n < 1024 ? `${n} B` : n < 1048576 ? `${Math.round(n / 1024)} KB` : `${(n / 1048576).toFixed(1)} MB`;
  }

  // HTML mail runs in a frame with no scripts, no same-origin access and, until asked,
  // no outside images (tracking pixels). Links open in a new tab.
  function mailFrame(html, images) {
    const csp = `default-src 'none'; style-src 'unsafe-inline'; font-src data:; img-src data: cid:${images ? " https: http:" : ""}`;
    const doc = `<!doctype html><html><head><meta charset="utf-8">
      <meta http-equiv="Content-Security-Policy" content="${csp}">
      <base target="_blank"><style>body{margin:12px;font:14px/1.5 system-ui,sans-serif;color:#111;background:#fff;word-wrap:break-word}img{max-width:100%;height:auto}</style>
      </head><body>${html.replace(/<meta\b[^>]*>/gi, "")}</body></html>`; // no <meta refresh> away
    const frame = document.createElement("iframe");
    frame.setAttribute("sandbox", "allow-popups allow-popups-to-escape-sandbox");
    frame.setAttribute("referrerpolicy", "no-referrer");
    frame.title = t("mailRead");
    frame.style.cssText = "width:100%;height:60vh;border:1px solid var(--border-hi);border-radius:8px;background:#fff";
    frame.srcdoc = doc;
    return frame;
  }

  async function openMail(id) {
    const dlg = document.createElement("dialog");
    dlg.className = "ui-dialog";
    dlg.style.width = "min(900px, calc(100vw - 32px))";
    dlg.innerHTML = `<div class="muted">${esc(t("mailLoading"))}</div>`;
    document.body.appendChild(dlg);
    dlg.addEventListener("close", () => dlg.remove());
    dlg.addEventListener("click", (e) => { if (e.target === dlg) dlg.close(); });
    dlg.showModal();
    let m;
    try {
      m = await api(`/api/inbox/mail/${encodeURIComponent(id)}`);
    } catch (err) {
      dlg.innerHTML = `<div class="err">${esc(err.message)}</div>
        <div class="ui-dialog-actions"><button class="hud-btn sm" type="button" data-close>${esc(t("mailClose"))}</button></div>`;
      dlg.querySelector("[data-close]").addEventListener("click", () => dlg.close());
      return;
    }
    const link = `https://mail.google.com/mail/u/0/#all/${encodeURIComponent(m.thread || m.id)}`;
    const line = (k, v) => (v ? `<div class="row-sub" dir="auto"><b>${esc(t(k))}:</b> ${esc(v)}</div>` : "");
    const files = (m.attachments || []).map((a) =>
      `<span class="feed-tag" dir="auto">📎 ${esc(a.name)}${a.size ? ` · ${esc(fmtSize(a.size))}` : ""}</span>`).join(" ");
    const remote = !!m.html && /(?:src|srcset|background)\s*=\s*["']?\s*(?:https?:)?\/\/|url\(\s*["']?\s*(?:https?:)?\/\//i.test(m.html);
    dlg.innerHTML = `
      <h3 dir="auto" style="margin:0 0 6px">${esc(m.subject || "—")}</h3>
      ${line("mailFrom", m.sender)}${line("mailTo", m.to)}${line("mailCc", m.cc)}
      <div class="row-sub">${esc(mailDate(m.date))}</div>
      ${files ? `<div style="margin:8px 0"><span class="row-sub">${esc(t("mailAttach"))}:</span> ${files}</div>` : ""}
      ${remote ? `<div data-img-bar style="display:flex;gap:8px;align-items:center;flex-wrap:wrap;margin:10px 0 0;padding:8px 10px;border:1px solid var(--border-hi);border-radius:8px">
        <span class="row-sub" style="flex:1;min-width:180px">🖼 ${esc(t("mailImagesNote"))}</span>
        <button class="hud-btn sm primary" type="button" data-images>${esc(t("mailImages"))}</button></div>` : ""}
      <div data-body style="margin:10px 0"></div>
      <div class="ui-dialog-actions">
        <a class="hud-btn sm" style="text-decoration:none" href="${esc(link)}" target="_blank" rel="noopener noreferrer">${esc(t("mailOpen"))}</a>
        <button class="hud-btn sm primary" type="button" data-close>${esc(t("mailClose"))}</button>
      </div>`;
    const body = dlg.querySelector("[data-body]");
    if (m.html) {
      body.appendChild(mailFrame(m.html, false));
    } else if (m.text) {
      const pre = document.createElement("pre");
      pre.dir = "auto";
      pre.style.cssText = "white-space:pre-wrap;word-wrap:break-word;max-height:60vh;overflow:auto;margin:0;font:inherit;line-height:1.6";
      pre.textContent = m.text;
      body.appendChild(pre);
    } else {
      body.innerHTML = `<div class="muted">${esc(t("mailNoBody"))}</div>`;
    }
    dlg.querySelector("[data-close]").addEventListener("click", () => dlg.close());
    dlg.querySelector("[data-images]")?.addEventListener("click", () => {
      body.replaceChildren(mailFrame(m.html, true));
      dlg.querySelector("[data-img-bar]")?.remove();
    });
  }

  async function loadMail(more) {
    if (!inbox.connected || inbox.loading || !$("mailList")) return;
    inbox.loading = true;
    const btn = $("mailMoreBtn");
    btn.disabled = true;
    const params = new URLSearchParams({
      q: $("mailQuery").value.trim(),
      folder: $("mailFolder").value,
      days: $("mailDays").value,
      limit: "25",
    });
    if (more && inbox.next) params.set("page", inbox.next);
    if (!more) $("mailList").innerHTML = `<div class="muted">…</div>`;
    try {
      const r = await api(`/api/inbox/mail?${params}`);
      inbox.mail = more ? [...inbox.mail, ...r.mail] : r.mail;
      inbox.next = r.next || "";
      renderMailList();
    } catch (err) {
      $("mailList").innerHTML = `<div class="err">${esc(err.message)}</div>`;
    } finally {
      inbox.loading = false;
      btn.disabled = false;
    }
  }

  async function loadInbox() {
    if (!ensureInboxDom()) return;
    clearTimeout(inbox.timer);
    try {
      const s = await api("/api/inbox");
      $("inboxState").textContent = s.error || t(!s.configured ? "inboxNoId" : s.connecting ? "inboxWait" : s.connected ? "inboxReady" : "inboxIdle");
      $("inboxState").classList.toggle("warn", !s.configured || Boolean(s.error));
      $("inboxConnectBtn").classList.toggle("hidden", Boolean(s.connected));
      $("inboxConnectBtn").disabled = !s.configured;
      $("inboxSortBtn").classList.toggle("hidden", !s.connected);
      $("inboxOffBtn").classList.toggle("hidden", !s.connected);
      renderMail(s.proposals, s.connected);
      $("mailPanel").classList.toggle("hidden", !s.connected);
      const was = inbox.connected;
      inbox.connected = Boolean(s.connected);
      if (inbox.connected && (!was || !inbox.mail.length)) loadMail(false);
      else if (inbox.connected && !$("mailList").children.length) renderMailList(); // rebuilt (language)
      if (s.connecting) inbox.timer = setTimeout(loadInbox, 2500);
    } catch (err) {
      $("inboxState").textContent = err.message;
    }
  }

  /* ======================================================================
     4. HERMES SETTINGS (settings modal tab)
     ====================================================================== */
  const hermes = { status: null, usage: null, busy: false, dirty: false, tested: new Map(), mounted: false };
  const H_FIELDS = {
    memory_gb: ["hermesMemory", 1, 16],
    cpus: ["hermesCpus", 1, 16],
    idle_minutes: ["hermesIdle", 1, 240],
    max_turns: ["hermesTurns", 1, 200],
    daily_runs: ["hermesDaily", 1, 500],
  };
  const modelId = (m) => [m.provider, m.model, m.base_url || ""].join("|");

  function ensureHermesDom() {
    const root = $("hermesSettingsRoot");
    if (!root) return null;
    if (hermes.mounted && $("hermesSwitch")) return root;
    const num = (key) => {
      const [id, min, max] = H_FIELDS[key];
      return `<label class="field"><span>${esc(t(id))}</span><input class="hud-input" id="${id}" type="number" min="${min}" max="${max}" required></label>`;
    };
    root.innerHTML = `
      <div class="settings-section-title">${esc(t("hermesTitle"))}</div>
      <label class="checkbox-field"><input type="checkbox" id="hermesSwitch"> <span>${esc(t("hermesOn"))}</span></label>
      <p class="row-sub" id="hermesState" role="status">--</p>
      <p class="row-sub muted">${esc(t("hermesHint"))}</p>
      <div class="form-row-end" style="justify-content:space-between">
        <span class="inline-status" id="hermesUsage"></span>
        <div class="row-actions">
          <button class="hud-btn sm primary hidden" id="hermesInstallBtn" type="button">${esc(t("hermesInstall"))}</button>
          <button class="hud-btn sm hidden" id="hermesStartBtn" type="button">${esc(t("hermesStart"))}</button>
          <button class="hud-btn sm danger hidden" id="hermesStopBtn" type="button">${esc(t("hermesStop"))}</button>
          <button class="hud-btn sm" id="hermesBoardBtn" type="button">${esc(t("hermesOpenBoard"))}</button>
        </div>
      </div>
      <p class="row-sub" id="hermesFolder" dir="ltr"></p>

      <div class="settings-section-title">${esc(t("hermesModelsTitle"))}</div>
      <p class="row-sub muted">${esc(t("hermesModelsHint"))}</p>
      <div class="list-stack" id="hermesModelsList"></div>
      <div class="form-row-end" style="justify-content:space-between">
        <span class="inline-status" id="hermesModelsStatus"></span>
        <button class="hud-btn sm" id="hermesTestBtn" type="button">${esc(t("hermesTest"))}</button>
      </div>
      <form class="form-grid" id="hermesAddForm">
        <label class="field"><span>${esc(t("hermesProvider"))}</span><select class="hud-select" id="hermesProvider" required></select>
          <small class="row-sub" id="hermesKeyHint"></small></label>
        <label class="field"><span>${esc(t("hermesModel"))}</span><input class="hud-input" id="hermesModelName" dir="ltr" maxlength="120" autocomplete="off" spellcheck="false" required></label>
        <label class="field hidden" id="hermesUrlRow"><span>${esc(t("hermesUrl"))}</span><input class="hud-input" id="hermesUrl" dir="ltr" type="url" placeholder="http://host.docker.internal:11434/v1"></label>
        <div class="field" style="justify-content:flex-end"><button class="hud-btn sm primary" type="submit">${esc(t("hermesAdd"))}</button></div>
      </form>

      <form id="hermesForm">
        <div class="form-grid">
          <label class="field"><span>${esc(t("hermesPlace"))}</span>
            <select class="hud-select" id="hermesPlace">
              <option value="local">${esc(t("hermesHere"))}</option>
              <option value="remote">${esc(t("hermesThere"))}</option>
            </select></label>
          <label class="field" id="hermesRemoteRow"><span>${esc(t("hermesRemote"))}</span>
            <input class="hud-input" id="hermesRemote" dir="ltr" placeholder="hermes@192.168.1.10" autocomplete="off" spellcheck="false" pattern="[a-z_][a-z0-9_\\-]*@[A-Za-z0-9][A-Za-z0-9.\\-]*"></label>
          <label class="field"><span>${esc(t("hermesAccess"))}</span>
            <select class="hud-select" id="hermesAccess">
              <option value="research">${esc(t("hermesResearch"))}</option>
              <option value="browse">${esc(t("hermesBrowse"))}</option>
              <option value="work">${esc(t("hermesWork"))}</option>
            </select>
            <small class="row-sub" id="hermesAccessHint"></small></label>
          ${num("memory_gb")}${num("cpus")}${num("idle_minutes")}${num("max_turns")}${num("daily_runs")}
        </div>
        <div class="form-row-end"><button class="hud-btn primary" id="hermesSaveBtn" type="submit">${esc(t("hermesSave"))}</button></div>
      </form>`;
    hermes.mounted = true;

    $("hermesSwitch").addEventListener("change", (e) => hermesAct("/api/hermes", { enabled: e.target.checked }));
    $("hermesInstallBtn").addEventListener("click", () => hermesAct("/api/hermes/install"));
    $("hermesStartBtn").addEventListener("click", () => hermesAct("/api/hermes/start"));
    $("hermesStopBtn").addEventListener("click", () => hermesAct("/api/hermes/stop"));
    $("hermesBoardBtn").addEventListener("click", () => {
      hooks.closeSettings?.();
      hooks.switchView?.("board");
      const kind = $("boardKind");
      if (kind) { kind.value = "hermes"; boardHint(); }
    });
    $("hermesTestBtn").addEventListener("click", testHermesModels);
    $("hermesProvider").addEventListener("change", syncHermesAddForm);
    $("hermesAddForm").addEventListener("submit", async (e) => {
      e.preventDefault();
      if (!hermes.status) return;
      const provider = $("hermesProvider").value;
      const entry = {
        provider,
        model: $("hermesModelName").value.trim(),
        base_url: provider === "custom" ? $("hermesUrl").value.trim() : "",
        enabled: true,
      };
      if (!provider || !entry.model) return;
      const current = hermes.status.options.models || [];
      if (current.some((m) => modelId(m) === modelId(entry))) return;
      if (await hermesAct("/api/hermes", { models: [...current, entry] })) $("hermesModelName").value = "";
    });
    $("hermesForm").addEventListener("input", () => { hermes.dirty = true; syncHermesForm(); });
    $("hermesForm").addEventListener("submit", async (e) => {
      e.preventDefault();
      const body = {
        access: $("hermesAccess").value,
        place: $("hermesPlace").value,
        remote: $("hermesRemote").value.trim(),
      };
      for (const [name, [id, min, max]] of Object.entries(H_FIELDS)) {
        const v = Number($(id).value);
        if (!Number.isInteger(v) || v < min || v > max) {
          toast(`${t(id)}: ${min}–${max}`);
          $(id).focus();
          return;
        }
        body[name] = v;
      }
      if (await hermesAct("/api/hermes", body)) {
        hermes.dirty = false;
        renderHermes();
        toast(t("hermesSaved"));
      }
    });
    return root;
  }

  function syncHermesForm() {
    const remote = $("hermesPlace").value === "remote";
    $("hermesRemoteRow").classList.toggle("hidden", !remote);
    $("hermesRemote").required = remote;
    const access = $("hermesAccess").value;
    const hint = $("hermesAccessHint");
    hint.textContent = t({ browse: "hermesAccessBrowse", work: "hermesAccessWork" }[access] || "hermesAccessResearch");
    hint.classList.toggle("warn", access === "work");
  }

  function syncHermesAddForm() {
    const provider = $("hermesProvider").value;
    const info = hermes.status?.providers?.[provider];
    $("hermesUrlRow").classList.toggle("hidden", provider !== "custom");
    $("hermesUrl").required = provider === "custom";
    const key = info ? (provider === "custom" ? "hermesKeyCustom" : info.ready ? "hermesKeyReady" : "hermesKeyMissing") : "";
    const hint = $("hermesKeyHint");
    hint.textContent = key ? tr(key, { k: info.key }) : "";
    hint.classList.toggle("warn", key === "hermesKeyMissing");
  }

  function fillHermesProviders() {
    const sel = $("hermesProvider");
    const chosen = sel.value;
    sel.innerHTML = `<option value="">${esc(t("hermesChoose"))}</option>` +
      Object.entries(hermes.status?.providers || {}).map(([name, info]) =>
        `<option value="${esc(name)}">${esc(name === "custom" ? t("hermesCustom") : `${name}${info.ready ? " ✓" : ""}`)}</option>`
      ).join("");
    sel.value = chosen;
    syncHermesAddForm();
  }

  function renderHermesModels() {
    const list = $("hermesModelsList");
    const models = hermes.status?.options?.models || [];
    const problems = hermes.status?.model_problems || [];
    list.innerHTML = models.map((m, i) => {
      const test = hermes.tested.get(modelId(m));
      let note = problems[i] || "";
      let warn = Boolean(note);
      if (!note && test) {
        note = tr(`ht_${test.result}`, { s: test.seconds, d: test.detail });
        warn = test.result !== "ok";
      } else if (!note) {
        note = m.base_url || "";
      }
      return `
        <div class="row-card ${m.enabled ? "" : "done"}">
          <label class="row-actions"><input type="checkbox" data-hm-toggle="${i}" ${m.enabled ? "checked" : ""}></label>
          <div class="row-main">
            <div class="row-title" dir="ltr">${i + 1}. ${esc(m.provider)}/${esc(m.model)}</div>
            ${note ? `<div class="row-sub ${warn ? "warn" : ""}">${esc(note)}</div>` : ""}
          </div>
          <div class="row-actions">
            <button class="hud-btn sm" type="button" data-hm-move="${i}:-1" ${i === 0 ? "disabled" : ""} aria-label="${esc(t("moveUp"))}" title="${esc(t("moveUp"))}">↑</button>
            <button class="hud-btn sm" type="button" data-hm-move="${i}:1" ${i === models.length - 1 ? "disabled" : ""} aria-label="${esc(t("moveDown"))}" title="${esc(t("moveDown"))}">↓</button>
            <button class="hud-btn sm danger" type="button" data-hm-del="${i}" aria-label="${esc(t("hermesRemoveModel"))}">✕</button>
          </div>
        </div>`;
    }).join("") || `<div class="muted">${esc(t("emptyState"))}</div>`;

    const save = (next) => hermesAct("/api/hermes", { models: next });
    list.querySelectorAll("[data-hm-toggle]").forEach((cb) =>
      cb.addEventListener("change", () => {
        const next = models.map((m) => ({ ...m }));
        next[Number(cb.dataset.hmToggle)].enabled = cb.checked;
        save(next);
      })
    );
    list.querySelectorAll("[data-hm-move]").forEach((b) =>
      b.addEventListener("click", () => {
        const [i, d] = b.dataset.hmMove.split(":").map(Number);
        const next = models.map((m) => ({ ...m }));
        const j = i + d;
        if (j < 0 || j >= next.length) return;
        [next[i], next[j]] = [next[j], next[i]];
        save(next);
      })
    );
    list.querySelectorAll("[data-hm-del]").forEach((b) =>
      b.addEventListener("click", () => {
        const next = models.filter((_, i) => i !== Number(b.dataset.hmDel)).map((m) => ({ ...m }));
        save(next);
      })
    );
    $("hermesTestBtn").disabled = hermes.busy || !models.length;
  }

  function renderHermes() {
    if (!ensureHermesDom() || !hermes.status) return;
    const s = hermes.status;
    const on = Boolean(s.enabled);
    const working = ["installing", "starting", "stopping"].includes(s.state);
    $("hermesSwitch").checked = on;
    $("hermesSwitch").disabled = hermes.busy;
    $("hermesState").textContent = [t(`hs_${s.state}`), on ? s.problem || s.error : ""].filter(Boolean).join(" · ");
    $("hermesState").className = `row-sub ${s.state === "ready" ? "ok" : s.problem || s.error || s.state === "unreachable" ? "warn" : ""}`;
    $("hermesInstallBtn").classList.toggle("hidden",
      Boolean(s.installed) || working || s.state === "unreachable" || (!on && s.options?.place === "remote"));
    $("hermesStartBtn").classList.toggle("hidden", !(on && s.state === "sleeping"));
    $("hermesStopBtn").classList.toggle("hidden", !s.running);
    for (const id of ["hermesInstallBtn", "hermesStartBtn", "hermesStopBtn", "hermesSaveBtn"]) {
      $(id).disabled = hermes.busy || working;
    }
    $("hermesFolder").textContent = s.work_folder ? tr("hermesFolder", { p: s.work_folder }) : "";
    if (hermes.usage) {
      $("hermesUsage").textContent = tr("hermesUsage", { r: hermes.usage.runs, l: hermes.usage.limit, t: hermes.usage.tokens });
    }
    if ($("hermesProvider").options.length <= 1) fillHermesProviders();
    if (!hermes.busy) renderHermesModels();
    if (!hermes.dirty && s.options) {
      const o = s.options;
      $("hermesPlace").value = o.place;
      $("hermesRemote").value = o.remote || "";
      $("hermesAccess").value = o.access;
      for (const [name, [id]] of Object.entries(H_FIELDS)) $(id).value = o[name];
      syncHermesForm();
    }
  }

  function applyHermes(data) {
    if (!data || !data.status) return;
    hermes.status = data.status;
    if (data.usage) hermes.usage = data.usage;
    renderHermes();
  }

  async function loadHermes() {
    if (!ensureHermesDom()) return;
    try {
      applyHermes(await api("/api/hermes"));
    } catch (err) {
      $("hermesState").textContent = err.message;
    }
  }

  async function hermesAct(path, body) {
    hermes.busy = true;
    renderHermes();
    try {
      applyHermes(await post(path, body));
      return true;
    } catch (err) {
      toast(err.message);
      return false;
    } finally {
      hermes.busy = false;
      renderHermes();
    }
  }

  async function testHermesModels() {
    const btn = $("hermesTestBtn");
    btn.disabled = true;
    $("hermesModelsStatus").textContent = t("hermesTesting");
    try {
      const { results } = await post("/api/hermes/models/test");
      for (const r of results) hermes.tested.set(modelId(r), r);
      $("hermesModelsStatus").textContent = tr("hermesTested", {
        n: results.filter((r) => r.result === "ok").length,
        t: results.length,
      });
    } catch (err) {
      $("hermesModelsStatus").textContent = "";
      toast(err.message);
    } finally {
      renderHermesModels();
    }
  }

  /* ======================================================================
     5. LIVE ALERTS: proactive offers & speech subtitles
     ====================================================================== */
  let offer = null;
  let subtitleTimer = 0;

  function ensureOverlays() {
    if ($("offerCard")) return;
    const card = document.createElement("aside");
    card.id = "offerCard";
    card.className = "x-offer-card hidden";
    card.setAttribute("role", "status");
    card.innerHTML = `
      <p id="offerText" dir="auto"></p>
      <div class="row-actions">
        <button class="hud-btn sm primary" id="offerYesBtn" type="button"></button>
        <button class="hud-btn sm" id="offerNoBtn" type="button"></button>
      </div>`;
    document.body.appendChild(card);
    const sub = document.createElement("div");
    sub.id = "subtitleBar";
    sub.className = "x-subtitle hidden";
    sub.setAttribute("aria-live", "off");
    sub.innerHTML = `<span id="subtitleText" dir="auto"></span>`;
    document.body.appendChild(sub);
    $("offerYesBtn").addEventListener("click", () => answerOffer(true));
    $("offerNoBtn").addEventListener("click", () => answerOffer(false));
    labelOverlays();
  }

  function labelOverlays() {
    if ($("offerYesBtn")) $("offerYesBtn").textContent = t("offerYes");
    if ($("offerNoBtn")) $("offerNoBtn").textContent = t("offerNo");
  }

  function showOffer(o) {
    ensureOverlays();
    offer = o && o.id ? o : null;
    $("offerText").textContent = offer ? offer.text || "" : "";
    $("offerCard").classList.toggle("hidden", !offer);
  }

  async function answerOffer(accept) {
    if (!offer) return;
    const { id } = offer;
    showOffer(null);
    try {
      const { action } = await post(`/api/proactive/offers/${encodeURIComponent(id)}`, { accept });
      // The server only returns an action when accepted: hand it to the assistant.
      if (accept && action) hooks.sendChat?.(action);
    } catch (err) {
      toast(err.message);
    }
    window.JarvisSections?.loadProactive?.();
  }

  function subtitle(text, seconds = 0) {
    ensureOverlays();
    clearTimeout(subtitleTimer);
    $("subtitleText").textContent = text || "";
    $("subtitleBar").classList.toggle("hidden", !text);
    if (text) subtitleTimer = setTimeout(() => subtitle(""), (Number(seconds) || 4) * 1000 + 900);
  }

  /* ======================================================================
     EVENTS & VIEW ROUTING
     ====================================================================== */
  function handleEvent(m) {
    if (!m || !m.type) return;
    switch (m.type) {
      case "offer": showOffer(m); break;
      case "offer_closed": if (!offer || offer.id === m.id) showOffer(null); break;
      case "proactive":
        if (m.offer) showOffer(m.offer);
        else if (!m.enabled) showOffer(null);
        break;
      case "caption": subtitle(m.phase === "show" ? m.text : "", m.seconds); break;
      // The inbox watch found something new: the mail card shows it at once.
      case "inbox": renderMail(m.proposals, true); if (m.notice) toast(m.notice); break;
      case "tts": if (m.state === "stopped" || m.state === "done") subtitle(""); break;
      case "speech_interrupted": subtitle(""); break;
      case "reminder": toast(tr("reminderFired", { t: m.text || "" }), "warn"); break;
      case "timer": toast(tr("timerFired", { t: m.label || m.message || "" }), "warn"); break;
      case "break_reminder": toast(m.text || ""); break;
      case "hardware_hot":
      case "guard_alert": toast(m.text || "", "err"); break;
      case "guard":
        toast(document.documentElement.lang === "ar" ? (m.active ? "الحراسة تعمل" : "انتهت الحراسة") : (m.active ? "The guard is on" : "The guard is off"));
        break;
      case "meeting":
        toast(document.documentElement.lang === "ar"
          ? (m.active ? `يُسجَّل الآن: ${m.title || ""}` : `انتهى التسجيل، أكتب الملخص: ${m.title || ""}`)
          : (m.active ? `Recording: ${m.title || ""}` : `Recording ended, writing it up: ${m.title || ""}`), m.active ? "warn" : undefined);
        break;
      case "meeting_done":
        if (m.state === "done") toast(document.documentElement.lang === "ar" ? `ملخص «${m.note || m.title || ""}» في ملاحظاتك` : `The write-up of “${m.note || m.title || ""}” is in your notes`);
        else toast(`${m.title || ""}: ${m.error || ""}`, "err");
        break;
      case "download_done": toast(tr("downloadDone", { n: m.name || "" })); break;
      case "task_run":
        if (m.run && m.run.state === "waiting" && m.run.question) toast(tr("runWaiting", { q: m.run.question }), "warn");
        boardSoon();
        break;
      case "agent_done": toast(tr("agentFinished", { n: m.name || m.id || "" })); boardSoon(); break;
      case "agent_error": toast(tr("agentFailed", { n: m.name || m.id || "" }), "err"); boardSoon(); break;
      case "agent_start": boardSoon(); break;
      case "council_done": boardSoon(); break;
      case "hermes_state":
        if (m.status) { hermes.status = m.status; if (hermes.mounted) renderHermes(); }
        boardSoon();
        break;
      case "hermes_run":
        if (m.usage) { hermes.usage = m.usage; if (hermes.mounted) renderHermes(); }
        boardSoon();
        break;
      case "hermes_done":
        if (m.state !== "stopped") toast(`Hermes: ${t(`hr_${m.state}`)}`);
        boardSoon();
        break;
      case "skill_draft":
        toast(document.documentElement.lang === "ar"
          ? `اقترحتُ مهارة من المهمة: ${m.name || ""} — راجعها في الأدوات ← مهاراتي`
          : `New skill draft from the task: ${m.name || ""} — review it in Tools → My skills`);
        break;
      case "memory_proposals": {
        // What Hermes wanted to remember waits in the memory map's archive until restored.
        const n = (m.ids || []).length;
        toast(document.documentElement.lang === "ar"
          ? `Hermes يقترح ${n} ${n === 1 ? "حقيقة" : "حقائق"} للذاكرة — راجعها في أرشيف خريطة الذاكرة`
          : `Hermes proposes ${n} memory fact(s) — review them in the memory map's archive`);
        break;
      }
      // confirm_request: the floating approval card (views.js) shows every request on screen.
      default: break;
    }
  }

  function loadView(name) {
    if (name === "board") return loadBoard();
    if (name === "security") return loadSecurity(false);
    if (name === "inbox") return loadInbox();
    return null;
  }

  function onViewChange(name) {
    clearInterval(sec.timer);
    if (name === "security") {
      sec.timer = setInterval(() => { if (!document.hidden) loadSecurity(false); }, 30000);
    }
  }

  function relabel() {
    // Rebuild mounted sections so their labels follow the language.
    if (board.mounted) { board.mounted = false; ensureBoardDom(); renderBoard(); }
    if (sec.mounted) { sec.mounted = false; ensureSecurityDom(); if (sec.last) renderSecurity(sec.last); }
    if (inbox.mounted) { inbox.mounted = false; loadInbox(); }
    if (hermes.mounted) { hermes.mounted = false; ensureHermesDom(); renderHermes(); }
    labelOverlays();
  }

  function init(opts = {}) {
    api = opts.api;
    if (opts.toast) toast = opts.toast;
    hooks = opts;
    ensureOverlays();
    window.addEventListener("jarvis:lang", relabel);
    // A pending offer from before the page loaded.
    api("/api/proactive").then((p) => { if (p && p.offer) showOffer(p.offer); }).catch(() => {});
    // Running-items badge on the Task Center nav entry.
    loadBoard();
  }

  window.JarvisExtras = { init, handleEvent, loadView, onViewChange, loadHermes, loadBoard, loadSecurity, loadInbox };
})();
