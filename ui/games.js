/* JARVIS — the games: say what game you want, watch it being written, tried and mended,
 * play it, change it, go back, and take it along as a program or a web page. */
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
    navGames: ["الألعاب", "Games"],
    gmSub: ["صِف لعبة، فيكتبها Jarvis بمحرك Godot ويجرّبها ويصلحها حتى تعمل", "Describe a game: Jarvis writes it with Godot, tries it and mends it until it works"],
    gmNew: ["لعبة جديدة", "NEW GAME"],
    gmTitle: ["اسم اللعبة", "The game's name"],
    gmWish: ["صِف اللعبة: اللاعب والهدف والخطر والمفاتيح… مثال: سفينة فضاء تطلق النار على نيازك تتساقط، وثلاث أرواح", "Describe the game: player, goal, danger, keys… e.g. a spaceship shooting falling meteors, three lives"],
    gmKind: ["النوع", "Kind"],
    gmK_2d: ["ثنائية الأبعاد", "2D"],
    gmK_3d: ["ثلاثية الأبعاد", "3D"],
    gmWriter: ["من يكتب الكود", "Who writes the code"],
    gmOwn: ["Jarvis (نموذج المحادثة)", "Jarvis (the conversation's model)"],
    gmCostMax: ["يستهلك من رصيدك في {w}: ‏{m}$ كحد أقصى لهذا الطلب، وغالبًا أقل.", "Spends from your {w} account: at most ${m} for this wish, usually less."],
    gmCostFree: ["يستهلك من رصيدك في {w}، حتى {n} محاولات، ولا يستطيع Jarvis وضع حد للإنفاق.", "Spends from your {w} account, up to {n} tries; Jarvis cannot limit what it spends."],
    gmCostOwn: ["النموذج المحلي الصغير يناسب التغييرات البسيطة، ويتعثر في الألعاب الكبيرة.", "A small local model suits simple changes and struggles with larger games."],
    gmMake: ["أنشئ اللعبة", "Make the game"],
    gmEmpty: ["ابدأ بلعبة بسيطة جاهزة", "Begin with a simple ready game"],
    gmYes: ["موافق، ابدأ", "Yes, start"],
    gmSpend: ["كتابة اللعبة بوكيل برمجة", "Written by a coding agent"],
    gmList: ["ألعابك", "YOUR GAMES"],
    gmNone: ["لا ألعاب بعد.", "No games yet."],
    gmS_ready: ["جاهزة للعب", "Ready to play"],
    gmS_working: ["قيد الصنع", "Being made"],
    gmS_stopped: ["متوقفة قبل الاكتمال", "Stopped before it was finished"],
    gmS_failed: ["لم يكتمل الطلب الأخير", "The last wish did not come out right"],
    gmW_write: ["يكتب الكود، المحاولة {n} من {m}", "Writing the code, try {n} of {m}"],
    gmW_check: ["يجرّب اللعبة، المحاولة {n} من {m}", "Trying the game, try {n} of {m}"],
    gmPlay: ["العب", "Play"],
    gmOpen: ["النافذة مفتوحة", "Its window is open"],
    gmEditor: ["افتحها في Godot", "Open in Godot"],
    gmChange: ["غيّر أو أضف", "Change or add"],
    gmChangeHint: ["مثال: أضف أعداء يتحركون، واجعل القفز أعلى", "e.g. add moving enemies and make the jump higher"],
    gmGo: ["نفّذ", "Go"],
    gmGoOn: ["حاول من جديد", "Try again"],
    gmMend: ["أصلح الأخطاء", "Mend the errors"],
    gmMendWish: ["أصلح هذه الأخطاء ولا تغيّر شيئًا آخر:\n{p}", "Mend these errors and change nothing else:\n{p}"],
    gmUndo: ["تراجع عن آخر طلب", "Undo the last wish"],
    gmUndoQ: ["تعود اللعبة كما كانت قبل الطلب الأخير.", "The game goes back to what it was before the last wish."],
    gmUndoDone: ["عادت اللعبة كما كانت", "The game is as it was"],
    gmCheck: ["افحص", "Check"],
    gmChecked: ["تعمل دون أخطاء", "It runs without errors"],
    gmStill: ["تعمل، لكن لا شيء يتحرك عند ضغط المفاتيح", "It runs, but nothing moves when its keys are pressed"],
    gmStop: ["أوقف", "Stop"],
    gmDelete: ["حذف", "Delete"],
    gmDeleteQ: ["ينتقل مشروع اللعبة إلى سلة المهملات.", "The game's project goes to the wastebasket."],
    gmLinux: ["صدّر لـ Linux", "Export for Linux"],
    gmWeb: ["صدّر للويب", "Export for the web"],
    gmExported: ["صُدّرت إلى: {p}", "Exported to: {p}"],
    gmWebNote: ["نسخة الويب تعمل بعد رفعها إلى خادم أو موقع ألعاب، لا بفتح الملف مباشرة.", "The web version runs from a web server or a game site, not by opening the file."],
    gmWrong: ["أخطاء آخر تشغيل", "Errors of the last run"],
    gmDoubt: ["ملاحظة الفحص: {p}", "The look at it says: {p}"],
    gmUnseen: ["تعمل دون أخطاء، لكن لا يوجد نموذج يرى الصور ليفحص شكلها. احكم عليها بنفسك.", "It runs without errors, but no model that sees pictures looked at it. Judge it yourself."],
    gmShot: ["لقطة {n} من تجربة اللعبة", "Picture {n} of the try"],
    gmMade: ["ما طُلب حتى الآن", "Wishes so far"],
    gmAssets: ["صور وأصوات اللعبة", "The game's pictures and sounds"],
    gmGive: ["أضف من الاستوديو", "Add from the studio"],
    gmGiveWhat: ["صورة أو صوت من الاستوديو", "A studio picture or sound"],
    gmGiven: ["أُضيف. اطلب الآن أين يظهر في اللعبة.", "Added. Now say where it should appear in the game."],
    gmFolder: ["المجلد: {p}", "Folder: {p}"],
    gmReady: ["اللعبة «{g}» جاهزة", "The game “{g}” is ready"],
    gmFailed: ["اللعبة «{g}» لم تكتمل كما طلبت", "The game “{g}” did not come out right"],
    gmInstall: ["لتثبيته: python3 scripts/install_godot.py", "To install it: python3 scripts/install_godot.py"],
  });

  /** What the server says, for Arabic readers. */
  const PROBLEMS = [
    [/^Godot is not at (.*)$/, "محرك Godot غير موجود في $1"],
    [/^(.*) is not installed$/, "$1 غير مثبّت"],
    [/^the game needs a name$/, "اللعبة تحتاج اسمًا"],
    [/^say what the game should be like$/, "صِف ما تريده في اللعبة"],
    [/^the description is longer than (\d+) characters$/, "الوصف أطول من $1 حرف"],
    [/^no such game$/, "هذه اللعبة غير موجودة"],
    [/^the game is being made: .*$/, "اللعبة قيد الصنع: أوقفها أولًا أو انتظرها"],
    [/^another game is being made: .*$/, "لعبة أخرى قيد الصنع: انتظرها أو أوقفها"],
    [/^the game is not being made$/, "اللعبة ليست قيد الصنع"],
    [/^the game is open already$/, "نافذة اللعبة مفتوحة"],
    [/^the game is in use: .*$/, "اللعبة قيد الاستخدام: أوقفها أو أغلق نافذتها أولًا"],
    [/^the game's folder is gone: (.*)$/, "مجلد اللعبة غير موجود: $1"],
    [/^there is nothing to go back to$/, "لا يوجد ما تعود إليه"],
    [/^there is no screen to show the game on$/, "لا توجد شاشة لعرض اللعبة"],
    [/^there is no such picture or sound in the studio$/, "لا توجد هذه الصورة أو الصوت في الاستوديو"],
    [/^the sound could not be prepared: (.*)$/s, "تعذّر تجهيز الصوت: $1"],
    [/^the game closed with an error \(exit (\S+)\): (.*)$/s, "أُغلقت اللعبة بخطأ ($1): $2"],
    [/^after (\d+) tries this is still wrong: (.*)$/s, "بقي هذا بعد $1 محاولات: $2"],
    [/^the game is too large for Jarvis's own model: .*$/, "اللعبة أكبر من قدرة نموذج المحادثة: اختر وكيل برمجة"],
    [/^the model's answer had no files in it$/, "لم يكتب النموذج أي ملف"],
    [/^the model wanted to write (.*), which is not a file of the game$/, "أراد النموذج الكتابة خارج اللعبة: $1"],
    [/^the writer (.*) is not installed$/, "الكاتب $1 غير مثبّت"],
    [/^the export template is not at (.*)$/, "قالب التصدير غير موجود في $1"],
    [/^Godot could not export the game: (.*)$/s, "تعذّر على Godot تصدير اللعبة: $1"],
    [/^Godot did not finish reading the project$/, "لم يُكمل Godot قراءة المشروع"],
    [/^The game froze: .*$/, "تجمّدت اللعبة: توقفت عن الاستجابة، وقد تكون فيها حلقة لا تنتهي"],
    [/^The game closed by itself or crashed \(exit (\S+)\): (.*)$/s, "أُغلقت اللعبة وحدها أو انهارت ($1): $2"],
  ];
  function problem(text) {
    if (I18N?.lang !== "ar") return text;
    const known = PROBLEMS.find(([said]) => said.test(text));
    return known ? text.replace(known[0], known[1]) : text;
  }

  const state = { data: null, mounted: false, open: false, /** What is half written in each game's field. */ wishes: {}, things: null, unfolded: new Set() };

  async function api(path, opts = {}) {
    const token = document.querySelector('meta[name="jarvis-token"]')?.content || "";
    const res = await fetch(path, { ...opts, headers: { "Content-Type": "application/json", Authorization: `Bearer ${token}`, ...opts.headers } });
    const body = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(body.detail || res.statusText);
    return body;
  }
  const post = (path, body) => api(path, { method: "POST", body: JSON.stringify(body ?? {}) });

  async function doing(button, work) {
    if (button) button.disabled = true;
    try { return await work(); }
    catch (err) { toast(problem(err.message), "err"); return null; }
    finally { if (button) button.disabled = false; }
  }

  const path = (id) => `/api/games/${encodeURIComponent(id)}`;
  const writerOf = (id) => state.data.writers.find((w) => w.id === id) || state.data.writers[0];
  const writerName = (w) => (w.agent ? w.name : t("gmOwn"));
  const writerOptions = (chosen) => state.data.writers.map((w) => `<option value="${esc(w.id)}" ${w.id === chosen ? "selected" : ""}>${esc(writerName(w))}</option>`).join("");
  function costOf(w) {
    if (!w.agent) return t("gmCostOwn");
    return w.most_usd ? tr("gmCostMax", { w: w.name, m: w.most_usd.toFixed(2) }) : tr("gmCostFree", { w: w.name, n: state.data.tries });
  }
  /** An agent spends your money: you say yes each time. */
  const agreed = (writer) => (!writer.agent ? true : confirm({ title: t("gmSpend"), body: costOf(writer), confirmLabel: t("gmYes") }));

  function took(game) {
    const all = state.data.games;
    const at = all.findIndex((g) => g.id === game.id);
    if (at < 0) all.unshift(game); else all[at] = game;
  }

  // ------------------------------------------------------------------ the page
  function mount() {
    const root = $("gamesSectionRoot");
    if (!root) return false;
    if (state.mounted) return true;
    const panel = (title, body) => `<article class="hud-panel"><header class="panel-head"><h2 class="panel-title">${esc(t(title))}</h2></header>${body}</article>`;
    root.innerHTML = `<div class="studio-grid"><div class="studio-side"><div id="gmMissing"></div>
      ${panel("gmNew", `<form class="stack-form" id="gmForm">
        <input class="hud-input" name="title" dir="auto" maxlength="60" placeholder="${esc(t("gmTitle"))}" aria-label="${esc(t("gmTitle"))}">
        <textarea class="hud-input" name="wish" rows="6" dir="auto" maxlength="4000" placeholder="${esc(t("gmWish"))}" aria-label="${esc(t("gmWish"))}"></textarea>
        <div class="studio-fields"><label>${esc(t("gmKind"))}<select class="hud-select" name="kind"><option value="2d">${esc(t("gmK_2d"))}</option><option value="3d">${esc(t("gmK_3d"))}</option></select></label>
        <label>${esc(t("gmWriter"))}<select class="hud-select" name="writer">${writerOptions("jarvis")}</select></label></div>
        <p class="row-sub" id="gmCost"></p>
        <div class="form-row-end"><button class="hud-btn" type="submit" name="how" value="empty">${esc(t("gmEmpty"))}</button><button class="hud-btn primary" type="submit" name="how" value="make">${esc(t("gmMake"))}</button></div></form>`)}
      </div><div class="studio-main">${panel("gmList", `<div class="list-stack" id="gmList"></div>`)}</div></div>`;
    const form = $("gmForm");
    const cost = () => { $("gmCost").textContent = costOf(writerOf(form.elements.writer.value)); };
    form.elements.writer.addEventListener("change", cost);
    cost();
    form.addEventListener("submit", async (e) => {
      e.preventDefault();
      const { title, wish, kind, writer } = form.elements;
      const empty = e.submitter?.value === "empty";
      const needed = empty ? title : wish;
      if (!needed.value.trim()) { toast(problem(empty ? "the game needs a name" : "say what the game should be like"), "err"); needed.focus(); return; }
      if (!empty && !await agreed(writerOf(writer.value))) return;
      doing(e.submitter, async () => {
        await post("/api/games", { title: title.value.trim(), wish: empty ? "" : wish.value.trim(), kind: kind.value, writer: writer.value });
        title.value = "";
        if (!empty) wish.value = "";
        await load();
      });
    });
    state.mounted = true;
    return true;
  }

  function stepOf(game) {
    const [what, n] = game.step.split(" ");
    return what ? tr(`gmW_${what}`, { n, m: state.data.tries }) : "";
  }

  function thingsHtml() {
    const { pictures, sounds } = state.things || { pictures: [], sounds: [] };
    return [...pictures.map((p) => ["▣", p]), ...sounds.map((s) => ["♪", s])].map(([mark, thing]) => `<option value="${esc(thing.id)}">${mark} ${esc((thing.prompt || thing.id).slice(0, 60))}</option>`).join("");
  }

  function gameHtml(game) {
    const working = game.state === "working";
    const open = state.data.open.includes(game.id);
    const wishes = game.versions.filter((v) => v.wish);
    const button = (action, label, kind = "", off = false) => `<button class="hud-btn sm ${kind}" type="button" data-do="${action}" ${off ? "disabled" : ""}>${esc(t(label))}</button>`;
    const unfinished = ["failed", "stopped"].includes(game.state);
    const shots = game.pictures ? [0, 1, 2].map((n) => `<img src="${path(game.id)}/pictures/${n}?v=${game.pictures}" alt="${esc(tr("gmShot", { n: n + 1 }))}" loading="lazy" width="1152" height="648">`).join("") : "";
    const exported = Object.entries(game.exports).map(([kind, file]) => `<p class="row-sub" dir="auto">${esc(tr("gmExported", { p: file }))}${kind === "web" ? ` ${esc(t("gmWebNote"))}` : ""}</p>`).join("");
    return `<section class="studio-project" data-game="${esc(game.id)}"><h3 dir="auto">${esc(game.title)}</h3>
      <p class="row-sub" role="status">${esc([t(`gmK_${game.kind}`), t(`gmS_${game.state}`), stepOf(game), open ? t("gmOpen") : ""].filter(Boolean).join(" · "))}</p>
      ${working ? `<progress class="studio-bar" aria-label="${esc(stepOf(game))}"></progress>` : ""}
      ${(working || unfinished) && game.wish ? `<p dir="auto">«${esc(game.wish)}»</p>` : ""}
      ${game.error ? `<p class="row-sub err" dir="auto">${esc(problem(game.error))}</p>` : ""}
      ${shots ? `<div class="game-shots">${shots}</div>` : ""}
      ${!working && game.report.problems.length && !game.error ? `<div><p class="row-sub err">${esc(t("gmWrong"))}</p><ul class="game-faults" dir="auto">${game.report.problems.map((p) => `<li>${esc(problem(p))}</li>`).join("")}</ul></div>` : ""}
      ${game.doubt ? `<p class="row-sub err" dir="auto">${esc(tr("gmDoubt", { p: game.doubt }))}</p>` : ""}
      ${game.unseen && game.state === "ready" ? `<p class="row-sub">${esc(t("gmUnseen"))}</p>` : ""}
      <div class="inline-form">
        ${working ? button("stop", "gmStop", "danger") : `${button("play", "gmPlay", "primary", open)}${button("editor", "gmEditor", "", open)}
          ${unfinished && game.wish ? button("again", "gmGoOn") : ""}
          ${game.state === "ready" && game.report.problems.length ? button("mend", "gmMend") : ""}
          ${button("check", "gmCheck")}
          ${unfinished || game.versions.length > 1 ? button("undo", "gmUndo") : ""}`}</div>
      ${working ? "" : `<form class="stack-form" data-form="change"><textarea class="hud-input" name="wish" rows="2" dir="auto" maxlength="4000" required placeholder="${esc(t("gmChangeHint"))}" aria-label="${esc(t("gmChange"))}">${esc(state.wishes[game.id] || "")}</textarea>
        <div class="inline-form"><select class="hud-select" name="writer" aria-label="${esc(t("gmWriter"))}">${writerOptions(game.writer)}</select><button class="hud-btn sm primary" type="submit">${esc(t("gmChange"))}</button></div></form>
      <details data-more ${state.unfolded.has(game.id) ? "open" : ""}><summary>${esc(t("gmAssets"))} · ${esc(t("gmMade"))}</summary><div class="stack-form">
        ${game.assets.length ? `<ul class="game-faults" dir="auto">${game.assets.map((a) => `<li>${esc(a.about)}</li>`).join("")}</ul>` : ""}
        <form class="inline-form" data-form="give"><select class="hud-select" name="thing" required aria-label="${esc(t("gmGiveWhat"))}"><option value="">${esc(t("gmGiveWhat"))}</option>${thingsHtml()}</select><button class="hud-btn sm" type="submit">${esc(t("gmGive"))}</button></form>
        ${wishes.length ? `<ol class="game-faults" dir="auto">${wishes.map((v) => `<li>${esc(v.wish)}</li>`).join("")}</ol>` : ""}
        <p class="row-sub" dir="auto">${esc(tr("gmFolder", { p: `${state.data.folder}/${game.folder}` }))}</p>
        <div class="inline-form">${button("linux", "gmLinux")}${button("web", "gmWeb")}${button("delete", "gmDelete", "danger", open)}</div>
        ${exported}</div></details>`}</section>`;
  }

  async function act(button, game, action) {
    const go = (body, after) => doing(button, async () => {
      const { game: now } = await post(path(game.id), body);
      took(now);
      after?.(now);
      render();
    });
    const again = async (wish) => { if (await agreed(writerOf(game.writer))) await go({ action: "make", wish, writer: game.writer }); };
    switch (action) {
      case "again": return again("");
      case "mend": return again(tr("gmMendWish", { p: game.report.problems.join("\n") }).slice(0, 4000));
      case "check": return go({ action }, (now) => toast(now.report.problems.length ? t("gmWrong") : t(now.report.moved ? "gmChecked" : "gmStill"), now.report.problems.length ? "err" : ""));
      case "undo": if (await confirm({ title: t("gmUndo"), body: t("gmUndoQ"), confirmLabel: t("gmUndo") })) await go({ action }, () => toast(t("gmUndoDone"))); return undefined;
      case "linux": case "web": return go({ action: "export", target: action }, (now) => toast(tr("gmExported", { p: now.exports[action] })));
      case "delete":
        if (!await confirm({ title: t("gmDelete"), body: t("gmDeleteQ"), danger: true, confirmLabel: t("gmDelete") })) return undefined;
        return doing(button, async () => { await api(path(game.id), { method: "DELETE" }); await load(); });
      default: return go({ action });
    }
  }

  function render() {
    const box = $("gmList");
    const { games, open } = state.data;
    const key = JSON.stringify([games, open, state.things]);
    if (box.dataset.key === key) return;
    box.dataset.key = key;
    // What you are writing stays, with the cursor.
    const at = document.activeElement;
    const writing = box.contains(at) && at.name === "wish" ? { id: at.closest("[data-game]").dataset.game, from: at.selectionStart, to: at.selectionEnd } : null;
    box.innerHTML = games.map(gameHtml).join("") || `<div class="muted">${esc(t("gmNone"))}</div>`;
    box.querySelectorAll("[data-game]").forEach((row) => {
      const game = games.find((g) => g.id === row.dataset.game);
      row.querySelectorAll("[data-do]").forEach((b) => b.addEventListener("click", () => act(b, game, b.dataset.do)));
      row.querySelector("[name=wish]")?.addEventListener("input", (e) => { state.wishes[game.id] = e.target.value; });
      row.querySelector("[data-more]")?.addEventListener("toggle", (e) => {
        state.unfolded[e.target.open ? "add" : "delete"](game.id);
        if (e.target.open && !state.things) loadThings();
      });
      row.querySelector("[data-form=change]")?.addEventListener("submit", async (e) => {
        e.preventDefault();
        const { wish, writer } = e.target.elements;
        const [said, by] = [wish.value.trim(), writerOf(writer.value)];
        if (!said || !await agreed(by)) return;
        doing(e.submitter, async () => {
          const { game: now } = await post(path(game.id), { action: "make", wish: said, writer: by.id });
          delete state.wishes[game.id];
          took(now);
          render();
        });
      });
      row.querySelector("[data-form=give]")?.addEventListener("submit", (e) => {
        e.preventDefault();
        doing(e.submitter, async () => {
          took((await post(path(game.id), { action: "give", thing: e.target.elements.thing.value })).game);
          toast(t("gmGiven"));
          render();
        });
      });
    });
    if (writing) {
      const field = box.querySelector(`[data-game="${CSS.escape(writing.id)}"] [name=wish]`);
      field?.focus();
      field?.setSelectionRange(writing.from, writing.to);
    }
  }

  // ------------------------------------------------------------------ loading
  async function loadThings() {
    try {
      const studio = await api("/api/studio");
      state.things = { pictures: studio.pictures.filter((p) => !p.video), sounds: studio.sound?.sounds || [] };
      render();
    } catch (err) { toast(problem(err.message), "err"); }
  }

  async function load() {
    try { state.data = await api("/api/games"); }
    catch (err) { const root = $("gamesSectionRoot"); if (root && !state.mounted) root.innerHTML = `<div class="err">${esc(problem(err.message))}</div>`; return; }
    if (!mount()) return;
    const { missing } = state.data;
    $("gmMissing").innerHTML = missing ? `<div class="row-card"><div class="row-sub err" dir="auto">${esc(problem(missing))}${missing.startsWith("Godot") ? `<br>${esc(t("gmInstall"))}` : ""}</div></div>` : "";
    state.things = null;
    if (state.unfolded.size) await loadThings();
    render();
  }

  function onViewChange(name) { state.open = name === "games"; }

  function handleEvent(m) {
    if (m?.type === "game" && state.data) {
      took(m.game);
      state.data.open = state.data.open.filter((id) => id !== m.game.id).concat(m.open ? m.game.id : []);
      if (state.open && state.mounted) render();
    } else if (m?.type === "game_done") {
      const good = m.game.state === "ready";
      toast(tr(good ? "gmReady" : "gmFailed", { g: m.game.title }), good ? "" : "err");
    }
  }

  window.addEventListener("jarvis:lang", () => {
    if (!state.mounted) return;
    state.mounted = false;
    if (state.open) load();
  });

  window.JarvisGames = { open: load, onViewChange, handleEvent };
})();
