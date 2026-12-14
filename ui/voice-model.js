/* JARVIS Command Center — Voice Settings, Live Mic HUD & Model/AI Controller
 * Zero-dependency, lightweight module exposing window.JarvisVoiceModel.
 */
(function () {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const t = (key, fallback) => {
    if (window.JarvisI18n && typeof window.JarvisI18n.t === "function") {
      const val = window.JarvisI18n.t(key);
      if (val && val !== key) return val;
    }
    return fallback !== undefined ? fallback : key;
  };
  const isAr = () => Boolean(window.JarvisI18n && window.JarvisI18n.lang === "ar");

  function esc(str) {
    return String(str == null ? "" : str)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  /* ==================== INTERNAL STATE ==================== */
  const ctx = {
    api: null,
    toast: null,
    onModelChange: null,
    onPermissionsChange: null,
    onProfileChange: null,
    onVoiceStateChange: null,
  };

  const vmState = {
    initialized: false,
    profileData: null,
    devices: [],
    creditsData: null,
    modelsData: null,
    aiSettings: null,
    currentModel: "",
    modelSwitching: false,
    sysState: "idle",
    voiceActive: false,
    voiceBooting: false,
    prevMicLive: false,
    prevVoiceActive: false,
    audioCtx: null,
  };

  async function defaultApi(path, opts = {}) {
    const token = (document.querySelector('meta[name="jarvis-token"]')?.content || "").trim();
    const headers = Object.assign({ "Content-Type": "application/json" }, opts.headers || {});
    if (token && token !== "__JARVIS_TOKEN__") {
      headers.Authorization = `Bearer ${token}`;
    }
    const res = await fetch(path, Object.assign({}, opts, { headers }));
    const data = await res.json().catch(() => ({}));
    if (!res.ok) {
      throw new Error(data.detail || `HTTP ${res.status}`);
    }
    return data;
  }

  function api(path, opts) {
    return (ctx.api || defaultApi)(path, opts);
  }

  function toast(msg, kind) {
    if (!msg) return;
    if (typeof ctx.toast === "function") {
      ctx.toast(msg, kind);
      return;
    }
    const stack = $("toastStack");
    if (!stack) return;
    const el = document.createElement("div");
    el.className = "toast" + (kind ? ` toast-${kind}` : "");
    el.textContent = String(msg);
    stack.appendChild(el);
    setTimeout(() => el.remove(), 3400);
  }

  /* ==================== SUBTLE AUDIO CUE ==================== */
  function playMicCue(active) {
    try {
      const AudioCtor = window.AudioContext || window.webkitAudioContext;
      if (!AudioCtor) return;
      if (!vmState.audioCtx) {
        vmState.audioCtx = new AudioCtor();
      }
      const ac = vmState.audioCtx;
      if (ac.state === "suspended") {
        ac.resume().catch(() => {});
      }
      if (ac.state !== "running") return;

      const now = ac.currentTime;
      const osc = ac.createOscillator();
      const gain = ac.createGain();
      osc.type = "sine";
      if (active) {
        osc.frequency.setValueAtTime(587.33, now); // D5
        osc.frequency.exponentialRampToValueAtTime(880, now + 0.08); // A5
      } else {
        osc.frequency.setValueAtTime(659.25, now); // E5
        osc.frequency.exponentialRampToValueAtTime(440, now + 0.08); // A4
      }
      gain.gain.setValueAtTime(0.001, now);
      gain.gain.exponentialRampToValueAtTime(0.045, now + 0.015);
      gain.gain.exponentialRampToValueAtTime(0.0001, now + 0.11);

      osc.connect(gain);
      gain.connect(ac.destination);
      osc.start(now);
      osc.stop(now + 0.12);
    } catch {
      /* AudioContext may be unavailable or blocked by autoplay policy */
    }
  }

  /* ==================== LIVE MICROPHONE HUD INDICATOR ==================== */
  function updateMicState(sysState, voiceActive, voiceBooting) {
    const norm = String(sysState || vmState.sysState || "idle").toLowerCase();
    const active = voiceActive !== undefined ? Boolean(voiceActive) : vmState.voiceActive;
    const booting = voiceBooting !== undefined ? Boolean(voiceBooting) : vmState.voiceBooting;

    vmState.sysState = norm;
    vmState.voiceActive = active;
    vmState.voiceBooting = booting;

    const isListening = norm === "listening";
    const isSpeaking = norm === "speaking";
    const isThinking = norm === "thinking";
    const micLive = isListening || active;
    const showBanner = isListening || active || booting || isSpeaking;

    const banner = $("micActiveBanner");
    const dot = $("micBannerDot");
    const textEl = $("micBannerText");
    const subEl = $("micBannerSub");
    const stopBtn = $("micBannerStopBtn");

    if (banner) {
      banner.classList.toggle("hidden", !showBanner);
      banner.classList.toggle("is-listening", isListening);
      banner.classList.toggle("is-active", active && !isListening && !isSpeaking);
      banner.classList.toggle("is-booting", booting && !active && !isListening);
      banner.classList.toggle("is-speaking", isSpeaking);
      banner.classList.toggle("is-thinking", isThinking && active);
      banner.setAttribute("aria-hidden", showBanner ? "false" : "true");
    }

    if (dot) {
      dot.className =
        "mic-banner-dot " +
        (isListening
          ? "pulse-live"
          : isSpeaking
            ? "pulse-speaking"
            : booting
              ? "pulse-booting"
              : "pulse-active");
    }

    if (textEl) {
      if (isListening) {
        textEl.textContent = t("micLiveListening", "MIC LIVE — Listening...");
      } else if (booting && !active) {
        textEl.textContent = t("micStarting", "MIC STARTING — Initializing...");
      } else if (isSpeaking) {
        textEl.textContent = t("micSpeaking", "JARVIS SPEAKING — Audio Active");
      } else if (isThinking && active) {
        textEl.textContent = t("micThinking", "MIC ACTIVE — Processing...");
      } else if (active) {
        textEl.textContent = t("micHandsFree", "MIC ACTIVE — Hands-Free Listening");
      } else {
        textEl.textContent = t("voiceStandby", "Standby");
      }
    }

    if (subEl) {
      if (isListening) {
        subEl.textContent = t("micSpeakNow", "Speak now — microphone is capturing audio");
      } else if (isSpeaking) {
        subEl.textContent = t("micClickInterrupt", "Click Stop to interrupt speech");
      } else if (active) {
        subEl.textContent = t("micHandsFreeSub", "Hands-free loop active");
      } else if (booting) {
        subEl.textContent = t("micBootingSub", "Warming up microphone & speech models");
      } else {
        subEl.textContent = "";
      }
    }

    if (stopBtn) {
      stopBtn.textContent = isSpeaking
        ? t("interruptBtn", "Interrupt")
        : active
          ? t("stopMicBtn", "Stop Mic")
          : t("stopBtn", "Stop");
    }

    // Sync voice buttons & indicators across the HUD
    const orbBtn = $("voiceOrbBtn");
    if (orbBtn) {
      orbBtn.classList.toggle("is-listening", isListening);
      orbBtn.classList.toggle("is-active", active);
      orbBtn.classList.toggle("is-speaking", isSpeaking);
      orbBtn.setAttribute("aria-pressed", micLive ? "true" : "false");
    }

    const talkMicBtn = $("talkMicBtn");
    if (talkMicBtn) {
      talkMicBtn.classList.toggle("is-listening", isListening);
      talkMicBtn.classList.toggle("is-active", active);
      talkMicBtn.setAttribute("aria-pressed", micLive ? "true" : "false");
    }

    const loopBtn = $("toggleVoiceLoopBtn");
    if (loopBtn) {
      loopBtn.disabled = booting && !active;
      loopBtn.classList.toggle("active", active);
      loopBtn.textContent = booting && !active
        ? t("micStartingShort", "Starting...")
        : active
          ? t("stopVoiceLoop", "Stop Voice Loop")
          : t("startVoiceLoop", "Start Voice Loop");
    }

    const loopStatus = $("voiceLoopStatus");
    if (loopStatus) {
      loopStatus.textContent = isListening
        ? t("voiceListening", "Listening...")
        : booting && !active
          ? t("micStartingShort", "Starting...")
          : active
            ? t("active", "Active")
            : t("standby", "Standby");
    }

    // Audio & toast notifications strictly on state transitions
    if (micLive && !vmState.prevMicLive) {
      playMicCue(true);
      toast(
        isListening
          ? t("micLiveListening", "MIC LIVE — Listening...")
          : t("micHandsFree", "MIC ACTIVE — Hands-Free Listening"),
        "info"
      );
    } else if (!micLive && vmState.prevMicLive) {
      playMicCue(false);
      if (vmState.prevVoiceActive && !active) {
        toast(t("micStopped", "Microphone stopped"), "info");
      }
    }

    vmState.prevMicLive = micLive;
    vmState.prevVoiceActive = active;
  }

  /* ==================== VOICE SETTINGS CONTROLLER ==================== */
  const LOCKABLE_VOICE_IDS = [
    "profAssistantName",
    "profDialectAr",
    "profVoiceAr",
    "profDialectEn",
    "profVoiceEn",
    "profPersona",
    "profTtsEngine",
    "profVoiceFx",
    "audarCloneVoice",
    "audarCloneFile",
    "audarCloneTranscript",
    "audarCloneBtn",
  ];

  function applyVoiceLockState(mode) {
    const locked = mode === "jarvis";
    const fieldset = $("profCustomFieldset");
    if (fieldset) {
      fieldset.disabled = locked;
      fieldset.classList.toggle("is-locked", locked);
    }
    LOCKABLE_VOICE_IDS.forEach((id) => {
      const el = $(id);
      if (!el) return;
      el.disabled = locked;
      const field = el.closest(".field, .form-group, .audar-clone-row");
      if (field) field.classList.toggle("is-locked", locked);
    });
    const notice = $("profLockNotice");
    if (notice) {
      notice.classList.toggle("hidden", !locked);
    }
    const modeSelect = $("profVoiceMode");
    if (modeSelect && modeSelect.value !== mode) {
      modeSelect.value = mode;
    }
  }

  function getDialectsByLang(lang) {
    const all = (vmState.profileData && vmState.profileData.dialects) || [];
    return all.filter((d) => d.language === lang);
  }

  /** The Fish Audio model choice only matters with that engine. */
  function syncFishTier() {
    $("profFishTierField")?.classList.toggle("hidden", activeTtsEngine() !== "fish");
  }

  function isGeminiEngine(engine) {
    return engine === "gemini" || engine === "gemini_live";
  }

  function activeTtsEngine() {
    return (
      ($("profTtsEngine") && $("profTtsEngine").value) ||
      (vmState.profileData && vmState.profileData.effective && vmState.profileData.effective.tts_engine) ||
      "gemini_live"
    );
  }

  function genderLabel(gender) {
    if (!isAr()) return gender || "";
    if (gender === "female") return "أنثى";
    if (gender === "male") return "ذكر";
    return gender || "";
  }

  function formatVoiceOptionLabel(v, engine) {
    const trait = isAr() ? (v.style_ar || v.style_en || "") : (v.style_en || v.style_ar || "");
    if (isGeminiEngine(engine)) {
      const voiceName = v.gemini_voice || v.label || v.id;
      return trait ? `${voiceName} — ${trait}` : voiceName;
    }
    if (engine === "edge") {
      const edgeName = v.edge_voice || v.label || v.id;
      return trait ? `${edgeName} — ${trait}` : edgeName;
    }
    const g = genderLabel(v.gender);
    if (engine === "elevenlabs") {
      const tag = v.elevenlabs_custom
        ? isAr()
          ? "صوت مخصّص"
          : "Custom"
        : isAr()
          ? "متعدد اللغات"
          : "Multilingual";
      const parts = [g, "11Labs"].filter(Boolean);
      return `${v.id} — ${tag} (${parts.join(" · ")})`;
    }
    if (engine === "fish") {
      const parts = [g, "Fish Audio"].filter(Boolean);
      return `${v.id} (${parts.join(" · ")})`;
    }
    if (engine === "piper") {
      const pModel = v.piper_model || (isAr() ? "موديل غير مضبوط" : "model not set");
      const parts = [g, "Piper"].filter(Boolean);
      return `${v.id} — ${pModel} (${parts.join(" · ")})`;
    }
    return g ? `${v.id} (${g})` : v.id;
  }

  function filterVoicesForEngine(voices, engine) {
    let list;
    if (isGeminiEngine(engine)) {
      list = voices.filter((v) => v.source === "gemini");
    } else if (engine === "edge") {
      list = voices.filter((v) => v.source === "edge");
    } else if (engine === "elevenlabs" || engine === "fish" || engine === "piper") {
      list = voices.filter((v) => !v.source);
    } else {
      list = voices;
    }
    return list.length ? list : voices;
  }

  function populateVoicesForDialect(lang, dialectId, preferredVoiceId) {
    const voiceSel = $(lang === "ar" ? "profVoiceAr" : "profVoiceEn");
    if (!voiceSel) return;
    const dialects = getDialectsByLang(lang);
    const dialect = dialects.find((d) => d.id === dialectId) || dialects[0];
    const allVoices = (dialect && dialect.voices) || [];
    const engine = activeTtsEngine();
    const filtered = filterVoicesForEngine(allVoices, engine);
    const keepCurrent = preferredVoiceId || voiceSel.value || "";

    const females = filtered.filter((v) => v.gender === "female");
    const males = filtered.filter((v) => v.gender === "male");
    const others = filtered.filter((v) => v.gender !== "female" && v.gender !== "male");
    const renderOpts = (list) =>
      list.map((v) => `<option value="${esc(v.id)}">${esc(formatVoiceOptionLabel(v, engine))}</option>`).join("");

    const groups = [];
    if (females.length) {
      const label = isAr()
        ? `أصوات نسائية (${females.length})`
        : `Female Voices (${females.length})`;
      groups.push(`<optgroup label="${esc(label)}">${renderOpts(females)}</optgroup>`);
    }
    if (males.length) {
      const label = isAr()
        ? `أصوات رجالية (${males.length})`
        : `Male Voices (${males.length})`;
      groups.push(`<optgroup label="${esc(label)}">${renderOpts(males)}</optgroup>`);
    }
    if (others.length) {
      groups.push(renderOpts(others));
    }
    voiceSel.innerHTML = groups.join("");

    if (keepCurrent && filtered.some((v) => v.id === keepCurrent)) {
      voiceSel.value = keepCurrent;
      return;
    }
    const orig = keepCurrent ? allVoices.find((v) => v.id === keepCurrent) : null;
    if (orig) {
      const mapped =
        (isGeminiEngine(engine) && filtered.find((v) => v.gemini_voice === orig.gemini_voice)) ||
        (engine === "edge" && filtered.find((v) => v.edge_voice === orig.edge_voice)) ||
        filtered.find((v) => v.gender === orig.gender);
      if (mapped) {
        voiceSel.value = mapped.id;
        return;
      }
    }
    if (filtered.length) {
      voiceSel.value = filtered[0].id;
    }
  }

  function populateDialectAndVoiceSelects(eff) {
    ["ar", "en"].forEach((lang) => {
      const dialectSel = $(lang === "ar" ? "profDialectAr" : "profDialectEn");
      if (!dialectSel) return;
      const dialects = getDialectsByLang(lang);
      dialectSel.innerHTML = dialects
        .map((d) => {
          const lbl =
            lang === "ar" && d.label_native
              ? `${d.label_native} (${d.label})`
              : d.label || d.id;
          return `<option value="${esc(d.id)}">${esc(lbl)}</option>`;
        })
        .join("");
      const selectedDialect = eff[`dialect_${lang}`] || (dialects[0] && dialects[0].id) || "";
      if (selectedDialect) dialectSel.value = selectedDialect;
      populateVoicesForDialect(lang, dialectSel.value, eff[`voice_${lang}`] || "");
    });
  }

  function selectedVoiceIsFemale() {
    const dialects = vmState.profileData?.dialects || [];
    return ["ar", "en"].every((lang) => {
      const voiceId = $(lang === "ar" ? "profVoiceAr" : "profVoiceEn")?.value;
      if (!voiceId) return true;
      return dialects.some((dialect) =>
        (dialect.voices || []).some((voice) => voice.id === voiceId && voice.gender === "female")
      );
    });
  }

  function refreshPersonaAvailability() {
    const personaSel = $("profPersona");
    if (!personaSel) return;
    const femaleVoices = selectedVoiceIsFemale();
    const restricted = (vmState.profileData?.personas || []).filter((p) => p.female_voice_only);
    restricted.forEach((persona) => {
      const option = Array.from(personaSel.options).find((item) => item.value === persona.id);
      if (!option) return;
      option.disabled = !femaleVoices;
      option.textContent = femaleVoices
        ? option.dataset.label || option.textContent
        : `${option.dataset.label || option.textContent} ${isAr() ? "(للأصوات النسائية فقط)" : "(female voices only)"}`;
    });
    if (!femaleVoices && restricted.some((persona) => persona.id === personaSel.value)) {
      personaSel.value = "";
    }
  }

  function renderAudarStatus(data) {
    const box = $("audarStatusBox");
    const audar = (data && data.audar) || null;
    if (box && audar) {
      const ready = Number(audar.ready_count || 0);
      const statusText = audar.installed
        ? `${t("audarReady", "Audar Ready")} · ${ready} ${t("voicesCount", "voices")}`
        : t("audarNotInstalled", "Audar local engine not installed");
      box.innerHTML = `
        <span class="status-pill ${audar.installed ? "ok" : "muted"}">${esc(statusText)}</span>
      `;
    }

    const cloneVoiceSel = $("audarCloneVoice");
    if (cloneVoiceSel && data && Array.isArray(data.dialects)) {
      const opts = [];
      data.dialects.forEach((d) => {
        (d.voices || []).forEach((v) => {
          if (v.source) return;
          const suffix = v.audar ? " ✓" : "";
          opts.push(
            `<option value="${esc(v.id)}">${esc(v.id)} — ${esc(d.label)}${suffix}</option>`
          );
        });
      });
      const prev = cloneVoiceSel.value;
      cloneVoiceSel.innerHTML = opts.join("");
      if (prev) cloneVoiceSel.value = prev;
    }
  }

  async function loadProfile() {
    try {
      const data = await api("/api/profile");
      vmState.profileData = data;
      const eff = data.effective || {};

      if ($("operatorName")) {
        $("operatorName").textContent = eff.user_name || t("operatorDefault", "Operator");
        if (eff.user_name) $("operatorName").removeAttribute("data-i18n");
      }
      if ($("profNameAr")) $("profNameAr").value = eff.user_name_ar || "";
      if ($("profNameEn")) $("profNameEn").value = eff.user_name_en || "";
      if ($("profUserGender")) $("profUserGender").value = eff.user_gender || "unset";
      if ($("profReplyLang")) $("profReplyLang").value = eff.reply_language || "auto";
      if ($("profSpeechLang")) $("profSpeechLang").value = eff.speech_language || "auto";
      if ($("profAssistantName")) $("profAssistantName").value = eff.assistant_name || "J.A.R.V.I.S.";

      const voiceMode = eff.voice_mode || (eff.voice_locked ? "jarvis" : "custom");
      if ($("profVoiceMode")) $("profVoiceMode").value = voiceMode;

      // Personas
      const personaSel = $("profPersona");
      if (personaSel && Array.isArray(data.personas)) {
        const autoLabel = t("personaAuto", "Auto");
        personaSel.innerHTML =
          `<option value="">${esc(autoLabel)}</option>` +
          data.personas
            .map((p) => {
              const lbl = isAr() && p.label_native ? p.label_native : p.label || p.id;
              return `<option value="${esc(p.id)}" data-label="${esc(lbl)}">${esc(lbl)}</option>`;
            })
            .join("");
        personaSel.value = eff.persona || "";
      }

      // TTS Engines (populate before dialects/voices so voice labels match the active engine)
      const engSel = $("profTtsEngine");
      if (engSel && Array.isArray(data.tts_engines)) {
        const geminiLiveOk = Boolean(
          (data.gemini_live && data.gemini_live.configured) ||
            (data.gemini_tts && data.gemini_tts.configured)
        );
        const geminiOk = Boolean(data.gemini_tts && data.gemini_tts.configured);
        const elevenOk = Boolean(data.elevenlabs_configured);
        const fishOk = Boolean(data.fish_configured);
        engSel.innerHTML = data.tts_engines
          .map((e) => {
            let label = e;
            if (e === "gemini_live") {
              label = isAr()
                ? geminiLiveOk
                  ? "Gemini Live (بشري · WebSocket ✓)"
                  : "Gemini Live (غير مضبوط)"
                : geminiLiveOk
                  ? "Gemini Live (Human · WebSocket ✓)"
                  : "Gemini Live (not configured)";
            } else if (e === "gemini") {
              label = isAr()
                ? geminiOk
                  ? "Gemini Neural (بشري + لهجات عربية ✓)"
                  : "Gemini Neural (غير مضبوط)"
                : geminiOk
                  ? "Gemini Neural (Human + Arabic Dialects ✓)"
                  : "Gemini Neural (not configured)";
            } else if (e === "elevenlabs") {
              label = isAr()
                ? elevenOk
                  ? "ElevenLabs (بشري ✓)"
                  : "ElevenLabs (غير مضبوط)"
                : elevenOk
                  ? "ElevenLabs (Human ✓)"
                  : "ElevenLabs (not configured)";
            } else if (e === "fish") {
              label = isAr()
                ? fishOk
                  ? "Fish Audio (بشري ✓)"
                  : "Fish Audio (غير مضبوط)"
                : fishOk
                  ? "Fish Audio (Human ✓)"
                  : "Fish Audio (not configured)";
            } else if (e === "edge") {
              label = isAr() ? "Microsoft Edge (مجاني)" : "Microsoft Edge (Free)";
            } else if (e === "piper") {
              label = isAr() ? "Piper (محلي بدون إنترنت)" : "Piper (Offline)";
            }
            return `<option value="${esc(e)}">${esc(label)}</option>`;
          })
          .join("");
        if (eff.tts_engine) engSel.value = eff.tts_engine;
      }

      // Dialects & voices (dynamically filtered per language and engine)
      populateDialectAndVoiceSelects(eff);
      refreshPersonaAvailability();

      // Fish Audio: free or paid model, shown with that engine only
      if ($("profFishTier")) $("profFishTier").value = eff.fish_tier || "free";
      syncFishTier();

      // Voice FX
      const fxSel = $("profVoiceFx");
      if (fxSel && Array.isArray(data.voice_fx_modes)) {
        fxSel.innerHTML = data.voice_fx_modes
          .map((fx) => {
            const label =
              fx === "off"
                ? t("fxOff", "Off")
                : fx === "jarvis"
                  ? t("fxJarvis", "J.A.R.V.I.S.")
                  : fx;
            return `<option value="${esc(fx)}">${esc(label)}</option>`;
          })
          .join("");
        if (eff.voice_fx) fxSel.value = eff.voice_fx;
      }

      renderAudarStatus(data);
      applyVoiceLockState(voiceMode);

      if (typeof ctx.onProfileChange === "function") {
        ctx.onProfileChange(data);
      }
      return data;
    } catch (err) {
      toast(err.message, "error");
      return null;
    }
  }

  async function saveProfile() {
    const saveBtn = $("saveProfileBtn");
    if (saveBtn) {
      saveBtn.disabled = true;
      saveBtn.setAttribute("aria-busy", "true");
    }
    try {
      const mode = $("profVoiceMode")?.value || "custom";
      const payload = {
        voice_mode: mode,
      };
      if ($("profNameAr")) payload.user_name_ar = $("profNameAr").value.trim();
      if ($("profNameEn")) payload.user_name_en = $("profNameEn").value.trim();
      if ($("profUserGender")) payload.user_gender = $("profUserGender").value;
      if ($("profReplyLang")) payload.reply_language = $("profReplyLang").value;
      if ($("profSpeechLang")) payload.speech_language = $("profSpeechLang").value;

      // Never send custom voice fields when locked to jarvis -> prevents 409 Conflict!
      if (mode !== "jarvis") {
        if ($("profAssistantName")) {
          payload.assistant_name = $("profAssistantName").value.trim();
        }
        if ($("profDialectAr") && $("profDialectAr").value) {
          payload.dialect_ar = $("profDialectAr").value;
        }
        if ($("profVoiceAr") && $("profVoiceAr").value) {
          payload.voice_ar = $("profVoiceAr").value;
        }
        if ($("profDialectEn") && $("profDialectEn").value) {
          payload.dialect_en = $("profDialectEn").value;
        }
        if ($("profVoiceEn") && $("profVoiceEn").value) {
          payload.voice_en = $("profVoiceEn").value;
        }
        if ($("profPersona")) {
          payload.persona = $("profPersona").value;
        }
        if ($("profTtsEngine") && $("profTtsEngine").value) {
          payload.tts_engine = $("profTtsEngine").value;
        }
        if ($("profVoiceFx") && $("profVoiceFx").value) {
          payload.voice_fx = $("profVoiceFx").value;
        }
      }
      if ($("profFishTier")?.value) {
        payload.fish_tier = $("profFishTier").value;
      }

      // Persist audio device preferences locally
      if ($("profInputDevice")) {
        localStorage.setItem("jarvis_input_device", $("profInputDevice").value);
      }
      if ($("profOutputDevice")) {
        localStorage.setItem("jarvis_output_device", $("profOutputDevice").value);
      }

      await api("/api/profile", { method: "POST", body: JSON.stringify(payload) });
      await loadProfile();
      loadCredits(false);
      toast(t("profileSaved", "Voice & profile settings saved"), "ok");
    } catch (err) {
      toast(err.message, "error");
    } finally {
      if (saveBtn) {
        saveBtn.disabled = false;
        saveBtn.removeAttribute("aria-busy");
      }
    }
  }

  async function loadDevices() {
    const inSel = $("profInputDevice");
    const outSel = $("profOutputDevice");
    if (!inSel && !outSel) return [];
    try {
      const devices = await api("/api/voice/devices");
      vmState.devices = Array.isArray(devices) ? devices : [];
      const defaultOpt = `<option value="">${esc(t("systemDefaultDevice", "System Default"))}</option>`;

      if (inSel) {
        const inputs = vmState.devices.filter((d) => Number(d.inputs || 0) > 0);
        inSel.innerHTML =
          defaultOpt +
          inputs
            .map(
              (d) =>
                `<option value="${esc(d.index)}">[${esc(d.index)}] ${esc(d.name)} (${esc(d.inputs)}ch)</option>`
            )
            .join("");
        const savedIn = localStorage.getItem("jarvis_input_device") || "";
        if (savedIn && inputs.some((d) => String(d.index) === savedIn)) {
          inSel.value = savedIn;
        }
      }

      if (outSel) {
        const outputs = vmState.devices.filter((d) => Number(d.outputs || 0) > 0);
        outSel.innerHTML =
          defaultOpt +
          outputs
            .map(
              (d) =>
                `<option value="${esc(d.index)}">[${esc(d.index)}] ${esc(d.name)} (${esc(d.outputs)}ch)</option>`
            )
            .join("");
        const savedOut = localStorage.getItem("jarvis_output_device") || "";
        if (savedOut && outputs.some((d) => String(d.index) === savedOut)) {
          outSel.value = savedOut;
        }
      }
      return vmState.devices;
    } catch {
      if (inSel) {
        inSel.innerHTML = `<option value="">${esc(t("systemDefaultDevice", "System Default"))}</option>`;
      }
      if (outSel) {
        outSel.innerHTML = `<option value="">${esc(t("systemDefaultDevice", "System Default"))}</option>`;
      }
      return [];
    }
  }

  async function loadCredits(refresh = false) {
    const box = $("voiceCreditsBox");
    if (!box) return null;
    try {
      const qs = refresh ? "?refresh=true" : "";
      const data = await api(`/api/voice/credits${qs}`);
      vmState.creditsData = data;
      if (!data.in_use) {
        box.classList.add("hidden");
        box.innerHTML = "";
      } else if (data.ok) {
        box.classList.remove("hidden");
        const remaining =
          data.remaining != null
            ? Number(data.remaining).toLocaleString()
            : data.character_limit != null && data.character_count != null
              ? Number(data.character_limit - data.character_count).toLocaleString()
              : "—";
        const limit =
          data.character_limit != null ? Number(data.character_limit).toLocaleString() : "—";
        const tier = data.tier ? ` (${data.tier})` : "";
        box.innerHTML = `
          <span class="credits-badge ok">
            ElevenLabs${esc(tier)}: <strong>${esc(remaining)}</strong> / ${esc(limit)} ${esc(t("charsLeft", "chars left"))}
          </span>
        `;
      } else {
        box.classList.remove("hidden");
        box.innerHTML = `
          <span class="credits-badge warn">ElevenLabs: ${esc(data.error || "unavailable")}</span>
        `;
      }
      return data;
    } catch {
      return null;
    }
  }

  async function testVoice(language) {
    const lang = language === "en" ? "en" : "ar";
    const btn = $(lang === "en" ? "testVoiceEnBtn" : "testVoiceArBtn");
    const statusEl = $("voiceTestStatus");
    if (btn) {
      btn.disabled = true;
      btn.setAttribute("aria-busy", "true");
    }
    if (statusEl) {
      statusEl.textContent = t("testingVoice", "Testing voice...");
      statusEl.classList.remove("hidden");
    }
    try {
      const body = { language: lang };
      if ($("profTtsEngine")?.value) body.tts_engine = $("profTtsEngine").value;
      const dSel = $(lang === "en" ? "profDialectEn" : "profDialectAr");
      const vSel = $(lang === "en" ? "profVoiceEn" : "profVoiceAr");
      if (dSel?.value) body.dialect = dSel.value;
      if (vSel?.value) body.voice = vSel.value;
      if ($("profPersona")) body.persona = $("profPersona").value;
      const res = await api("/api/voice/test", {
        method: "POST",
        body: JSON.stringify(body),
      });
      const voiceShown = res.engine_voice ? `${res.voice || lang} (${res.engine_voice})` : res.voice || lang;
      const summary = `${res.engine || "tts"} · ${voiceShown}${res.voice_fx && res.voice_fx !== "off" ? ` · fx:${res.voice_fx}` : ""}`;
      if (statusEl) {
        statusEl.textContent = `${summary} — "${res.text || ""}"`;
      }
      toast(`${t("voiceTestOk", "Playing sample")}: ${summary}`, "ok");
      return res;
    } catch (err) {
      if (statusEl) statusEl.textContent = err.message;
      toast(err.message, "error");
      return null;
    } finally {
      if (btn) {
        btn.disabled = false;
        btn.removeAttribute("aria-busy");
      }
    }
  }

  async function bootstrapAudar() {
    const btn = $("audarBootstrapBtn");
    if (btn) {
      btn.disabled = true;
      btn.setAttribute("aria-busy", "true");
    }
    try {
      const dialect = $("profDialectAr")?.value || null;
      const body = dialect ? { dialect } : {};
      const res = await api("/api/voice/audar/bootstrap", {
        method: "POST",
        body: JSON.stringify(body),
      });
      if (res.profile) {
        vmState.profileData = res.profile;
        renderAudarStatus(res.profile);
      } else {
        await loadProfile();
      }
      toast(t("audarBootstrapped", "Audar dialect references prepared"), "ok");
    } catch (err) {
      toast(err.message, "error");
    } finally {
      if (btn) {
        btn.disabled = false;
        btn.removeAttribute("aria-busy");
      }
    }
  }

  async function cloneAudarVoice() {
    const fileInput = $("audarCloneFile");
    const voiceId = $("audarCloneVoice")?.value?.trim() || "";
    const transcript = $("audarCloneTranscript")?.value?.trim() || "";
    const btn = $("audarCloneBtn");

    if ($("profVoiceMode")?.value === "jarvis") {
      toast(t("voiceLockedMsg", "Switch to Custom mode to clone a voice"), "warn");
      return;
    }
    if (!voiceId) {
      toast(t("selectVoiceFirst", "Select a target voice ID first"), "warn");
      return;
    }
    const file = fileInput && fileInput.files && fileInput.files[0];
    if (!file) {
      toast(t("selectAudioFile", "Choose a WAV/audio clip first"), "warn");
      return;
    }
    if (btn) {
      btn.disabled = true;
      btn.setAttribute("aria-busy", "true");
    }
    try {
      const audioB64 = await new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(String(reader.result || ""));
        reader.onerror = () => reject(new Error("Failed to read audio file"));
        reader.readAsDataURL(file);
      });
      await api("/api/voice/audar/clone", {
        method: "POST",
        body: JSON.stringify({ voice_id: voiceId, audio_b64: audioB64, transcript }),
      });
      if (fileInput) fileInput.value = "";
      await loadProfile();
      toast(`${t("voiceCloned", "Voice cloned")}: ${voiceId}`, "ok");
    } catch (err) {
      toast(err.message, "error");
    } finally {
      if (btn) {
        btn.disabled = false;
        btn.removeAttribute("aria-busy");
      }
    }
  }

  async function toggleVoiceLoop() {
    const btn = $("toggleVoiceLoopBtn");
    if (btn) btn.disabled = true;
    try {
      if (vmState.voiceActive) {
        await api("/api/voice/stop", { method: "POST", body: "{}" });
        updateMicState("idle", false, false);
      } else {
        updateMicState(vmState.sysState, false, true);
        await api("/api/voice/start", { method: "POST", body: "{}" });
      }
    } catch (err) {
      updateMicState(vmState.sysState, vmState.voiceActive, false);
      toast(err.message, "error");
    } finally {
      if (btn) btn.disabled = false;
    }
  }

  async function triggerPtt() {
    try {
      if (vmState.sysState === "speaking") {
        await interruptSpeech();
        return;
      }
      if (vmState.voiceActive) {
        await interruptSpeech();
        return;
      }
      updateMicState("listening", vmState.voiceActive, false);
      await api("/api/voice/ptt", { method: "POST", body: "{}" });
    } catch (err) {
      updateMicState("idle", vmState.voiceActive, false);
      toast(err.message, "error");
    }
  }

  async function interruptSpeech() {
    try {
      await api("/api/voice/interrupt", { method: "POST", body: "{}" });
      toast(t("speechInterrupted", "Speech interrupted"), "info");
    } catch (err) {
      toast(err.message, "error");
    }
  }

  async function stopOrInterruptMic() {
    if (vmState.sysState === "speaking") {
      await interruptSpeech();
    } else if (vmState.voiceActive) {
      await toggleVoiceLoop();
    } else {
      await interruptSpeech();
      updateMicState("idle", false, false);
    }
  }

  /* ==================== MODEL & AI SETTINGS CONTROLLER ==================== */
  function getProviders() {
    return (vmState.modelsData && vmState.modelsData.providers) || [];
  }

  function getConfiguredModels() {
    const out = [];
    getProviders().forEach((p) => {
      if (!p.configured || p.error) return;
      (p.models || []).forEach((m) => {
        out.push({ provider: p.name, type: p.type || "api", model: m, ref: `${p.name}/${m}` });
      });
    });
    return out;
  }

  /**
   * Parse a full model ref (e.g. "cli/claude/opus", "cli/claude", "openai/gpt-4o", "claude/opus")
   * into { provider, baseModel, service, submodel }.
   */
  function parseModelRef(ref) {
    const clean = String(ref || "").trim();
    if (!clean || !clean.includes("/")) {
      return { provider: "", baseModel: clean, service: "", submodel: "" };
    }
    const parts = clean.split("/");
    const provName = parts[0];
    const prov = getProviders().find((p) => p.name === provName);
    if (prov && prov.type === "cli") {
      if (parts.length >= 3) {
        return {
          provider: provName,
          baseModel: `${provName}/${parts[1]}`,
          service: parts[1],
          submodel: parts.slice(2).join("/"),
        };
      }
      // 2-part CLI ref: either "cli/claude" (service) or "claude/opus" (standalone CLI provider)
      const second = parts[1];
      const hasServiceCatalog =
        (prov.catalog && prov.catalog[second]) || (prov.presets && prov.presets[second]);
      if (hasServiceCatalog) {
        return { provider: provName, baseModel: `${provName}/${second}`, service: second, submodel: "" };
      }
      const firstModel = (prov.models && prov.models[0]) || "default";
      const isBase = (prov.models || []).includes(second);
      return {
        provider: provName,
        baseModel: isBase ? `${provName}/${second}` : `${provName}/${firstModel}`,
        service: provName,
        submodel: isBase ? "" : second,
      };
    }
    return {
      provider: provName,
      baseModel: clean,
      service: parts.slice(1).join("/"),
      submodel: "",
    };
  }

  function getCliSubmodelEntries(baseModelRef) {
    const clean = String(baseModelRef || "").trim();
    if (!clean.includes("/")) return [];
    const [provName, service] = clean.split("/");
    const prov = getProviders().find((p) => p.name === provName);
    if (!prov || prov.type !== "cli") return [];

    // Prefer structured catalog (with label & tier)
    const catalogMap = prov.catalog || {};
    const catalogList = catalogMap[service] || catalogMap[prov.name] || null;
    if (Array.isArray(catalogList) && catalogList.length) {
      return catalogList.map((item) => ({
        id: item.id,
        label: item.label || item.id,
        tier: item.tier || "",
      }));
    }

    // Fallback to flat presets
    const presetsMap = prov.presets || {};
    const presetsList = presetsMap[service] || presetsMap[prov.name] || null;
    if (Array.isArray(presetsList) && presetsList.length) {
      return presetsList.map((id) => ({ id, label: id, tier: "" }));
    }
    return [];
  }

  function populateSubmodelSelect(selectEl, baseModelRef, currentSubmodel) {
    if (!selectEl) return;
    const entries = getCliSubmodelEntries(baseModelRef);
    if (!entries.length) {
      selectEl.classList.add("hidden");
      selectEl.innerHTML = "";
      return;
    }

    const tierLabels = {
      fast: "⚡ Fast",
      balanced: "⚖ Balanced",
      powerful: "★ Powerful",
      max: "◆ Max",
      default: "Default",
    };

    const opts = [`<option value="">${esc(t("submodelDefault", "Default"))}</option>`];
    entries.forEach((item) => {
      const tierTag = item.tier && tierLabels[item.tier] ? ` [${tierLabels[item.tier]}]` : item.tier ? ` [${item.tier}]` : "";
      const text = item.label === item.id ? `${item.id}${tierTag}` : `${item.label}${tierTag}`;
      opts.push(`<option value="${esc(item.id)}">${esc(text)}</option>`);
    });
    if (currentSubmodel && !entries.some((e) => e.id === currentSubmodel)) {
      opts.push(`<option value="${esc(currentSubmodel)}">${esc(currentSubmodel)}</option>`);
    }

    selectEl.innerHTML = opts.join("");
    selectEl.value = currentSubmodel || "";
    selectEl.classList.remove("hidden");
  }

  function buildGroupedModelOptions(filterProvider, searchQuery) {
    const providers = getProviders();
    const groups = [];
    const seen = new Set();
    const q = String(searchQuery || "").trim().toLowerCase();
    const tokens = q ? q.split(/\s+/).filter(Boolean) : [];

    providers.forEach((p) => {
      if (!p.configured || p.error) return;
      if (filterProvider && filterProvider !== "all" && p.name !== filterProvider) return;
      const models = (p.models || []).filter((m) => {
        if (!tokens.length) return true;
        const haystack = `${p.name}/${m}`.toLowerCase();
        return tokens.every((tok) => haystack.includes(tok));
      });
      if (!models.length) return;
      const opts = models
        .map((m) => {
          const ref = `${p.name}/${m}`;
          seen.add(ref);
          return `<option value="${esc(ref)}">${esc(m)}</option>`;
        })
        .join("");
      const label = `${p.name} (${models.length}${p.type ? ` · ${p.type}` : ""})`;
      groups.push(`<optgroup label="${esc(label)}">${opts}</optgroup>`);
    });

    return { html: groups.join(""), seen, count: seen.size };
  }

  function formatProviderStatus(p) {
    if (!p) return "";
    if (p.configured && !p.error) {
      const n = (p.models || []).length;
      return isAr() ? `${n} نموذج` : `${n} models`;
    }
    if (!p.configured) {
      if (p.name === "openrouter") {
        return isAr()
          ? "أضف OPENROUTER_API_KEY في .env (من openrouter.ai/keys) ثم اضغط تحديث للوصول إلى 300+ نموذج"
          : "Add OPENROUTER_API_KEY to .env (from openrouter.ai/keys), then click Refresh for 300+ models";
      }
      const rawErr = p.error ? `${p.error} — ` : "";
      return isAr()
        ? `${rawErr}أضف مفتاح API في .env ثم اضغط تحديث`
        : `${rawErr}Set the API key in .env, then click Refresh`;
    }
    return String(p.error || (isAr() ? "خطأ في الاتصال بالمزود" : "Provider error"));
  }

  function pickQuickModel(p) {
    const models = (p && p.models) || [];
    if (!models.length) return "";
    if (p.name === "openrouter") {
      const preferred = [
        "anthropic/claude-sonnet-4.5",
        "anthropic/claude-3.5-sonnet",
        "google/gemini-2.5-flash",
        "google/gemini-2.5-pro",
        "openai/gpt-4o",
        "openai/gpt-5",
      ];
      const match = preferred.find((id) => models.includes(id));
      if (match) return `${p.name}/${match}`;
    }
    return `${p.name}/${models[0]}`;
  }

  function renderAiSettingsSummary() {
    const el = $("aiSettingsSummary");
    const ai = vmState.aiSettings;
    if (!el || !ai) return;
    const restore = ai.restore || {};
    const restoreItems = [];
    if (restore.model_error) {
      restoreItems.push(`<span class="warn-text">${esc(restore.model_error)}</span>`);
    }
    if (restore.permissions === "full_not_restored") {
      restoreItems.push(
        `<span class="warn-text">${esc(t("fullNotRestored", "Full permission mode is never restored silently"))}</span>`
      );
    }
    el.innerHTML = `
      <div class="ai-summary-grid">
        <div><span class="muted">${esc(t("teleModel", "Active Model"))}:</span> <strong>${esc(ai.current_model || vmState.currentModel || "—")}</strong></div>
        <div><span class="muted">${esc(t("defaultModelLbl", "Default"))}:</span> <strong>${esc(ai.default_model || "—")}</strong></div>
        <div><span class="muted">${esc(t("savedModelLbl", "Saved"))}:</span> <strong>${esc(ai.saved_model || t("noneLbl", "None"))}</strong></div>
      </div>
      ${restoreItems.length ? `<div class="ai-restore-notes">${restoreItems.join(" · ")}</div>` : ""}
    `;
  }

  function syncModelBadges(modelRef) {
    const display = modelRef || "—";
    if ($("dockModelVal")) $("dockModelVal").textContent = display;
    if ($("coreModelBadge")) $("coreModelBadge").textContent = modelRef || "v3.0.0";
    if ($("chatModelSubtitle")) $("chatModelSubtitle").textContent = display;
    if ($("activeModelBadge")) $("activeModelBadge").textContent = display;
    if ($("ovLlmsVal")) {
      const configuredCount = getProviders().filter((p) => p.configured && !p.error).length;
      $("ovLlmsVal").textContent = configuredCount
        ? `${configuredCount} ${t("connected", "Connected")}`
        : display;
    }
  }

  function populateSettingsModelSelect() {
    const settingsSel = $("settingsModelSelect");
    if (!settingsSel) return;
    const provSel = $("modelProviderSelect");
    const filter = provSel ? provSel.value : "all";
    const searchQ = $("modelSearchInput") ? $("modelSearchInput").value : "";
    const parsed = parseModelRef(vmState.currentModel);

    if (filter && filter !== "all") {
      const selectedProv = getProviders().find((p) => p.name === filter);
      if (selectedProv && (!selectedProv.configured || selectedProv.error)) {
        settingsSel.innerHTML = `<option value="" disabled selected>${esc(formatProviderStatus(selectedProv))}</option>`;
        populateSubmodelSelect($("settingsCliSubmodel"), "", "");
        return;
      }
    }

    const { html, seen, count } = buildGroupedModelOptions(filter, searchQ);
    let finalHtml = html;
    let activeIncluded = Boolean(parsed.baseModel && seen.has(parsed.baseModel));

    if (
      !searchQ &&
      parsed.baseModel &&
      !seen.has(parsed.baseModel) &&
      (filter === "all" || filter === parsed.provider)
    ) {
      finalHtml = `<option value="${esc(parsed.baseModel)}">${esc(parsed.baseModel)}</option>` + finalHtml;
      activeIncluded = true;
    }

    if (!finalHtml) {
      const noMatch = isAr() ? "لا توجد نماذج مطابقة" : "No matching models";
      settingsSel.innerHTML = `<option value="" disabled selected>${esc(noMatch)}</option>`;
    } else if (!activeIncluded) {
      const prompt = isAr()
        ? `اختر من ${count} نموذج مطابق...`
        : `Select from ${count} matching models...`;
      settingsSel.innerHTML = `<option value="" disabled selected>${esc(prompt)}</option>` + finalHtml;
    } else {
      settingsSel.innerHTML = finalHtml;
      if (parsed.baseModel && Array.from(settingsSel.options).some((o) => o.value === parsed.baseModel)) {
        settingsSel.value = parsed.baseModel;
      }
    }
    populateSubmodelSelect($("settingsCliSubmodel"), settingsSel.value, parsed.submodel);
  }

  function populateModelSelectors() {
    const providers = getProviders();
    const parsed = parseModelRef(vmState.currentModel);

    // 1. Provider filter dropdown (in Settings / AI Core)
    const provSel = $("modelProviderSelect");
    if (provSel) {
      const prevProv = provSel.value;
      const configuredProvs = providers.filter((p) => p.configured && !p.error);
      provSel.innerHTML =
        `<option value="all">${esc(t("allProviders", "All Providers"))}</option>` +
        providers
          .map((p) => {
            const ok = Boolean(p.configured && !p.error);
            const suffix = ok
              ? `${(p.models || []).length} · ${p.type || "api"}`
              : p.configured
                ? t("error", "Error")
                : t("notLinked", "Not Linked");
            return `<option value="${esc(p.name)}">${esc(p.name)} (${esc(suffix)})</option>`;
          })
          .join("");
      if (prevProv && (prevProv === "all" || providers.some((p) => p.name === prevProv))) {
        provSel.value = prevProv;
      } else if (parsed.provider && configuredProvs.some((p) => p.name === parsed.provider)) {
        provSel.value = parsed.provider;
      } else {
        provSel.value = "all";
      }
    }

    // 2. Chat quick model dropdown (all configured providers, grouped)
    const chatSel = $("chatModelSelect");
    if (chatSel) {
      const { html, seen } = buildGroupedModelOptions("all");
      let finalHtml = html;
      if (parsed.baseModel && !seen.has(parsed.baseModel)) {
        finalHtml = `<option value="${esc(parsed.baseModel)}">${esc(parsed.baseModel)}</option>` + finalHtml;
      }
      chatSel.innerHTML = finalHtml;
      if (parsed.baseModel) chatSel.value = parsed.baseModel;
      populateSubmodelSelect($("cliSubmodel"), chatSel.value, parsed.submodel);
    }

    // 3. Settings primary model dropdown (filtered by modelProviderSelect & modelSearchInput)
    populateSettingsModelSelect();

    // 4. Providers status list
    const sList = $("settingsProvidersList");
    if (sList) {
      sList.innerHTML = providers
        .map((p) => {
          const ok = Boolean(p.configured && !p.error);
          const firstRef = ok ? pickQuickModel(p) : "";
          const isActive = parsed.provider === p.name;
          const statusMsg = formatProviderStatus(p);
          return `
            <div class="row-card ${isActive ? "is-active" : ""}">
              <div class="row-main">
                <div class="row-title">${esc(p.name)} <span class="muted">(${esc(p.type || "api")})</span></div>
                <div class="row-sub ${!ok ? "warn-text" : ""}">${esc(statusMsg)}</div>
              </div>
              <div class="row-actions">
                ${firstRef ? `<button class="hud-btn sm" type="button" data-quick-model="${esc(firstRef)}">${esc(isActive ? t("active", "Active") : t("useBtn", "Use"))}</button>` : ""}
                <span class="feed-tag ${ok ? "ok" : ""}">${esc(ok ? t("connected", "Connected") : t("notLinked", "Not Linked"))}</span>
              </div>
            </div>
          `;
        })
        .join("");

      sList.querySelectorAll("[data-quick-model]").forEach((btn) => {
        btn.addEventListener("click", () => selectModel(btn.dataset.quickModel, ""));
      });
    }

    // 5. Fallback add selector
    const fbSel = $("fallbackModelSelect");
    if (fbSel) {
      const { html } = buildGroupedModelOptions("all");
      fbSel.innerHTML = `<option value="">${esc(t("selectFallbackPh", "Select fallback model..."))}</option>` + html;
    }

    syncModelBadges(vmState.currentModel);
  }

  function renderFallbacks() {
    const list = $("fallbacksList");
    const allowCheck = $("allowCloudFallbackCheck");
    const ai = vmState.aiSettings;
    if (!ai) return;

    if (allowCheck) {
      allowCheck.checked = Boolean(ai.allow_cloud_fallback);
    }
    if (!list) return;

    const fallbacks = Array.isArray(ai.fallbacks) ? ai.fallbacks : [];
    if (!fallbacks.length) {
      list.innerHTML = `<div class="muted small">${esc(t("noFallbacks", "No fallback models configured."))}</div>`;
      return;
    }

    list.innerHTML = fallbacks
      .map(
        (fb, idx) => `
        <div class="row-card fallback-row" data-fb-idx="${idx}">
          <div class="row-main">
            <div class="row-title">
              <label class="inline-check">
                <input type="checkbox" data-fb-toggle="${idx}" ${fb.enabled !== false ? "checked" : ""}>
                <span>${esc(fb.model)}</span>
              </label>
            </div>
            ${fb.problem ? `<div class="row-sub warn-text">${esc(fb.problem)}</div>` : ""}
          </div>
          <div class="row-actions">
            <button class="hud-btn sm" type="button" data-fb-up="${idx}" ${idx === 0 ? "disabled" : ""} aria-label="${esc(t("moveUp", "Move up"))}" title="${esc(t("moveUp", "Move up"))}">↑</button>
            <button class="hud-btn sm" type="button" data-fb-down="${idx}" ${idx === fallbacks.length - 1 ? "disabled" : ""} aria-label="${esc(t("moveDown", "Move down"))}" title="${esc(t("moveDown", "Move down"))}">↓</button>
            <button class="hud-btn sm danger" type="button" data-fb-del="${idx}" aria-label="${esc(t("removeBtn", "Remove"))}" title="${esc(t("removeBtn", "Remove"))}">✕</button>
          </div>
        </div>
      `
      )
      .join("");

    list.querySelectorAll("[data-fb-toggle]").forEach((cb) => {
      cb.addEventListener("change", () => {
        const i = Number(cb.dataset.fbToggle);
        const next = fallbacks.map((f, idx) => ({
          model: f.model,
          enabled: idx === i ? cb.checked : f.enabled !== false,
        }));
        saveFallbacks(next, allowCheck ? allowCheck.checked : undefined);
      });
    });

    list.querySelectorAll("[data-fb-up]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const i = Number(btn.dataset.fbUp);
        if (i <= 0) return;
        const next = fallbacks.map((f) => ({ model: f.model, enabled: f.enabled !== false }));
        const tmp = next[i - 1];
        next[i - 1] = next[i];
        next[i] = tmp;
        saveFallbacks(next, allowCheck ? allowCheck.checked : undefined);
      });
    });

    list.querySelectorAll("[data-fb-down]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const i = Number(btn.dataset.fbDown);
        if (i >= fallbacks.length - 1) return;
        const next = fallbacks.map((f) => ({ model: f.model, enabled: f.enabled !== false }));
        const tmp = next[i + 1];
        next[i + 1] = next[i];
        next[i] = tmp;
        saveFallbacks(next, allowCheck ? allowCheck.checked : undefined);
      });
    });

    list.querySelectorAll("[data-fb-del]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const i = Number(btn.dataset.fbDel);
        const next = fallbacks
          .filter((_, idx) => idx !== i)
          .map((f) => ({ model: f.model, enabled: f.enabled !== false }));
        saveFallbacks(next, allowCheck ? allowCheck.checked : undefined);
      });
    });
  }

  async function saveFallbacks(fallbacks, allowCloud) {
    try {
      const body = { fallbacks };
      if (allowCloud !== undefined) body.allow_cloud = Boolean(allowCloud);
      const ai = await api("/api/ai-settings/fallbacks", {
        method: "POST",
        body: JSON.stringify(body),
      });
      vmState.aiSettings = ai;
      renderFallbacks();
      toast(t("fallbacksSaved", "Fallback models updated"), "ok");
    } catch (err) {
      toast(err.message, "error");
    }
  }

  async function addFallback() {
    const sel = $("fallbackModelSelect");
    const modelRef = sel ? sel.value.trim() : "";
    if (!modelRef) return;
    const current = (vmState.aiSettings && vmState.aiSettings.fallbacks) || [];
    if (current.some((f) => f.model === modelRef)) {
      toast(t("fallbackExists", "Model is already in fallbacks"), "warn");
      return;
    }
    const next = current
      .map((f) => ({ model: f.model, enabled: f.enabled !== false }))
      .concat([{ model: modelRef, enabled: true }]);
    const allowCheck = $("allowCloudFallbackCheck");
    await saveFallbacks(next, allowCheck ? allowCheck.checked : undefined);
    if (sel) sel.value = "";
  }

  async function loadModels(refresh = false) {
    const btn = $("refreshModelsBtn");
    if (btn && refresh) {
      btn.disabled = true;
      btn.setAttribute("aria-busy", "true");
    }
    try {
      const [modelsRes, aiRes] = await Promise.all([
        api(`/api/models${refresh ? "?refresh=true" : ""}`),
        api("/api/ai-settings").catch(() => null),
      ]);
      vmState.modelsData = modelsRes;
      if (aiRes) vmState.aiSettings = aiRes;
      if (modelsRes && modelsRes.current) {
        vmState.currentModel = modelsRes.current;
      } else if (aiRes && aiRes.current_model) {
        vmState.currentModel = aiRes.current_model;
      }
      populateModelSelectors();
      renderAiSettingsSummary();
      renderFallbacks();
      if (refresh) toast(t("providersRefreshed", "Providers refreshed"), "ok");
      return { modelsData: vmState.modelsData, aiSettings: vmState.aiSettings };
    } catch (err) {
      toast(err.message, "error");
      return null;
    } finally {
      if (btn && refresh) {
        btn.disabled = false;
        btn.removeAttribute("aria-busy");
      }
    }
  }

  function setModelSwitchingBusy(busy) {
    vmState.modelSwitching = busy;
    ["chatModelSelect", "cliSubmodel", "settingsModelSelect", "settingsCliSubmodel", "modelProviderSelect"].forEach(
      (id) => {
        const el = $(id);
        if (!el) return;
        el.disabled = busy;
        el.setAttribute("aria-busy", busy ? "true" : "false");
      }
    );
  }

  async function selectModel(modelRef, submodel = "", remember) {
    const cleanRef = String(modelRef || "").trim();
    if (!cleanRef || vmState.modelSwitching) return null;
    const prevModel = vmState.currentModel;
    const errEl = $("modelSwitchError");
    if (errEl) {
      errEl.textContent = "";
      errEl.classList.add("hidden");
    }

    const rememberVal =
      remember !== undefined
        ? Boolean(remember)
        : $("modelRememberCheck")
          ? $("modelRememberCheck").checked
          : true;

    setModelSwitchingBusy(true);
    try {
      const out = await api("/api/model", {
        method: "POST",
        body: JSON.stringify({
          model: cleanRef,
          submodel: String(submodel || "").trim(),
          remember: rememberVal,
        }),
      });
      vmState.currentModel = out.model || cleanRef;
      if (out.ai) vmState.aiSettings = out.ai;
      populateModelSelectors();
      renderAiSettingsSummary();
      renderFallbacks();
      if (typeof ctx.onModelChange === "function") {
        ctx.onModelChange(vmState.currentModel, vmState.aiSettings, vmState.modelsData);
      }
      toast(`${t("modelSwitched", "Model")}: ${vmState.currentModel}`, "ok");
      return out;
    } catch (err) {
      // Revert UI selectors on failure so UI stays accurate
      vmState.currentModel = prevModel;
      populateModelSelectors();
      if (errEl) {
        errEl.textContent = err.message;
        errEl.classList.remove("hidden");
      }
      toast(err.message, "error");
      return null;
    } finally {
      setModelSwitchingBusy(false);
    }
  }

  async function resetAiDefaults() {
    const btn = $("resetAiSettingsBtn");
    if (btn) {
      btn.disabled = true;
      btn.setAttribute("aria-busy", "true");
    }
    try {
      const res = await api("/api/ai-settings/reset", { method: "POST", body: "{}" });
      if (res.model) vmState.currentModel = res.model;
      if (res.ai) vmState.aiSettings = res.ai;
      populateModelSelectors();
      renderAiSettingsSummary();
      renderFallbacks();
      if (typeof ctx.onModelChange === "function") {
        ctx.onModelChange(vmState.currentModel, vmState.aiSettings, vmState.modelsData);
      }
      if (res.ai && res.ai.permission_mode && typeof ctx.onPermissionsChange === "function") {
        ctx.onPermissionsChange(res.ai.permission_mode);
      }
      toast(
        res.warning
          ? `${t("aiDefaultsRestored", "AI defaults restored")} (${res.warning})`
          : t("aiDefaultsRestored", "AI defaults restored"),
        res.warning ? "warn" : "ok"
      );
      return res;
    } catch (err) {
      toast(err.message, "error");
      return null;
    } finally {
      if (btn) {
        btn.disabled = false;
        btn.removeAttribute("aria-busy");
      }
    }
  }

  /* ==================== EVENT BINDING ==================== */
  function bindEvents() {
    // Voice mode lock toggle
    $("profVoiceMode")?.addEventListener("change", (e) => {
      applyVoiceLockState(e.target.value);
    });

    // Dynamic dialect & TTS engine -> voice list refresh
    $("profDialectAr")?.addEventListener("change", (e) => {
      populateVoicesForDialect("ar", e.target.value, "");
      refreshPersonaAvailability();
    });
    $("profDialectEn")?.addEventListener("change", (e) => {
      populateVoicesForDialect("en", e.target.value, "");
      refreshPersonaAvailability();
    });
    $("profTtsEngine")?.addEventListener("change", () => {
      const arSel = $("profDialectAr");
      const enSel = $("profDialectEn");
      if (arSel) populateVoicesForDialect("ar", arSel.value, $("profVoiceAr")?.value || "");
      if (enSel) populateVoicesForDialect("en", enSel.value, $("profVoiceEn")?.value || "");
      refreshPersonaAvailability();
      syncFishTier();
    });
    $("profVoiceAr")?.addEventListener("change", refreshPersonaAvailability);
    $("profVoiceEn")?.addEventListener("change", refreshPersonaAvailability);

    // Save profile, test voice, devices, credits, Audar
    $("saveProfileBtn")?.addEventListener("click", saveProfile);
    $("testVoiceArBtn")?.addEventListener("click", () => testVoice("ar"));
    $("testVoiceEnBtn")?.addEventListener("click", () => testVoice("en"));
    $("refreshDevicesBtn")?.addEventListener("click", () => loadDevices());
    $("refreshCreditsBtn")?.addEventListener("click", () => loadCredits(true));
    $("audarBootstrapBtn")?.addEventListener("click", bootstrapAudar);
    $("audarCloneBtn")?.addEventListener("click", cloneAudarVoice);

    // Voice loop, PTT, Interrupt, Mic Active Banner stop button
    $("toggleVoiceLoopBtn")?.addEventListener("click", toggleVoiceLoop);
    $("pttBtn")?.addEventListener("click", triggerPtt);
    $("interruptSpeechBtn")?.addEventListener("click", interruptSpeech);
    $("micBannerStopBtn")?.addEventListener("click", stopOrInterruptMic);

    // Model switching: Chat quick selector + CLI submodel
    $("chatModelSelect")?.addEventListener("change", () => {
      const base = $("chatModelSelect").value;
      populateSubmodelSelect($("cliSubmodel"), base, "");
      selectModel(base, $("cliSubmodel")?.value || "");
    });
    $("cliSubmodel")?.addEventListener("change", () => {
      const base = $("chatModelSelect")?.value || parseModelRef(vmState.currentModel).baseModel;
      selectModel(base, $("cliSubmodel").value);
    });

    // Model switching: Settings provider filter + search + model + CLI submodel
    $("modelProviderSelect")?.addEventListener("change", () => {
      populateSettingsModelSelect();
    });
    let modelSearchTimer = null;
    $("modelSearchInput")?.addEventListener("input", () => {
      clearTimeout(modelSearchTimer);
      modelSearchTimer = setTimeout(() => {
        populateSettingsModelSelect();
      }, 60);
    });
    $("modelSearchInput")?.addEventListener("search", () => {
      clearTimeout(modelSearchTimer);
      populateSettingsModelSelect();
    });
    $("settingsModelSelect")?.addEventListener("change", () => {
      const base = $("settingsModelSelect").value;
      if (!base) return;
      populateSubmodelSelect($("settingsCliSubmodel"), base, "");
      selectModel(base, $("settingsCliSubmodel")?.value || "");
    });
    $("settingsCliSubmodel")?.addEventListener("change", () => {
      const base = $("settingsModelSelect")?.value || parseModelRef(vmState.currentModel).baseModel;
      selectModel(base, $("settingsCliSubmodel").value);
    });

    // Fallbacks & Reset
    $("addFallbackBtn")?.addEventListener("click", addFallback);
    $("allowCloudFallbackCheck")?.addEventListener("change", (e) => {
      const current = ((vmState.aiSettings && vmState.aiSettings.fallbacks) || []).map((f) => ({
        model: f.model,
        enabled: f.enabled !== false,
      }));
      saveFallbacks(current, e.target.checked);
    });
    $("refreshModelsBtn")?.addEventListener("click", () => loadModels(true));
    $("resetAiSettingsBtn")?.addEventListener("click", resetAiDefaults);

    // Re-render localized labels on language switch
    window.addEventListener("jarvis:lang", () => {
      updateMicState(vmState.sysState, vmState.voiceActive, vmState.voiceBooting);
      if (vmState.profileData) {
        renderAudarStatus(vmState.profileData);
        const arSel = $("profDialectAr");
        const enSel = $("profDialectEn");
        if (arSel) populateVoicesForDialect("ar", arSel.value, $("profVoiceAr")?.value || "");
        if (enSel) populateVoicesForDialect("en", enSel.value, $("profVoiceEn")?.value || "");
      }
      if (vmState.modelsData) {
        populateModelSelectors();
      }
      if (vmState.aiSettings) {
        renderFallbacks();
      }
    });
  }

  /* ==================== PUBLIC API ==================== */
  async function init(options = {}) {
    if (options.api) ctx.api = options.api;
    if (options.toast) ctx.toast = options.toast;
    if (options.onModelChange) ctx.onModelChange = options.onModelChange;
    if (options.onPermissionsChange) ctx.onPermissionsChange = options.onPermissionsChange;
    if (options.onProfileChange) ctx.onProfileChange = options.onProfileChange;
    if (options.onVoiceStateChange) ctx.onVoiceStateChange = options.onVoiceStateChange;

    if (!vmState.initialized) {
      vmState.initialized = true;
      bindEvents();
    }

    await Promise.allSettled([loadProfile(), loadDevices(), loadCredits(false), loadModels(false)]);
    return {
      profileData: vmState.profileData,
      modelsData: vmState.modelsData,
      aiSettings: vmState.aiSettings,
      model: vmState.currentModel,
    };
  }

  function setCurrentModel(modelRef) {
    if (!modelRef) return;
    vmState.currentModel = modelRef;
    if (vmState.modelsData) {
      populateModelSelectors();
    } else {
      syncModelBadges(modelRef);
    }
  }

  function updateSubtitle(text) {
    const el = $("micBannerSubtitle") || $("micBannerSub");
    if (el && text) {
      el.textContent = String(text);
    }
  }

  function handleEvent(msg) {
    if (!msg || !msg.type) return;
    if (msg.type === "voice") {
      updateMicState(vmState.sysState, Boolean(msg.active), Boolean(msg.loading));
    } else if (msg.type === "state") {
      updateMicState(msg.state, vmState.voiceActive, vmState.voiceBooting);
    } else if (msg.type === "wake") {
      updateMicState("listening", vmState.voiceActive, false);
    } else if (msg.type === "subtitle" && msg.text) {
      updateSubtitle(msg.text);
    } else if (msg.type === "barge_in" || msg.type === "speech_interrupted") {
      updateMicState(vmState.voiceActive ? "listening" : "idle", vmState.voiceActive, false);
    } else if (msg.type === "model" && msg.model) {
      setCurrentModel(msg.model);
    } else if (msg.type === "profile") {
      loadProfile();
    }
  }

  window.JarvisVoiceModel = {
    init,
    handleEvent,
    updateSubtitle,
    // Voice API
    loadProfile,
    saveProfile,
    loadDevices,
    loadCredits,
    testVoice,
    bootstrapAudar,
    cloneAudarVoice,
    toggleVoiceLoop,
    triggerPtt,
    interruptSpeech,
    stopOrInterruptMic,
    updateMicState,
    applyVoiceLockState,
    // Model & AI Settings API
    loadModels,
    selectModel,
    resetAiDefaults,
    addFallback,
    saveFallbacks,
    setCurrentModel,
    getState: () => ({
      currentModel: vmState.currentModel,
      modelsData: vmState.modelsData,
      aiSettings: vmState.aiSettings,
      profileData: vmState.profileData,
      devices: vmState.devices,
      voiceActive: vmState.voiceActive,
      voiceBooting: vmState.voiceBooting,
      sysState: vmState.sysState,
    }),
  };
})();
