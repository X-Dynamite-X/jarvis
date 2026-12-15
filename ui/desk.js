/* JARVIS — the "Devices & guard" view: guard, meetings, watches, their settings, and the
 * state of the phone, Telegram and the smart home. */
(function () {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const I18N = window.JarvisI18n;
  const t = (k) => (I18N ? I18N.t(k) : k);
  const tr = (k, vars) => (I18N?.tr ? I18N.tr(k, vars) : k);
  const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c]);
  const toast = (msg, kind) => window.JarvisUI?.toast?.(msg, kind);
  const confirm = (opts) => window.JarvisUI?.confirmDialog?.(opts);

  I18N?.add({
    navDesk: ["الأجهزة والحراسة", "Devices & Guard"],
    deskSub: ["الحراسة والاجتماعات والمراقبات وإعداداتها وحالة أجهزتك", "The guard, meetings, watches, their settings and your devices"],
    dkRefresh: ["⟳ تحديث", "⟳ Refresh"],
    dkWorking: ["جارٍ التنفيذ… قد تظهر بطاقة موافقة", "Working… an approval card may appear"],
    dkDelete: ["حذف", "Delete"],
    // devices
    dkDevices: ["الحالة", "STATUS"],
    dkCpu: ["حرارة المعالج", "Processor"],
    dkPhone: ["الهاتف", "Phone"],
    dkHome: ["البيت الذكي", "Smart home"],
    dkChecking: ["يفحص…", "Checking…"],
    dkNoSensor: ["لا حساس", "No sensor"],
    dkNoPhone: ["غير موصول", "Not connected"],
    dkTgOff: ["غير متصل", "Not connected"],
    dkTgUnreachable: ["لا يمكن الوصول إلى تيليجرام الآن (الشبكة)", "Telegram cannot be reached now (network)"],
    dkHomeOff: ["أضف HOME_ASSISTANT_URL وHOME_ASSISTANT_TOKEN إلى \u200e.env ثم أعد تشغيل Jarvis", "Add HOME_ASSISTANT_URL and HOME_ASSISTANT_TOKEN to .env and restart Jarvis"],
    dkHomeOn: ["متصل · {n} جهاز وحساس", "Connected · {n} devices and sensors"],
    // guard
    dkGuard: ["الحراسة", "GUARD"],
    dkGuardHint: ["تقفل الشاشة بعد 15 ثانية وتراقب الكاميرا، وترسل صورة من يقترب إلى تيليجرام. فتح القفل ينهيها.", "Locks the screen after 15 seconds, watches the camera and sends a picture of whoever comes to Telegram. Unlocking ends it."],
    dkOn: ["تعمل", "On"],
    dkOff: ["متوقفة", "Off"],
    dkGuardStart: ["ابدأ الحراسة", "Start guarding"],
    dkGuardStop: ["أوقف الحراسة", "Stop guarding"],
    dkNoCamera: ["لا توجد كاميرا", "No camera found"],
    dkFaceKnown: ["وجهك معروف: لن تُطلق الإنذار عليك", "Your face is known: you raise no alarm"],
    dkFaceUnknown: ["وجهك غير مسجّل: أي شخص يطلق الإنذار، وأنت أيضًا", "Your face is not known: anyone raises the alarm, you too"],
    dkFaceEnroll: ["سجّل وجهي", "Learn my face"],
    dkFaceAgain: ["سجّله من جديد", "Learn it again"],
    dkFaceForget: ["احذف البصمة", "Forget my face"],
    dkFaceForgetQ: ["تُحذف بصمة وجهك من هذا الجهاز، وستطلق الحراسة الإنذار عليك.", "Your faceprint is deleted from this computer; the guard will raise the alarm for you."],
    dkFaceLook: ["بعد الموافقة انظر إلى الكاميرا نفسها، لا إلى الشاشة", "After approving, look at the camera itself, not the screen"],
    dkPictures: ["آخر صور الإنذار", "Last alarm pictures"],
    dkNoPictures: ["لا صور إنذار.", "No alarm pictures."],
    dkPicture: ["صورة إنذار {t}", "Alarm picture {t}"],
    // meetings
    dkMeetings: ["الاجتماعات", "MEETINGS"],
    dkMeetingHint: ["يسجل الميكروفون وصوت الجهاز ثم يكتب الملخص في ملاحظاتك. أخبر الحاضرين أنهم يُسجَّلون.", "Records the microphone and the computer's sound, then writes a summary into your notes. Tell the others they are recorded."],
    dkMeetingName: ["عنوان الاجتماع (اختياري)", "Meeting title (optional)"],
    dkRecord: ["● سجّل", "● Record"],
    dkStopRecord: ["■ أوقف واكتب الملخص", "■ Stop and write it up"],
    dkRecording: ["يُسجَّل الآن: {t} · {m} د", "Recording: {t} · {m} min"],
    dkNoMeetings: ["لا اجتماعات بعد.", "No meetings yet."],
    dkShow: ["الملخص", "Summary"],
    dkHide: ["إخفاء", "Hide"],
    dkRetry: ["أعد المحاولة", "Try again"],
    dkM_recording: ["تسجيل", "Recording"],
    dkM_interrupted: ["انقطع", "Interrupted"],
    dkM_writing: ["يُكتب", "Writing"],
    dkM_done: ["جاهز", "Ready"],
    dkM_failed: ["فشل", "Failed"],
    // watches
    dkWatches: ["المراقبات", "WATCHES"],
    dkWatchAdd: ["راقب", "Watch"],
    dkNoWatches: ["لا شيء مُراقَب بعد.", "Nothing is being watched yet."],
    dkChanged: ["آخر تغيّر {t}", "Changed {t}"],
    dkChecked: ["لا تغيّر · فُحص {t}", "No change · checked {t}"],
    dkNotChecked: ["لم يُفحص بعد", "Not checked yet"],
    dkStopped: ["توقفت", "Stopped"],
    dkPercent: ["النسبة %", "Percent"],
    dkKind: ["النوع", "Kind"],
    dkTarget: ["ماذا تراقب", "What to watch"],
    dkRemoveQ: ["التوقف عن مراقبة «{n}»؟", "Stop watching “{n}”?"],
    dkK_page: ["صفحة: يتغير نصها", "Page: its text changes"],
    dkK_site: ["موقع: يتوقف أو يعود", "Site: goes down or comes back"],
    dkK_price: ["منتج: ينخفض سعره", "Product: its price drops"],
    dkK_news: ["أخبار عن موضوع", "News on a topic"],
    dkK_coin: ["عملة رقمية", "Cryptocurrency"],
    dkK_stock: ["سهم", "Share"],
    dkK_ci: ["GitHub Actions", "GitHub Actions"],
    dkK_release: ["إصدارات GitHub", "GitHub releases"],
    dkK_advisory: ["ثغرات حزمة Python", "Python package advisories"],
    // settings
    dkSettings: ["الإعدادات", "SETTINGS"],
    dkSettingsHint: ["تُحفظ وتعمل فورًا دون إعادة تشغيل.", "Saved and in effect at once, without a restart."],
    dkBreak: ["ذكّرني بالاستراحة بعد (دقيقة، 0 = أبدًا)", "Remind me to rest after (minutes, 0 = never)"],
    dkHeat: ["نبّهني عند حرارة المعالج (°م، 0 = أبدًا)", "Warn me when the processor reaches (°C, 0 = never)"],
    dkHeatRange: ["الحرارة بين 60 و105 °م، أو 0 لإيقاف التنبيه", "Between 60 and 105 °C, or 0 for no warning"],
    dkGame: ["أداء كامل أثناء اللعب", "Full performance while a game is played"],
    dkGameNeeds: ["يحتاج: sudo apt install power-profiles-daemon", "Needs: sudo apt install power-profiles-daemon"],
    dkNotify: ["ما يرسله Jarvis إلى تيليجرام من نفسه", "What Jarvis sends to Telegram by itself"],
    dkSave: ["حفظ", "Save"],
    dkSaved: ["حُفظت الإعدادات وبدأ العمل بها", "Settings saved and in effect"],
    dkN_reminder: ["التذكيرات", "Reminders"],
    dkN_monitor: ["المراقبات", "Watches"],
    dkN_schedule: ["نتائج المهام المجدولة", "Scheduled job results"],
    dkN_schedule_stopped: ["توقف مهمة مجدولة", "A scheduled job stopped"],
    dkN_digest: ["موجز الصباح", "Morning briefing"],
    dkN_research: ["انتهاء البحث", "Research finished"],
    dkN_meeting: ["ملخص الاجتماع", "Meeting write-up"],
    dkN_heat: ["حرارة الجهاز", "Heat alert"],
  });

  /** What each kind of watch is given. */
  const EXAMPLES = {
    page: "https://…", site: "https://…", price: "https://…", news: "linux", coin: "bitcoin", stock: "AAPL",
    ci: "owner/repo", release: "owner/repo", advisory: "requests",
  };
  const WITH_PERCENT = new Set(["price", "coin", "stock"]);

  const state = { data: null, mounted: false, open: false, timer: 0 };

  async function api(path, opts = {}) {
    const raw = (document.querySelector('meta[name="jarvis-token"]')?.content || "").trim();
    const headers = { "Content-Type": "application/json" };
    if (raw && raw !== "__JARVIS_TOKEN__") headers.Authorization = `Bearer ${raw}`;
    const res = await fetch(path, { ...opts, headers });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(data.detail || `HTTP ${res.status}`);
    return data;
  }
  const post = (path, body) => api(path, { method: "POST", body: JSON.stringify(body) });

  /** Press a button that runs a tool: it waits for the approval card when one is needed. */
  async function press(button, name, args, { quiet = false } = {}) {
    if (button) button.disabled = true;
    if (!quiet) toast(t("dkWorking"));
    try {
      const { ok, output } = await post("/api/desk/tool", { name, arguments: args });
      if (!ok) toast(output, "err");
      return ok;
    } catch (err) {
      toast(err.message, "err");
      return false;
    } finally {
      if (button) button.disabled = false;
      await load();
    }
  }

  function when(seconds) {
    const lang = document.documentElement.lang === "en" ? "en-GB" : "ar-u-nu-latn";
    return new Intl.DateTimeFormat(lang, { day: "numeric", month: "short", hour: "numeric", minute: "2-digit" }).format(new Date(seconds * 1000));
  }

  const panel = (title, tag, body) => `
    <article class="hud-panel">
      <header class="panel-head"><h2 class="panel-title">${esc(t(title))}</h2>${tag}</header>
      ${body}
    </article>`;

  // ------------------------------------------------------------------ the frame
  function mount() {
    const root = $("deskSectionRoot");
    if (!root || state.mounted) return !!root;
    const kinds = state.data.watch_kinds.map((k) => `<option value="${esc(k)}">${esc(t(`dkK_${k}`))}</option>`).join("");
    root.innerHTML = `<div class="desk-grid">
      ${panel("dkDevices", `<button class="hud-btn sm" type="button" id="dkRefreshBtn">${esc(t("dkRefresh"))}</button>`, `<div class="list-stack" id="dkDevices"></div>`)}
      ${panel("dkGuard", `<span class="feed-tag" id="dkGuardTag"></span>`, `<p class="row-sub desk-hint">${esc(t("dkGuardHint"))}</p><div id="dkGuard"></div>`)}
      ${panel("dkMeetings", "", `<p class="row-sub desk-hint">${esc(t("dkMeetingHint"))}</p><div id="dkRecorder"></div><div class="list-stack desk-list" id="dkMeetingList"></div>`)}
      ${panel("dkWatches", "", `
        <form class="inline-form" id="dkWatchForm">
          <select class="hud-select" id="dkWatchKind" aria-label="${esc(t("dkKind"))}">${kinds}</select>
          <input class="hud-input" id="dkWatchTarget" dir="auto" required autocomplete="off" aria-label="${esc(t("dkTarget"))}">
          <input class="hud-input desk-number hidden" id="dkWatchPercent" type="number" min="0.1" max="90" step="0.1" placeholder="${esc(t("dkPercent"))}" aria-label="${esc(t("dkPercent"))}">
          <button class="hud-btn sm primary" type="submit">${esc(t("dkWatchAdd"))}</button>
        </form>
        <div class="list-stack desk-list" id="dkWatchList"></div>`)}
      ${panel("dkSettings", "", `<p class="row-sub desk-hint">${esc(t("dkSettingsHint"))}</p><form class="stack-form" id="dkSettingsForm"></form>`)}
    </div>`;
    state.mounted = true;
    $("dkRefreshBtn").addEventListener("click", () => { load(); loadDevices(); });
    const kind = $("dkWatchKind");
    const fit = () => {
      $("dkWatchTarget").placeholder = EXAMPLES[kind.value] || "";
      $("dkWatchPercent").classList.toggle("hidden", !WITH_PERCENT.has(kind.value));
    };
    kind.addEventListener("change", fit);
    fit();
    $("dkWatchForm").addEventListener("submit", async (e) => {
      e.preventDefault();
      const args = { kind: kind.value, target: $("dkWatchTarget").value.trim() };
      const percent = Number($("dkWatchPercent").value);
      if (WITH_PERCENT.has(kind.value) && percent > 0) args.threshold = percent;
      if (await press(e.submitter, "watch_add", args, { quiet: true })) $("dkWatchTarget").value = "";
    });
    $("dkSettingsForm").addEventListener("submit", saveSettings);
    renderSettings();
    return true;
  }

  // ------------------------------------------------------------------ devices
  function renderDevices(d) {
    const row = (label, text, cls) => `<div class="row-card"><div class="row-main">
        <div class="row-title">${esc(label)}</div><div class="row-sub desk-lines" dir="auto">${esc(text)}</div></div>
        ${cls ? `<span class="status-dot ${cls}"></span>` : ""}</div>`;
    const wait = t("dkChecking");
    const box = $("dkDevices");
    if (!box) return;
    if (!d) {
      box.innerHTML = ["dkCpu", "dkPhone"].map((k) => row(t(k), wait)).join("") + row("Telegram", wait) + row(t("dkHome"), wait);
      return;
    }
    const limit = state.data?.settings.heat_celsius;
    const hot = d.celsius != null && limit > 0 && d.celsius >= limit;
    const telegram = d.telegram.ok ? d.telegram.text : t(d.telegram.problem === "unreachable" ? "dkTgUnreachable" : "dkTgOff");
    const home = !d.home.configured ? t("dkHomeOff") : d.home.state.ok ? tr("dkHomeOn", { n: d.home.state.text }) : d.home.state.text;
    box.innerHTML = row(t("dkCpu"), d.celsius == null ? t("dkNoSensor") : `${Math.round(d.celsius)}°C`, d.celsius == null ? "" : hot ? "err" : "optimal")
      + row(t("dkPhone"), d.phone.ok ? d.phone.text : `${t("dkNoPhone")}\n${d.phone.text}`, d.phone.ok ? "optimal" : "")
      + row("Telegram", telegram, d.telegram.ok ? "optimal" : "err")
      + row(t("dkHome"), home, !d.home.configured ? "" : d.home.state.ok ? "optimal" : "err");
  }

  async function loadDevices() {
    renderDevices(null);
    try { renderDevices(await api("/api/desk/devices")); }
    catch (err) { const box = $("dkDevices"); if (box) box.innerHTML = `<div class="err">${esc(err.message)}</div>`; }
  }

  // ------------------------------------------------------------------ guard
  function pictureTime(name) {
    const m = name.match(/^(\d{4})(\d{2})(\d{2})-(\d{2})(\d{2})(\d{2})/);
    return m ? when(new Date(+m[1], m[2] - 1, +m[3], +m[4], +m[5], +m[6]).getTime() / 1000) : name;
  }

  function renderGuard(g) {
    const tag = $("dkGuardTag");
    tag.textContent = t(g.active ? "dkOn" : "dkOff");
    tag.classList.toggle("ok", g.active);
    const pictures = g.pictures.slice(0, 8).map((name) => {
      const label = tr("dkPicture", { t: pictureTime(name) });
      const url = `/api/desk/pictures/${encodeURIComponent(name)}`;
      return `<figure class="desk-shot"><a href="${esc(url)}" target="_blank" rel="noopener"><img src="${esc(url)}" alt="${esc(label)}" loading="lazy"></a>
        <figcaption>${esc(pictureTime(name))}<button class="hud-btn sm danger" type="button" data-picture="${esc(name)}" aria-label="${esc(`${t("dkDelete")}: ${label}`)}">✕</button></figcaption></figure>`;
    }).join("");
    $("dkGuard").innerHTML = `
      <div class="inline-form">
        <button class="hud-btn ${g.active ? "danger" : "primary"}" type="button" id="dkGuardBtn" ${g.camera || g.active ? "" : "disabled"}>${esc(t(g.active ? "dkGuardStop" : "dkGuardStart"))}</button>
        ${g.camera ? "" : `<span class="row-sub err">${esc(t("dkNoCamera"))}</span>`}
      </div>
      <div class="row-card desk-gap"><div class="row-main"><div class="row-sub">${esc(t(g.face ? "dkFaceKnown" : "dkFaceUnknown"))}</div></div>
        <div class="row-actions">
          <button class="hud-btn sm" type="button" id="dkFaceBtn" ${g.camera && !g.active ? "" : "disabled"}>${esc(t(g.face ? "dkFaceAgain" : "dkFaceEnroll"))}</button>
          ${g.face ? `<button class="hud-btn sm danger" type="button" id="dkFaceForgetBtn">${esc(t("dkFaceForget"))}</button>` : ""}
        </div></div>
      <div class="row-title desk-gap">${esc(t("dkPictures"))}</div>
      ${pictures ? `<div class="desk-shots">${pictures}</div>` : `<div class="muted">${esc(t("dkNoPictures"))}</div>`}`;
    $("dkGuardBtn").addEventListener("click", (e) => press(e.currentTarget, "guard", { action: g.active ? "off" : "on" }));
    $("dkFaceBtn").addEventListener("click", (e) => { toast(t("dkFaceLook"), "warn"); press(e.currentTarget, "face_id", { action: "enroll" }, { quiet: true }); });
    $("dkFaceForgetBtn")?.addEventListener("click", async (e) => {
      const button = e.currentTarget;
      if (await confirm({ title: t("dkFaceForget"), body: t("dkFaceForgetQ"), danger: true, confirmLabel: t("dkFaceForget") })) press(button, "face_id", { action: "forget" });
    });
    $("dkGuard").querySelectorAll("[data-picture]").forEach((b) => b.addEventListener("click", async () => {
      b.disabled = true;
      try { await api(`/api/desk/pictures/${encodeURIComponent(b.dataset.picture)}`, { method: "DELETE" }); } catch (err) { toast(err.message, "err"); }
      load();
    }));
  }

  // ------------------------------------------------------------------ meetings
  function renderRecorder(recording) {
    const box = $("dkRecorder");
    // A title being typed is not taken away by a refresh.
    const mode = recording ? "on" : "off";
    if (box.dataset.mode === mode && !recording) return;
    box.dataset.mode = mode;
    if (recording) {
      box.innerHTML = `<div class="row-card"><div class="row-main"><div class="row-title err" dir="auto">${esc(tr("dkRecording", { t: recording.title, m: Math.floor(recording.seconds / 60) }))}</div></div>
        <button class="hud-btn sm danger" type="button" id="dkStopBtn">${esc(t("dkStopRecord"))}</button></div>`;
      $("dkStopBtn").addEventListener("click", (e) => press(e.currentTarget, "meeting_stop", {}, { quiet: true }));
      return;
    }
    box.innerHTML = `<form class="inline-form" id="dkRecordForm">
      <input class="hud-input" id="dkMeetingTitle" dir="auto" maxlength="80" autocomplete="off" placeholder="${esc(t("dkMeetingName"))}" aria-label="${esc(t("dkMeetingName"))}">
      <button class="hud-btn sm primary" type="submit">${esc(t("dkRecord"))}</button></form>`;
    $("dkRecordForm").addEventListener("submit", (e) => { e.preventDefault(); press(e.submitter, "meeting_start", { title: $("dkMeetingTitle").value.trim() }); });
  }

  function renderMeetings({ recording, list }) {
    renderRecorder(recording);
    const box = $("dkMeetingList");
    // Summaries that are open stay open.
    const open = new Map([...box.querySelectorAll("[data-summary]:not(.hidden)")].map((el) => [el.dataset.summary, el.textContent]));
    box.innerHTML = list.map((m) => {
      // Jarvis ended while it was recorded: the sound is there, the write-up is not.
      const st = m.state === "recording" && !recording ? "interrupted" : m.state;
      const cls = st === "done" ? "ok" : st === "failed" || st === "interrupted" ? "err" : "";
      return `<div class="row-card desk-tall"><div class="row-main">
          <div class="row-title" dir="auto">${esc(m.title)} <span class="feed-tag ${cls}">${esc(t(`dkM_${st}`))}</span></div>
          <div class="row-sub" dir="auto">${esc(when(m.started))}${m.error ? ` · ${esc(m.error)}` : ""}</div>
          <div class="desk-summary ${open.has(m.id) ? "" : "hidden"}" data-summary="${esc(m.id)}" dir="auto">${esc(open.get(m.id) || "")}</div>
        </div><div class="row-actions">
          ${m.note ? `<button class="hud-btn sm" type="button" data-note="${esc(m.note)}" data-for="${esc(m.id)}" aria-expanded="${open.has(m.id)}">${esc(t(open.has(m.id) ? "dkHide" : "dkShow"))}</button>` : ""}
          ${st === "failed" || st === "interrupted" ? `<button class="hud-btn sm" type="button" data-again="${esc(m.id)}">${esc(t("dkRetry"))}</button>` : ""}
        </div></div>`;
    }).join("") || `<div class="muted">${esc(t("dkNoMeetings"))}</div>`;
    box.querySelectorAll("[data-again]").forEach((b) => b.addEventListener("click", () => press(b, "meeting_transcribe", { what: b.dataset.again }, { quiet: true })));
    box.querySelectorAll("[data-note]").forEach((b) => b.addEventListener("click", async () => {
      const summary = [...box.querySelectorAll("[data-summary]")].find((el) => el.dataset.summary === b.dataset.for);
      if (summary.classList.contains("hidden")) {
        try { summary.textContent = (await api(`/api/notes/${encodeURIComponent(b.dataset.note)}`)).text; }
        catch (err) { toast(err.message, "err"); return; }
      }
      const hidden = summary.classList.toggle("hidden");
      b.textContent = t(hidden ? "dkShow" : "dkHide");
      b.setAttribute("aria-expanded", String(!hidden));
    }));
  }

  // ------------------------------------------------------------------ watches
  function renderWatches(watches) {
    const box = $("dkWatchList");
    box.innerHTML = watches.map((w) => {
      const seen = w.last_change ? tr("dkChanged", { t: when(w.last_change) }) : w.last_check ? tr("dkChecked", { t: when(w.last_check) }) : t("dkNotChecked");
      return `<div class="row-card"><div class="row-main">
          <div class="row-title" dir="auto">${esc(w.label)} ${w.enabled ? "" : `<span class="feed-tag err">${esc(t("dkStopped"))}</span>`}</div>
          <div class="row-sub" dir="auto">${esc(t(`dkK_${w.kind}`))} · ${esc(seen)}</div>
          ${w.last_summary ? `<div class="row-sub desk-lines" dir="auto">${esc(w.last_summary)}</div>` : ""}
        </div><button class="hud-btn sm danger" type="button" data-watch="${esc(w.id)}" data-name="${esc(w.label)}">${esc(t("dkDelete"))}</button></div>`;
    }).join("") || `<div class="muted">${esc(t("dkNoWatches"))}</div>`;
    box.querySelectorAll("[data-watch]").forEach((b) => b.addEventListener("click", async () => {
      if (await confirm({ title: t("dkDelete"), body: tr("dkRemoveQ", { n: b.dataset.name }), danger: true, confirmLabel: t("dkDelete") })) press(b, "watch_remove", { id: b.dataset.watch }, { quiet: true });
    }));
  }

  // ------------------------------------------------------------------ settings
  function renderSettings() {
    const s = state.data.settings;
    const notices = s.notices.map((n) => `<label class="checkbox-field"><input type="checkbox" name="notify" value="${esc(n)}" ${s.notify.includes(n) ? "checked" : ""}> ${esc(t(`dkN_${n}`))}</label>`).join("");
    $("dkSettingsForm").innerHTML = `
      <label class="field">${esc(t("dkBreak"))}<input class="hud-input" id="dkBreakInput" type="number" min="0" max="600" step="1" required value="${esc(s.break_minutes)}"></label>
      <label class="field">${esc(t("dkHeat"))}<input class="hud-input" id="dkHeatInput" type="number" min="0" max="105" step="1" required value="${esc(s.heat_celsius)}"></label>
      <label class="checkbox-field"><input type="checkbox" id="dkGameInput" ${s.game_performance ? "checked" : ""}> ${esc(t("dkGame"))}</label>
      ${s.power_profiles ? "" : `<div class="row-sub warn" dir="auto">${esc(t("dkGameNeeds"))}</div>`}
      <fieldset class="desk-notices"><legend>${esc(t("dkNotify"))}</legend>${notices}</fieldset>
      <div class="form-row-end"><button class="hud-btn primary" type="submit">${esc(t("dkSave"))}</button></div>`;
  }

  async function saveSettings(e) {
    e.preventDefault();
    const heat = Number($("dkHeatInput").value);
    if (heat && heat < 60) { toast(t("dkHeatRange"), "err"); $("dkHeatInput").focus(); return; }
    const button = e.submitter;
    if (button) button.disabled = true;
    try {
      state.data.settings = await post("/api/desk/settings", {
        break_minutes: Number($("dkBreakInput").value),
        heat_celsius: heat,
        game_performance: $("dkGameInput").checked,
        notify: [...document.querySelectorAll('#dkSettingsForm [name="notify"]:checked')].map((i) => i.value),
      });
      renderSettings();
      toast(t("dkSaved"));
    } catch (err) {
      toast(err.message, "err");
      if (button) button.disabled = false;
    }
  }

  // ------------------------------------------------------------------ loading
  /** Everything but the devices and the settings form, which may be half filled in. */
  async function load() {
    let data;
    try { data = await api("/api/desk"); }
    catch (err) { const root = $("deskSectionRoot"); if (root && !state.mounted) root.innerHTML = `<div class="err">${esc(err.message)}</div>`; return; }
    state.data = data;
    if (!mount()) return;
    renderGuard(data.guard);
    renderMeetings(data.meetings);
    renderWatches(data.watches);
  }

  async function open() {
    await load();
    if (state.mounted) { renderSettings(); loadDevices(); }
  }

  function onViewChange(name) {
    state.open = name === "desk";
    clearInterval(state.timer);
    // The minutes of a recording, and watches that were checked.
    if (state.open) state.timer = setInterval(() => { if (!document.hidden) load(); }, 30000);
  }

  const MINE = new Set(["guard", "guard_alert", "meeting", "meeting_done", "monitor_alert", "monitor_stopped"]);
  function handleEvent(m) {
    if (state.open && MINE.has(m?.type)) load();
  }

  window.addEventListener("jarvis:lang", () => {
    if (!state.mounted) return;
    state.mounted = false;
    if (state.open) open();
  });

  window.JarvisDesk = { open, onViewChange, handleEvent };
})();
