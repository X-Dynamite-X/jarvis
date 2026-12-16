/* JARVIS — the studio's director: you write the film you want, read the plan and its time,
 * say yes, and watch Jarvis make it. studio.js owns the page and its data. */
(function () {
  "use strict";

  window.JarvisI18n?.add({
    stTabDirector: ["المخرج", "Director"],
    stDirHead: ["فيلم كامل من طلب واحد", "A WHOLE FILM FROM ONE WISH"],
    stDirHint: ["يخطط Jarvis اللقطات ويعرضها عليك مع الوقت. بعد موافقتك يرسمها ويحرّكها ويفحص كل لقطة، ثم يضيف التعليق والمؤثرات والموسيقى.", "Jarvis plans the shots and shows them to you with the time. After your yes it draws, animates and checks each one, then adds narration, effects and music."],
    stDirTask: ["صِف الفيلم: الموضوع والمدة واللغة والأسلوب… مثال: فيلم وثائقي قصير عن ثعلب في الغابة، 20 ثانية، بتعليق عربي", "Describe the film: subject, length, language, style… e.g. a 20-second documentary about a fox, narrated in English"],
    stDirQuick: ["سريع: صور تتحرك عليها الكاميرا بدل مقاطع حركة حقيقية", "Quick: a camera moving over pictures instead of clips that really move"],
    stDirPlan: ["خطّط الفيلم", "Plan the film"],
    stDirPlanning: ["يكتب Jarvis الخطة…", "Jarvis is writing the plan…"],
    stDirFilms: ["أفلامك", "YOUR FILMS"],
    stDirNone: ["لا أفلام بعد. صِف أول فيلم لك.", "No films yet. Describe your first one."],
    stDirS_draft: ["خطة تنتظر موافقتك", "A plan waiting for your yes"],
    stDirS_working: ["قيد الصنع", "Being made"],
    stDirS_stopped: ["متوقف", "Stopped"],
    stDirS_failed: ["تعذّر إكماله", "Failed"],
    stDirS_done: ["جاهز", "Ready"],
    stDirTime: ["المتبقي نحو {m} دقيقة", "About {m} minutes left"],
    stDirGuess: ["الوقت تخمين: لم يُصنع مثله هنا من قبل", "a guess: nothing like it was made here yet"],
    stDirStart: ["موافق، ابدأ", "Yes, start"],
    stDirGo: ["أكمل", "Go on"],
    stDirRevise: ["غيّر الخطة", "Change the plan"],
    stDirReviseHint: ["ماذا تريد أن يتغير في الخطة؟", "What should change in the plan?"],
    stDirRedo: ["أعد اللقطة", "Redo the shot"],
    stDirRedoHint: ["ماذا يتغير في اللقطة {n}؟ (اتركه فارغًا لإعادتها كما وُصفت)", "What should change in shot {n}? (empty: the same description again)"],
    stDirSend: ["نفّذ", "Go"],
    stDirShow: ["شاهد الفيلم", "Watch the film"],
    stDirDeleteQ: ["يُحذف المشروع وتبقى صوره ومقاطعه في الاستوديو.", "The project is deleted; its pictures and clips stay in the studio."],
    stDirMusic: ["الموسيقى: {m}", "Music: {m}"],
    stDirSeconds: ["{s} ث", "{s} s"],
    stDirW_voice: ["يقرأ التعليق", "Reading the narration"],
    stDirW_picture: ["يرسم اللقطة", "Drawing shot"],
    stDirW_clip: ["يحرّك اللقطة", "Animating shot"],
    stDirW_effect: ["يصنع مؤثر اللقطة", "Making the effect of shot"],
    stDirW_film: ["يجمع اللقطات", "Joining the shots"],
    stDirW_music: ["يؤلّف الموسيقى", "Making the music"],
    stDirW_mix: ["يركّب الصوت", "Putting the sound on"],
    stDirUnseen: ["لم تُفحص: لا يوجد نموذج يرى الصور. احكم عليها بنفسك.", "Not checked: no model that sees pictures. Judge it yourself."],
    "stDirN_no narration": ["بلا تعليق", "No narration"],
    "stDirN_no effect": ["بلا مؤثر", "No effect"],
    "stDirN_no music": ["بلا موسيقى", "No music"],
    "stDirN_no clip": ["صورة بدل المقطع", "A picture instead of the clip"],
  });

  /** `page` is what studio.js lends: its helpers and its state. */
  window.JarvisStudioDirector = function (page) {
    const { $, t, tr, esc, confirm, post, api, doing, panel, problem, url, show, load, state } = page;
    /** What is being written under a film: {id, action, shot}. */
    let asking = null;

    function html() {
      return panel("stDirHead", "", `<form class="stack-form" id="stDirForm">
        <p class="row-sub">${esc(t("stDirHint"))}</p>
        <textarea class="hud-input" id="stDirTask" rows="5" dir="auto" required maxlength="4000" placeholder="${esc(t("stDirTask"))}" aria-label="${esc(t("stDirTask"))}"></textarea>
        <label class="checkbox-field"><input type="checkbox" id="stDirQuick"> ${esc(t("stDirQuick"))}</label>
        <div class="form-row-end"><span class="row-sub" id="stDirWait" role="status"></span><button class="hud-btn primary" type="submit">${esc(t("stDirPlan"))}</button></div></form>`);
    }
    const listHtml = () => panel("stDirFilms", "", `<div class="list-stack" id="stDirList"></div>`);

    function wire() {
      $("stDirForm").addEventListener("submit", (e) => {
        e.preventDefault();
        $("stDirWait").textContent = t("stDirPlanning");
        doing(e.submitter, async () => {
          await post("/api/studio/projects", { task: $("stDirTask").value.trim(), quick: $("stDirQuick").checked });
          $("stDirTask").value = "";
          await load();
        }).finally(() => { if ($("stDirWait")) $("stDirWait").textContent = ""; });
      });
    }

    const path = (id) => `/api/studio/projects/${encodeURIComponent(id)}`;
    const direct = (button, id, body) => doing(button, async () => {
      await post(path(id), body);
      asking = null;
      await load();
    });

    function stepOf(p) {
      const [what, shot] = p.step.split(" ");
      return what ? `${t(`stDirW_${what}`)}${shot ? ` ${shot}/${p.shots.length}` : ""}` : "";
    }

    /** "no effect: why", or what the eye saw. */
    function noteOf(text) {
      const [, what, why] = text.match(/^(no (?:narration|effect|music|clip)): (.*)$/s) || [];
      return what ? `${t(`stDirN_${what}`)}: ${problem(why)}` : problem(text);
    }

    function shotHtml(p, shot, i) {
      const seen = shot.clip || shot.picture;
      const still = p.state === "working";
      return `<li class="studio-scene">${seen ? `<button class="studio-scene-shot" type="button" data-show="${esc(seen)}" aria-label="${esc(shot.scene)}"><img src="${esc(url(seen))}" alt="" loading="lazy"></button>` : `<span class="studio-scene-shot">${i + 1}</span>`}
        <div><div class="row-sub" dir="auto">${esc(shot.scene)}</div>
          ${shot.say ? `<div dir="auto">«${esc(shot.say)}»</div>` : ""}
          <div class="row-sub" dir="auto">${esc([tr("stDirSeconds", { s: shot.seconds }), shot.motion, shot.effect && `♪ ${shot.effect}`].filter(Boolean).join(" · "))}</div>
          ${shot.doubt ? `<div class="row-sub err" dir="auto">${esc(noteOf(shot.doubt))}</div>` : ""}
          ${shot.unseen ? `<div class="row-sub">${esc(t("stDirUnseen"))}</div>` : ""}
          ${still || p.state === "draft" ? "" : `<button class="hud-btn sm" type="button" data-ask="redo" data-shot="${i + 1}">${esc(t("stDirRedo"))}</button>`}</div></li>`;
    }

    function projectHtml(p) {
      const state = [t(`stDirS_${p.state}`), stepOf(p), p.state === "done" ? "" : tr("stDirTime", { m: Math.max(1, Math.ceil(p.expected / 60)) }), p.state !== "done" && !p.sure ? t("stDirGuess") : ""].filter(Boolean).join(" · ");
      const button = (action, label, kind = "") => `<button class="hud-btn sm ${kind}" type="button" data-do="${action}">${esc(t(label))}</button>`;
      const open = asking?.id === p.id ? asking : null;
      return `<section class="studio-project" data-project="${esc(p.id)}"><h3 dir="auto">${esc(p.title || p.task)}</h3>
        <p class="row-sub" dir="auto" role="status">${esc(state)}</p>
        ${p.error ? `<p class="row-sub err" dir="auto">${esc(noteOf(p.error))}</p>` : ""}
        <div class="inline-form">
          ${p.state === "working" ? button("stop", "stStop", "danger") : ""}
          ${p.state === "draft" ? button("start", "stDirStart", "primary") + `<button class="hud-btn sm" type="button" data-ask="revise">${esc(t("stDirRevise"))}</button>` : ""}
          ${["stopped", "failed"].includes(p.state) ? button("start", "stDirGo", "primary") : ""}
          ${p.result ? `<button class="hud-btn sm primary" type="button" data-show="${esc(p.result)}">${esc(t("stDirShow"))}</button>` : ""}
          ${p.state === "working" ? "" : button("delete", "stDelete", "danger")}</div>
        ${open ? `<form class="inline-form"><input class="hud-input" name="wish" dir="auto" maxlength="1000" ${open.action === "revise" ? "required" : ""} value="${esc(open.wish || "")}"
          placeholder="${esc(open.action === "revise" ? t("stDirReviseHint") : tr("stDirRedoHint", { n: open.shot }))}" aria-label="${esc(t(open.action === "revise" ? "stDirRevise" : "stDirRedo"))}">
          <button class="hud-btn sm primary" type="submit">${esc(t("stDirSend"))}</button></form>` : ""}
        <ol class="studio-scenes">${p.shots.map((shot, i) => shotHtml(p, shot, i)).join("")}</ol>
        ${p.music ? `<p class="row-sub" dir="auto">${esc(tr("stDirMusic", { m: p.music }))}</p>` : ""}</section>`;
    }

    function render() {
      const box = $("stDirList");
      const key = JSON.stringify([state.data.projects, asking?.id, asking?.action, asking?.shot]);
      // Half-written wishes survive a refresh.
      if (box.dataset.key === key) return;
      box.dataset.key = key;
      const writing = box.contains(document.activeElement) && document.activeElement.name === "wish";
      box.innerHTML = state.data.projects.map(projectHtml).join("") || `<div class="muted">${esc(t("stDirNone"))}</div>`;
      box.querySelectorAll("[data-project]").forEach((row) => {
        const id = row.dataset.project;
        row.querySelectorAll("[data-show]").forEach((b) => b.addEventListener("click", () => { show(b.dataset.show); $("stViewer").scrollIntoView({ block: "nearest" }); }));
        row.querySelectorAll("[data-ask]").forEach((b) => b.addEventListener("click", () => {
          asking = { id, action: b.dataset.ask, shot: Number(b.dataset.shot) || 0, wish: "" };
          render();
          box.querySelector("[name=wish]").focus();
        }));
        row.querySelector("[name=wish]")?.addEventListener("input", (e) => { asking.wish = e.target.value; });
        row.querySelector("form")?.addEventListener("submit", (e) => {
          e.preventDefault();
          direct(e.submitter, id, { action: asking.action, shot: asking.shot, wish: asking.wish.trim() });
        });
        row.querySelectorAll("[data-do]").forEach((b) => b.addEventListener("click", async () => {
          if (b.dataset.do !== "delete") { direct(b, id, { action: b.dataset.do }); return; }
          if (!await confirm({ title: t("stDelete"), body: t("stDirDeleteQ"), danger: true, confirmLabel: t("stDelete") })) return;
          doing(b, async () => { await api(path(id), { method: "DELETE" }); await load(); });
        }));
      });
      if (writing) box.querySelector("[name=wish]")?.focus();
    }

    /** A film moved on: the server tells it whole. */
    function told(project) {
      const all = state.data.projects;
      const at = all.findIndex((p) => p.id === project.id);
      if (at < 0) all.unshift(project); else all[at] = project;
      if (state.open && state.mounted) render();
    }

    return { html, listHtml, wire, render, told };
  };
})();
