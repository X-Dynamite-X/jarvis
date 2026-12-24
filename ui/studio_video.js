/* JARVIS — the studio's videos: a clip drawn by a video model, and a film joined from
 * pictures and clips. studio.js owns the page and its data; this is its Video tab. */
(function () {
  "use strict";

  window.JarvisI18n?.add({
    stTabPictures: ["الصور", "Pictures"],
    stTabVideo: ["الفيديو", "Video"],
    stFilm: ["فيلم من صورك", "A film from your pictures"],
    stFilmHead: ["فيلم من صورك ومقاطعك", "FILM FROM YOUR PICTURES AND CLIPS"],
    stFilmHint: ["سريع ولا يحتاج إلى نموذج. اضغط + على الصور بالترتيب الذي تريده. صورة واحدة تكفي لتحريكها.", "Quick, and needs no model. Press + on the pictures in the order you want. One picture is enough to animate it."],
    stFilmEmpty: ["لم تختر شيئًا بعد.", "Nothing chosen yet."],
    stFilmAdd: ["أضف إلى الفيلم", "Add to the film"],
    stFilmDrop: ["أزل من الفيلم", "Take out of the film"],
    stFilmTitle: ["اسم الفيلم (اختياري)", "The film's name (optional)"],
    stFilmSeconds: ["ثواني كل صورة", "Seconds for each picture"],
    stMovement: ["حركة الكاميرا", "Camera movement"],
    stM_mixed: ["منوّعة", "Mixed"],
    stM_in: ["تقترب", "Moves in"],
    stM_out: ["تبتعد", "Moves out"],
    stM_left: ["إلى اليسار", "To the left"],
    stM_right: ["إلى اليمين", "To the right"],
    stM_still: ["ثابتة", "Still"],
    stFade: ["انتقال ناعم بين الأجزاء", "Soft changes between the parts"],
    stSound: ["الصوت أو الموسيقى (اختياري)", "Sound or music (optional)"],
    stShapeFirst: ["كأول صورة", "As the first picture"],
    stFilmMake: ["اصنع الفيلم", "Make the film"],
    stFilmLength: ["مدة الفيلم نحو {s} ثانية", "The film plays for about {s} seconds"],
    stSoundLarge: ["ملف الصوت أكبر من 30 MB", "The sound file is larger than 30 MB"],
    stClipHead: ["مقطع يولّده نموذج", "CLIP DRAWN BY A MODEL"],
    stClipPrompt: ["صِف المشهد وما يتحرك فيه…", "Describe the scene and what moves in it…"],
    stClipLength: ["المدة بالثواني", "Length in seconds"],
    stClipFrom: ["ابدأ بالصورة المفتوحة", "Begin with the open picture"],
    stClipMake: ["ولّد المقطع", "Make the clip"],
    stClipNone: ["لا يوجد نموذج فيديو جاهز. أضف واحدًا من قسم النماذج.", "No video model is ready. Add one under Models."],
    stClipAsk: ["يستغرق هذا المقطع نحو {m} دقيقة، ولا تُرسم صور أثناءه.", "This clip takes about {m} minutes, and no picture is drawn meanwhile."],
    stClipAskNew: ["لم يُولَّد مقطع بهذا النموذج من قبل. قد يستغرق نصف ساعة أو أكثر، ولا تُرسم صور أثناءه.", "No clip was made with this model yet. It can take half an hour or more, and no picture is drawn meanwhile."],
    stClipGo: ["ابدأ", "Start"],
  });

  const SOUND_LIMIT = 30 * 1024 * 1024;

  /** `page` is what studio.js lends: its helpers and its state. */
  window.JarvisStudioVideo = function (page) {
    const { $, t, tr, esc, toast, confirm, post, doing, options, panel, modelsFor, picked, sizesOf, url, load, state } = page;
    /** The film's parts: picture ids, in order. */
    let parts = [];
    let sound = null;

    const find = (id) => state.data.pictures.find((p) => p.id === id);
    const clipCard = () => state.data.models.find((m) => m.id === $("stClipModel")?.value);

    function html() {
      const { styles, shapes, movements } = state.data;
      const shape = (id, first = "") => `<label class="field">${esc(t("stShape"))}<select class="hud-select" id="${id}">${first}${options(shapes, (s) => t(`stH_${s}`), first ? "" : "wide")}</select></label>`;
      return panel("stFilmHead", "", `<form class="stack-form" id="stFilmForm">
          <p class="row-sub">${esc(t("stFilmHint"))}</p>
          <div class="studio-parts" id="stFilmParts"></div>
          <div class="studio-fields">
            <label class="field">${esc(t("stFilmSeconds"))}<input class="hud-input" id="stFilmSeconds" type="number" min="1" max="30" step="0.5" value="4" required></label>
            <label class="field">${esc(t("stMovement"))}<select class="hud-select" id="stFilmMovement">${options(movements, (m) => t(`stM_${m}`))}</select></label>
            ${shape("stFilmShape", `<option value="">${esc(t("stShapeFirst"))}</option>`)}
            <label class="field">${esc(t("stSize"))}<select class="hud-select" id="stFilmSize">${options([854, 1280, 1920], String, 1280)}</select></label>
          </div>
          <label class="checkbox-field"><input type="checkbox" id="stFilmFade" checked> ${esc(t("stFade"))}</label>
          <label class="field">${esc(t("stSound"))}<input class="hud-input" type="file" id="stFilmSound" accept="audio/*"></label>
          <input class="hud-input" id="stFilmTitle" dir="auto" maxlength="200" placeholder="${esc(t("stFilmTitle"))}" aria-label="${esc(t("stFilmTitle"))}">
          <div class="form-row-end"><span class="row-sub" id="stFilmLength"></span><button class="hud-btn primary" type="submit" id="stFilmBtn">${esc(t("stFilmMake"))}</button></div></form>`)
        + panel("stClipHead", "", `<p class="row-sub" id="stClipNone">${esc(t("stClipNone"))}</p><form class="stack-form" id="stClipForm">
          <textarea class="hud-input" id="stClipPrompt" rows="3" dir="auto" required maxlength="4000" placeholder="${esc(t("stClipPrompt"))}" aria-label="${esc(t("stClipPrompt"))}"></textarea>
          <label class="checkbox-field" id="stClipFromRow"><input type="checkbox" id="stClipFrom"> ${esc(t("stClipFrom"))}</label>
          <div class="studio-fields">
            <label class="field">${esc(t("stModel"))}<select class="hud-select" id="stClipModel"></select></label>
            <label class="field">${esc(t("stClipLength"))}<input class="hud-input" id="stClipSeconds" type="number" step="0.1" required></label>
            <label class="field">${esc(t("stStyle"))}<select class="hud-select" id="stClipStyle"><option value="">${esc(t("stFree"))}</option>${options(styles, (s) => t(`stS_${s}`))}</select></label>
            ${shape("stClipShape")}
            <label class="field">${esc(t("stSize"))}<select class="hud-select" id="stClipSize"></select></label>
          </div>
          <div class="form-row-end"><button class="hud-btn primary" type="submit">${esc(t("stClipMake"))}</button></div></form>`);
    }

    function wire() {
      sound = null;
      for (const id of ["stFilmSeconds", "stFilmFade"]) $(id).addEventListener("input", renderLength);
      $("stFilmSound").addEventListener("change", (e) => {
        sound = e.target.files[0] || null;
        if (sound && sound.size > SOUND_LIMIT) {
          toast(t("stSoundLarge"), "err");
          e.target.value = "";
          sound = null;
        }
      });
      $("stFilmForm").addEventListener("submit", (e) => {
        e.preventDefault();
        doing(e.submitter, async () => {
          await post("/api/studio/film", {
            parts, title: $("stFilmTitle").value.trim(), seconds: Number($("stFilmSeconds").value), movement: $("stFilmMovement").value,
            fade: $("stFilmFade").checked, shape: $("stFilmShape").value, size: Number($("stFilmSize").value), sound: sound ? await read(sound) : "",
          });
          parts = [];
          await load();
        });
      });
      $("stClipModel").addEventListener("change", fitClip);
      $("stClipForm").addEventListener("submit", (e) => {
        e.preventDefault();
        doing(e.submitter, makeClip);
      });
    }

    async function makeClip() {
      const order = {
        video: true, prompt: $("stClipPrompt").value.trim(), model: $("stClipModel").value, seconds: Number($("stClipSeconds").value),
        style: $("stClipStyle").value, shape: $("stClipShape").value, size: Number($("stClipSize").value) || null,
        picture: !$("stClipFromRow").hidden && $("stClipFrom").checked ? state.picture : "",
      };
      const { seconds } = await post("/api/studio/estimate", order);
      const body = seconds ? tr("stClipAsk", { m: Math.ceil(seconds / 60) }) : t("stClipAskNew");
      if (!await confirm({ title: t("stClipMake"), body, confirmLabel: t("stClipGo") })) return;
      await post("/api/studio/make", order);
      await load();
    }

    const read = (file) => new Promise((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(reader.result);
      reader.onerror = () => reject(reader.error);
      reader.readAsDataURL(file);
    });

    // ---------------------------------------------------------------- the film
    function toggle(id) {
      parts = parts.includes(id) ? parts.filter((p) => p !== id) : [...parts, id];
      render();
    }

    function renderLength() {
      const each = Number($("stFilmSeconds").value) || 0;
      const lengths = parts.map((id) => find(id).video?.length || each);
      const shared = $("stFilmFade").checked && parts.length > 1 ? Math.min(0.6, Math.min(...lengths) / 3) * (parts.length - 1) : 0;
      $("stFilmLength").textContent = parts.length ? tr("stFilmLength", { s: Math.round(lengths.reduce((a, b) => a + b, 0) - shared) }) : "";
      $("stFilmBtn").disabled = !parts.length;
    }

    function renderParts() {
      const box = $("stFilmParts");
      box.innerHTML = parts.map((id, i) => `<button class="studio-part" type="button" data-drop="${esc(id)}" title="${esc(t("stFilmDrop"))}" aria-label="${esc(`${t("stFilmDrop")} ${i + 1}`)}">
        <img src="${esc(url(id))}" alt=""><span>${i + 1}</span></button>`).join("") || `<span class="muted">${esc(t("stFilmEmpty"))}</span>`;
      box.querySelectorAll("[data-drop]").forEach((b) => b.addEventListener("click", () => toggle(b.dataset.drop)));
      renderLength();
    }

    /** The + on each picture of the gallery, while this tab is open. */
    function renderAdders() {
      document.querySelectorAll("#stPictures [data-add]").forEach((b) => {
        const at = parts.indexOf(b.dataset.add);
        b.hidden = state.tab !== "video";
        b.textContent = at < 0 ? "+" : String(at + 1);
        b.setAttribute("aria-pressed", String(at >= 0));
        b.setAttribute("aria-label", t(at < 0 ? "stFilmAdd" : "stFilmDrop"));
        b.onclick = () => toggle(b.dataset.add);
      });
    }

    // ---------------------------------------------------------------- the clip
    function fitClip() {
      const card = clipCard();
      if (!card) return;
      const { fps, frames, max_frames: most } = card.video;
      const input = $("stClipSeconds");
      const seconds = (n) => (Math.floor((n / fps) * 10) / 10).toFixed(1);
      [input.min, input.max, input.value] = [Math.ceil((5 / fps) * 10) / 10, seconds(most), seconds(frames)];
      sizesOf(card, $("stClipSize"));
      fitFrom();
    }

    function fitFrom() {
      const open = picked();
      $("stClipFromRow").hidden = !(clipCard()?.video.from_picture && open && !open.video);
    }

    function renderClip() {
      const ready = modelsFor("video");
      $("stClipNone").hidden = ready.length > 0;
      $("stClipForm").hidden = !ready.length;
      const select = $("stClipModel");
      const key = JSON.stringify([ready, state.data.chosen.video]);
      if (select.dataset.key !== key) {
        select.dataset.key = key;
        select.innerHTML = options(ready.map((m) => m.id), (id) => ready.find((m) => m.id === id).name, state.data.chosen.video);
        fitClip();
      }
      fitFrom();
    }

    function render() {
      parts = parts.filter(find);
      renderParts();
      renderAdders();
      renderClip();
    }

    return { html, wire, render };
  };
})();
