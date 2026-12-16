/* JARVIS — the studio's sounds: music, effects and narration made on this computer, and laid
 * under a video. studio.js owns the page and its data; this is its Sound tab. */
(function () {
  "use strict";

  window.JarvisI18n?.add({
    stTabSound: ["الصوت", "Sound"],
    stSndHead: ["صوت جديد", "NEW SOUND"],
    stSndKind: ["ماذا تريد؟", "What kind?"],
    stW_music: ["موسيقى أو أغنية", "Music or a song"],
    stW_effect: ["مؤثر صوتي", "Sound effect"],
    stW_voice: ["قراءة نص", "Read a text aloud"],
    stT_music: ["موسيقى", "Music"],
    stT_effect: ["مؤثر", "Effect"],
    stT_voice: ["تعليق صوتي", "Narration"],
    stT_mine: ["من جهازك", "Yours"],
    stSndP_music: ["صِف الموسيقى: الأسلوب والآلات والمزاج… مثال: عود هادئ مع كمان", "Describe the music: style, instruments, mood… e.g. calm oud with strings"],
    stSndP_effect: ["صِف ما يُسمع… مثال: خطوات على أوراق جافة", "Describe what is heard… e.g. steps on dry leaves"],
    stSndP_voice: ["اكتب النص الذي يُقرأ", "Write the text to read"],
    stLyrics: ["كلمات الأغنية (اتركها فارغة لموسيقى بلا غناء)", "Lyrics (leave empty for music without singing)"],
    stLyricsHint: ["[Verse]\nالمقطع…\n[Chorus]\nاللازمة…", "[Verse]\nthe verse…\n[Chorus]\nthe chorus…"],
    stReader: ["الصوت القارئ", "Voice"],
    stReaderJarvis: ["صوت Jarvis الحالي", "Jarvis's voice now"],
    stSndMake: ["اصنع الصوت", "Make the sound"],
    stSndBring: ["أحضر صوتًا من جهازك", "Bring a sound of yours"],
    stSndNoModel: ["لا يوجد نموذج جاهز لهذا النوع. راجع «نماذج الصوت» في الأسفل.", "No model is ready for this kind. See “Sound models” below."],
    stSndNoProgram: ["برنامج الصوت غير موجود في {p}. عدّل [studio] في jarvis.toml.", "The sound program is not at {p}. Set it under [studio] in jarvis.toml."],
    stSounds: ["أصواتك", "YOUR SOUNDS"],
    stSndNone: ["لا أصوات بعد.", "No sounds yet."],
    stSndDeleteQ: ["يُحذف هذا الصوت نهائيًا. الفيديوهات التي استُخدم فيها تبقى كما هي.", "This sound is deleted for good. Videos it was used in stay as they are."],
    stSndUse: ["أضف إلى الفيديو", "Add to the video"],
    stMixHead: ["ركّب الصوت على فيديو", "PUT SOUND ON A VIDEO"],
    stMixHint: ["اضغط «أضف إلى الفيديو» عند الأصوات التي تريدها. تنخفض الموسيقى وحدها تحت الكلام، ويبقى الفيديو الأصلي.", "Press “Add to the video” on the sounds you want. Music goes quiet under speech by itself, and the original video stays."],
    stMixVideo: ["الفيديو", "Video"],
    stMixNoVideo: ["لا فيديو في الاستوديو بعد.", "The studio has no video yet."],
    stMixAt: ["يبدأ عند الثانية", "Begins at second"],
    stMixVolume: ["مستوى الصوت", "Volume"],
    stMixRepeat: ["يتكرر حتى النهاية", "Repeats to the end"],
    stMixFade: ["بداية ونهاية ناعمتان", "Soft start and end"],
    stMixDrop: ["أزل", "Remove"],
    stMixKeep: ["أبقِ صوت الفيديو الحالي", "Keep the video's own sound"],
    stMixMake: ["ركّب الصوت", "Put the sound on"],
    stSndModels: ["نماذج الصوت", "SOUND MODELS"],
    stMusics: ["يؤلّف الموسيقى", "Makes music"],
    stEffects: ["يصنع المؤثرات", "Makes effects"],
    stSndProgram: ["البرنامج الذي يشغّله", "The program that runs it"],
    stSndMin: ["أقصر مدة (ثانية)", "Shortest (seconds)"],
    stSndUsual: ["المدة المعتادة (ثانية)", "Usual length (seconds)"],
    stSndMax: ["أطول مدة (ثانية)", "Longest (seconds)"],
    stA_dit: ["النموذج الرئيسي (DiT)", "The main model (DiT)"],
    stA_lm: ["مخطط الأغنية (LM)", "The song's planner (LM)"],
    stA_embedding: ["قارئ الوصف (Embedding)", "Prompt reader (embedding)"],
    stA_vae: ["المحوّل إلى صوت (VAE)", "Decoder to sound (VAE)"],
    stA_same: ["المحوّل إلى صوت (SAME)", "Decoder to sound (SAME)"],
    stA_cond: ["المكيّف (Conditioner)", "Conditioner"],
    stA_t5: ["قارئ الوصف (T5)", "Prompt reader (T5)"],
    stA_tok: ["قاموس القارئ (Vocab)", "The reader's vocabulary"],
  });

  const WORKS = ["music", "effect", "voice"];

  /** `page` is what studio.js lends: its helpers and its state. */
  window.JarvisStudioSound = function (page) {
    const { $, t, tr, esc, confirm, post, api, doing, options, panel, number, modelRows, picked, load, state, clock } = page;
    /** The sounds of the video: {sound, at, volume, repeat, fade}. */
    let tracks = [];

    const data = () => state.data.sound;
    const find = (id) => data().sounds.find((s) => s.id === id);
    const ready = (work) => data().models.filter((m) => !m.missing.length && m.makes.includes(work));
    const card = () => data().models.find((m) => m.id === $("stSndModel").value);
    const url = (id) => `/api/studio/sounds/${encodeURIComponent(id)}`;
    const kindOf = (s) => s.work || "mine";
    const videos = () => state.data.pictures.filter((p) => p.video);

    function html() {
      const groups = new Map();
      for (const v of data().voices) groups.set(v.dialect, [...(groups.get(v.dialect) || []), v]);
      const readers = [...groups].map(([dialect, voices]) => `<optgroup label="${esc(dialect)}">${voices.map((v) => `<option value="${esc(v.id)}">${esc(v.name)}</option>`).join("")}</optgroup>`).join("");
      return panel("stSndHead", "", `<p class="row-sub err" id="stSndMissing" dir="auto" hidden></p><form class="stack-form" id="stSndForm">
          <label class="field">${esc(t("stSndKind"))}<select class="hud-select" id="stSndWork">${options(WORKS, (w) => t(`stW_${w}`))}</select></label>
          <textarea class="hud-input" id="stSndPrompt" rows="3" dir="auto" required maxlength="4000"></textarea>
          <label class="field" id="stSndLyricsRow">${esc(t("stLyrics"))}<textarea class="hud-input" id="stSndLyrics" rows="5" dir="auto" maxlength="4000" placeholder="${esc(t("stLyricsHint"))}"></textarea></label>
          <label class="field" id="stSndVoiceRow">${esc(t("stReader"))}<select class="hud-select" id="stSndVoice"><option value="">${esc(t("stReaderJarvis"))}</option>${readers}</select></label>
          <div class="studio-fields" id="stSndModelRow">
            <label class="field">${esc(t("stModel"))}<select class="hud-select" id="stSndModel"></select></label>
            <label class="field">${esc(t("stClipLength"))}<input class="hud-input" id="stSndSeconds" type="number" min="0.5" step="0.5" required></label>
          </div>
          <p class="row-sub" id="stSndNoModel">${esc(t("stSndNoModel"))}</p>
          <div class="form-row-end"><label class="hud-btn studio-file">${esc(t("stSndBring"))}<input type="file" id="stSndBring" accept="audio/*,video/*"></label>
            <button class="hud-btn primary" type="submit" id="stSndBtn">${esc(t("stSndMake"))}</button></div></form>`)
        + panel("stMixHead", "", `<p class="row-sub">${esc(t("stMixHint"))}</p><p class="row-sub" id="stMixNone">${esc(t("stMixNoVideo"))}</p>
          <form class="stack-form" id="stMixForm">
          <label class="field">${esc(t("stMixVideo"))}<select class="hud-select" id="stMixVideo"></select></label>
          <div class="list-stack" id="stMixTracks"></div>
          <label class="checkbox-field"><input type="checkbox" id="stMixKeep" checked> ${esc(t("stMixKeep"))}</label>
          <div class="form-row-end"><button class="hud-btn primary" type="submit" id="stMixBtn">${esc(t("stMixMake"))}</button></div></form>`);
    }

    /** The list of sounds, over the pictures while this tab is open. */
    const listHtml = () => panel("stSounds", "", `<div class="list-stack" id="stSndList"></div>`);
    const modelsHtml = () => panel("stSndModels", `<button class="hud-btn sm" type="button" id="stSndAdd">${esc(t("stAdd"))}</button>`,
      `<div id="stSndCards"></div><form class="stack-form hidden studio-card-form" id="stSndCardForm"></form>`);

    function wire() {
      $("stSndWork").addEventListener("change", fitWork);
      $("stSndModel").addEventListener("change", fitModel);
      $("stSndForm").addEventListener("submit", (e) => {
        e.preventDefault();
        const work = $("stSndWork").value;
        const read = work === "voice";
        doing(e.submitter, async () => {
          await post("/api/studio/sound", {
            work, prompt: $("stSndPrompt").value.trim(), lyrics: $("stSndLyricsRow").hidden ? "" : $("stSndLyrics").value.trim(),
            voice: read ? $("stSndVoice").value : "", model: read ? "" : $("stSndModel").value, seconds: read ? null : Number($("stSndSeconds").value),
          });
          await load();
        });
      });
      $("stSndBring").addEventListener("change", (e) => {
        const file = e.target.files[0];
        e.target.value = "";
        if (file) doing(null, async () => { await api(`/api/studio/sounds?name=${encodeURIComponent(file.name)}`, { method: "POST", body: file }); await load(); });
      });
      $("stMixForm").addEventListener("submit", (e) => {
        e.preventDefault();
        doing(e.submitter, async () => {
          await post("/api/studio/mix", { video: $("stMixVideo").value, tracks, keep: $("stMixKeep").checked });
          await load();
        });
      });
      $("stSndAdd").addEventListener("click", () => cardForm(null));
      fitWork();
    }

    // ---------------------------------------------------------------- a new sound
    function fitWork() {
      const work = $("stSndWork").value;
      const read = work === "voice";
      const models = read ? [] : ready(work);
      const input = $("stSndPrompt");
      input.placeholder = t(`stSndP_${work}`);
      input.setAttribute("aria-label", t(`stSndP_${work}`));
      $("stSndVoiceRow").hidden = !read;
      $("stSndModelRow").hidden = !models.length;
      $("stSndSeconds").disabled = !models.length;
      $("stSndNoModel").hidden = read || models.length > 0;
      $("stSndBtn").disabled = !read && !models.length;
      $("stSndModel").innerHTML = options(models.map((m) => m.id), (id) => models.find((m) => m.id === id).name, data().chosen[work]);
      fitModel();
    }

    function fitModel() {
      const model = $("stSndWork").value === "voice" ? null : card();
      $("stSndLyricsRow").hidden = !(model?.engine === "acestep");
      if (model) [$("stSndSeconds").max, $("stSndSeconds").value] = [model.max_seconds, model.seconds];
    }

    // ---------------------------------------------------------------- the sounds
    function renderList() {
      const box = $("stSndList");
      // Drawn again only when it changed: a sound that plays goes on playing.
      const key = JSON.stringify(data().sounds);
      if (box.dataset.key === key) return;
      box.dataset.key = key;
      box.innerHTML = data().sounds.map((s) => `<div class="row-card studio-sound"><div class="row-main">
          <div class="row-title" dir="auto">${esc(s.prompt || t("stT_mine"))}</div>
          <div class="row-sub" dir="auto">${esc([t(`stT_${kindOf(s)}`), s.model].filter(Boolean).join(" · "))}</div>
          <audio src="${esc(url(s.id))}" controls preload="none" aria-label="${esc(s.prompt || t("stT_mine"))}"></audio></div>
          <div class="row-actions"><span class="feed-tag" dir="ltr">${clock(s.length)}</span><button class="hud-btn sm" type="button" data-use="${esc(s.id)}">${esc(t("stSndUse"))}</button>
            <a class="hud-btn sm" href="${esc(url(s.id))}" download="jarvis-${esc(s.id)}.flac">${esc(t("stSave"))}</a>
            <button class="hud-btn sm danger" type="button" data-gone="${esc(s.id)}" aria-label="${esc(`${t("stDelete")}: ${s.prompt}`)}">✕</button></div></div>`).join("") || `<div class="muted">${esc(t("stSndNone"))}</div>`;
      box.querySelectorAll("[data-use]").forEach((b) => b.addEventListener("click", () => {
        const sound = find(b.dataset.use);
        const loud = { music: 0.5, effect: 0.8, voice: 1, mine: 0.7 }[kindOf(sound)];
        tracks.push({ sound: sound.id, at: 0, volume: loud, repeat: false, fade: kindOf(sound) !== "voice" });
        renderTracks();
      }));
      box.querySelectorAll("[data-gone]").forEach((b) => b.addEventListener("click", async () => {
        if (!await confirm({ title: t("stDelete"), body: t("stSndDeleteQ"), danger: true, confirmLabel: t("stDelete") })) return;
        doing(b, async () => { await api(url(b.dataset.gone), { method: "DELETE" }); await load(); });
      }));
    }

    // ---------------------------------------------------------------- the mix
    function renderMix() {
      const all = videos();
      $("stMixNone").hidden = all.length > 0;
      $("stMixForm").hidden = !all.length;
      const select = $("stMixVideo");
      const open = picked()?.video ? state.picture : "";
      const key = JSON.stringify([all.map((v) => v.id), open]);
      if (select.dataset.key !== key) {
        const before = select.value;
        select.dataset.key = key;
        select.innerHTML = options(all.map((v) => v.id), (id) => {
          const v = all.find((p) => p.id === id);
          return `${clock(v.video.length)} · ${(v.prompt || t("stFilm")).slice(0, 60)}`;
        }, open || before);
      }
      tracks = tracks.filter((track) => find(track.sound));
      renderTracks();
    }

    function renderTracks() {
      const box = $("stMixTracks");
      box.innerHTML = tracks.map((track, i) => {
        const sound = find(track.sound);
        return `<fieldset class="studio-track" data-track="${i}"><legend dir="auto">${esc(`${t(`stT_${kindOf(sound)}`)} · ${sound.prompt.slice(0, 60)}`)}</legend>
          <label>${esc(t("stMixAt"))}<input class="hud-input" type="number" name="at" min="0" step="0.1" value="${track.at}" required></label>
          <label>${esc(t("stMixVolume"))}<input type="range" name="volume" min="0" max="2" step="0.05" value="${track.volume}"></label>
          <label class="checkbox-field"><input type="checkbox" name="repeat" ${track.repeat ? "checked" : ""}> ${esc(t("stMixRepeat"))}</label>
          <label class="checkbox-field"><input type="checkbox" name="fade" ${track.fade ? "checked" : ""}> ${esc(t("stMixFade"))}</label>
          <button class="hud-btn sm danger" type="button">${esc(t("stMixDrop"))}</button></fieldset>`;
      }).join("");
      box.querySelectorAll("[data-track]").forEach((row) => {
        const i = Number(row.dataset.track);
        row.addEventListener("input", (e) => { tracks[i][e.target.name] = e.target.type === "checkbox" ? e.target.checked : Number(e.target.value); });
        row.querySelector("button").addEventListener("click", () => { tracks.splice(i, 1); renderTracks(); });
      });
      $("stMixBtn").disabled = !tracks.length;
    }

    // ---------------------------------------------------------------- the models
    function renderModels() {
      const choice = (work, label) => `<label class="field">${esc(t(label))}<select class="hud-select" data-work="${work}">${options(ready(work).map((m) => m.id), (id) => data().models.find((m) => m.id === id).name, data().chosen[work])}</select></label>`;
      const box = $("stSndCards");
      box.innerHTML = `<p class="row-sub desk-hint" dir="auto">${esc(tr("stModelsHint", { p: state.data.folder }))}</p>
        <div class="studio-fields">${choice("music", "stMusics")}${choice("effect", "stEffects")}</div><div class="list-stack desk-gap"></div>`;
      modelRows(box, data().models, "/api/studio/sound-models", cardForm);
    }

    function cardForm(model) {
      const form = $("stSndCardForm");
      const c = model || { id: "", name: "", engine: "acestep", makes: ["music"], files: {}, steps: 8, seconds: 30, min_seconds: 10, max_seconds: 240, memory_gb: 4 };
      const files = [...new Set([...state.data.files, ...Object.values(c.files)])];
      const partsOf = (program) => data().parts[program].map((p) => `<label class="field">${esc(t(`stA_${p}`))}<select class="hud-select" data-part="${p}" dir="ltr" required><option value=""></option>${options(files, String, c.files[p])}</select></label>`).join("");
      const makes = (work, label) => `<label class="checkbox-field"><input type="checkbox" name="${work}" ${c.makes.includes(work) ? "checked" : ""}> ${esc(t(label))}</label>`;
      form.innerHTML = `
        <label class="field">${esc(t("stName"))}<input class="hud-input" name="name" dir="auto" required maxlength="60" value="${esc(c.name)}"></label>
        <label class="field">${esc(t("stSndProgram"))}<select class="hud-select" name="engine" dir="ltr">${options(Object.keys(data().parts), (p) => ({ acestep: "acestep.cpp (ACE-Step)", sa3: "sa3.cpp (Stable Audio 3)" })[p] || p, c.engine)}</select></label>
        ${makes("music", "stMusics")}${makes("effect", "stEffects")}
        <div class="stack-form" data-parts>${partsOf(c.engine)}</div>
        <div class="studio-fields">${number("steps", "stSteps", c.steps, 1, 200, 1)}${number("min_seconds", "stSndMin", c.min_seconds, 0.5, 600, 0.5)}${number("seconds", "stSndUsual", c.seconds, 0.5, 600, 0.5)}
          ${number("max_seconds", "stSndMax", c.max_seconds, 0.5, 600, 0.5)}${number("memory_gb", "stMemory", c.memory_gb, 0.5, 512, 0.5)}</div>
        <div class="form-row-end"><button class="hud-btn" type="button" data-close>${esc(t("stClose"))}</button><button class="hud-btn primary" type="submit">${esc(t("stKeep"))}</button></div>`;
      form.classList.remove("hidden");
      form.elements.name.focus();
      form.elements.engine.addEventListener("change", (e) => { form.querySelector("[data-parts]").innerHTML = partsOf(e.target.value); });
      form.querySelector("[data-close]").addEventListener("click", () => form.classList.add("hidden"));
      form.onsubmit = (e) => {
        e.preventDefault();
        const value = (name) => form.elements[name].value;
        doing(e.submitter, async () => {
          await post("/api/studio/sound-models", {
            id: c.id || page.idFrom(value("name")), name: value("name").trim(), engine: value("engine"), makes: ["music", "effect"].filter((w) => form.elements[w].checked),
            files: Object.fromEntries([...form.querySelectorAll("[data-part]")].map((s) => [s.dataset.part, s.value])),
            ...Object.fromEntries(["steps", "seconds", "min_seconds", "max_seconds", "memory_gb"].map((n) => [n, Number(value(n))])),
          });
          form.classList.add("hidden");
          page.toast(t("stKept"));
          await load();
        });
      };
    }

    function render() {
      const missing = data().missing;
      $("stSndMissing").hidden = !missing;
      $("stSndMissing").textContent = missing ? tr("stSndNoProgram", { p: missing }) : "";
      const key = JSON.stringify([data().models, data().chosen]);
      if ($("stSndForm").dataset.key !== key) {
        $("stSndForm").dataset.key = key;
        fitWork();
        renderModels();
      }
      renderList();
      renderMix();
    }

    return { html, listHtml, modelsHtml, wire, render };
  };
})();
