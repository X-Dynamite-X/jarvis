/* JARVIS — the studio: make pictures, videos (studio_video.js) and sounds (studio_sound.js) on this computer, whole films by themselves (studio_director.js),
 * change one thing in a picture, and choose or add the models that do it. */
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
    navStudio: ["الاستوديو", "Studio"],
    stSub: ["إنشاء الصور والفيديو والصوت على هذا الجهاز، بالنموذج الذي تختاره", "Make pictures, videos and sounds on this computer, with the model you choose"],
    stMissingEngine: ["برنامج الرسم غير موجود في {p}. عدّل [studio] engine في jarvis.toml.", "The drawing program is not at {p}. Set [studio] engine in jarvis.toml."],
    stNew: ["صورة جديدة", "NEW PICTURE"],
    stPrompt: ["صِف الصورة…", "Describe the picture…"],
    stStyle: ["الأسلوب", "Style"],
    stShape: ["الشكل", "Shape"],
    stSize: ["الضلع الأطول", "Longer side"],
    stModel: ["النموذج", "Model"],
    stFree: ["بلا أسلوب محدد", "No set style"],
    stDraw: ["ارسم", "Draw"],
    stBring: ["أحضر صورة من جهازك", "Bring a picture of yours"],
    stS_cinematic: ["سينمائي", "Cinematic"],
    stS_photo: ["تصوير واقعي", "Photograph"],
    stS_portrait: ["بورتريه", "Portrait"],
    stS_product: ["منتج", "Product"],
    stS_anime: ["أنمي", "Anime"],
    stS_cartoon: ["كرتوني", "Cartoon"],
    stS_comic: ["قصص مصورة", "Comic book"],
    stS_pixel: ["بكسل", "Pixel art"],
    stS_watercolor: ["ألوان مائية", "Watercolor"],
    stS_oil: ["لوحة زيتية", "Oil painting"],
    stS_sketch: ["رسم بالرصاص", "Pencil sketch"],
    stS_3d: ["ثلاثي الأبعاد", "3D"],
    stS_game: ["عنصر لعبة", "Game asset"],
    stS_logo: ["شعار", "Logo"],
    stH_square: ["مربع", "Square"],
    stH_landscape: ["أفقي 4:3", "Landscape 4:3"],
    stH_wide: ["عريض 16:9", "Wide 16:9"],
    stH_portrait: ["عمودي 3:4", "Portrait 3:4"],
    stH_tall: ["طولي 9:16", "Tall 9:16"],
    // jobs
    stJobs: ["ما يُصنع الآن", "BEING MADE"],
    stStop: ["أوقف", "Stop"],
    stWaiting: ["ينتظر دوره", "Waiting its turn"],
    stReading: ["يقرأ الوصف", "Reading the description"],
    stStarting: ["يشغّل النموذج", "Starting the model"],
    stSampling: ["يرسم", "Drawing"],
    stHandling: ["يعالج الصورة", "Processing the picture"],
    stUsual: ["استغرقت المرة السابقة {m}", "Last time it took {m}"],
    stFailed: ["لم تنجح", "Failed"],
    stJoining: ["يركّب الفيديو", "Putting the video together"],
    stComposing: ["يكتب اللحن", "Writing the tune"],
    stMakingSound: ["يصنع الصوت", "Making the sound"],
    stSpeaking: ["يقرأ النص", "Reading the text"],
    stMixing: ["يركّب الصوت على الفيديو", "Putting the sound on the video"],
    stSoundReady: ["الصوت جاهز", "The sound is ready"],
    stVideoReady: ["الفيديو جاهز", "The video is ready"],
    stReady: ["الصورة جاهزة", "The picture is ready"],
    // viewer
    stPicture: ["الصورة", "PICTURE"],
    stVideo: ["الفيديو", "VIDEO"],
    stPictures: ["صورك ومقاطعك", "YOUR PICTURES AND VIDEOS"],
    stNone: ["لا صور بعد. صِف أول صورة لك في الأعلى.", "No pictures yet. Describe your first one above."],
    stMine: ["صورة من جهازك", "A picture of yours"],
    stSent: ["ما وصل إلى النموذج: {s}", "What the model was told: {s}"],
    stBefore: ["اضغط مطولًا لترى ما قبل التعديل", "Hold to see it before the change"],
    stBack: ["النسخة السابقة", "Previous version"],
    stSave: ["تنزيل", "Download"],
    stDelete: ["حذف", "Delete"],
    stDeleteQ: ["تُحذف هذه الصورة نهائيًا.", "This picture is deleted for good."],
    stDeleteVideoQ: ["يُحذف هذا الفيديو نهائيًا.", "This video is deleted for good."],
    stAgain: ["الوصف نفسه من جديد", "Same description again"],
    // change
    stChange: ["التعديل", "Change"],
    stWish: ["ماذا تريد أن يتغير؟ مثال: اجعل القبعة حمراء", "What should change? e.g. make the hat red"],
    stK_one: ["عنصر واحد، والباقي كما هو", "One thing, the rest untouched"],
    stK_remove: ["احذف عنصرًا", "Remove a thing"],
    stK_background: ["غيّر الخلفية", "Change the background"],
    stK_whole: ["الصورة كلها (أسلوب، إضاءة)", "The whole picture (style, light)"],
    stMark: ["لوّن المكان على الصورة ليتغير وحده. بلا تلوين يجد Jarvis المكان بنفسه.", "Paint the place on the picture and only it changes. Without paint, Jarvis finds the place itself."],
    stBrush: ["حجم الفرشاة", "Brush size"],
    stClear: ["امسح التلوين", "Clear the paint"],
    stApply: ["نفّذ التعديل", "Apply the change"],
    stNeedWish: ["اكتب ما تريد أن يتغير", "Say what should change"],
    // models
    stModels: ["النماذج", "MODELS"],
    stModelsHint: ["لكل عمل نموذجه، ويعمل الاختيار فورًا. ضع ملفات النموذج الجديد في {p} ثم أضفه هنا.", "Each job has its model; a choice counts at once. Put a new model's files in {p}, then add it here."],
    stCreates: ["ينشئ الصور", "Creates pictures"],
    stEdits: ["يعدّل الصور", "Changes pictures"],
    stVideos: ["يولّد الفيديو", "Makes videos"],
    stAdd: ["أضف نموذجًا", "Add a model"],
    stEditCard: ["الإعدادات", "Settings"],
    stFilesMissing: ["ملفات ناقصة: {f}", "Missing files: {f}"],
    stComma: ["، ", ", "],
    stForgetQ: ["يُحذف «{n}» من القائمة وتبقى ملفاته.", "“{n}” leaves the list; its files stay."],
    stName: ["الاسم", "Name"],
    stMain: ["ملف النموذج الرئيسي", "The model's main file"],
    stAllInOne: ["ملف واحد يجمع كل الأجزاء (SD 1.5 وSDXL)", "One file with every part in it (SD 1.5, SDXL)"],
    stP_vae: ["VAE (يحوّل النتيجة إلى صورة)", "VAE (turns the result into a picture)"],
    stP_llm: ["قارئ الوصف: LLM مثل Qwen", "Prompt reader: an LLM such as Qwen"],
    stP_t5xxl: ["قارئ الوصف: T5", "Prompt reader: T5"],
    stP_clip_l: ["قارئ الوصف: CLIP-L", "Prompt reader: CLIP-L"],
    stP_clip_g: ["قارئ الوصف: CLIP-G", "Prompt reader: CLIP-G"],
    stP_llm_vision: ["عين قارئ الوصف", "The reader's vision part"],
    stP_taesd: ["المحوّل الخفيف: TAE (أسرع من VAE)", "Light decoder: TAE (faster than the VAE)"],
    stNoFile: ["لا يحتاجه", "Not needed"],
    stSteps: ["الخطوات", "Steps"],
    stCfg: ["التقيد بالوصف (CFG)", "Guidance (CFG)"],
    stUsualSize: ["الحجم المعتاد", "Usual size"],
    stMaxSize: ["أكبر حجم", "Largest size"],
    stMemory: ["ذاكرة يحتاجها (GB)", "Memory it needs (GB)"],
    stCanEdit: ["يستطيع تعديل الصور", "It can change pictures"],
    stIsVideo: ["نموذج فيديو", "It makes videos"],
    stFromPicture: ["يستطيع أن يبدأ بصورة", "It can begin with a picture"],
    stFps: ["إطارات في الثانية", "Frames a second"],
    stFrames: ["الإطارات المعتادة", "Usual frames"],
    stMaxFrames: ["أكثر الإطارات", "Most frames"],
    stGrid: ["مضاعفات الحجم", "Size step"],
    stFlowShift: ["Flow shift (فارغ: التلقائي)", "Flow shift (empty: automatic)"],
    stSampler: ["طريقة الرسم (فارغ: التلقائية)", "Sampler (empty: automatic)"],
    stSigmas: ["مستويات الضجيج للنماذج السريعة (فارغ: التلقائية)", "Noise levels of a quick model (empty: automatic)"],
    stNegative: ["ما يتجنبه النموذج (بالإنجليزية)", "What the model keeps out"],
    "stP_high-noise-diffusion-model": ["النموذج الثاني (high noise، لـWan 2.2)", "Second model (high noise, for Wan 2.2)"],
    stP_clip_vision: ["قارئ الصورة: CLIP vision", "Picture reader: CLIP vision"],
    stKeep: ["حفظ", "Save"],
    stClose: ["إغلاق", "Close"],
    stKept: ["حُفظ النموذج", "Model saved"],
  });

  /** The server's problems are in English (Jarvis reads them too); this is how the page says
   * them in Arabic. One that is not here is shown as it came. */
  const PROBLEMS = [
    [/^say what to draw or what to change$/, "اكتب ما تريد رسمه أو تغييره"],
    [/^the description is longer than (\d+) characters$/, "الوصف أطول من $1 حرف"],
    [/^the drawing program is not at (.+) \(\[studio\] engine in jarvis\.toml\)$/, "برنامج الرسم غير موجود في $1. عدّل [studio] engine في jarvis.toml"],
    [/^(.+) cannot change pictures; choose another model for it$/, "$1 لا يستطيع تعديل الصور. اختر نموذجًا آخر للتعديل"],
    [/^(.+) cannot create pictures; choose another model for it$/, "$1 لا ينشئ الصور. اختر نموذجًا آخر"],
    [/^(.+) cannot make videos; choose another model for it$/, "$1 لا يولّد الفيديو. اختر نموذجًا آخر"],
    [/^(.+) cannot begin a video with a picture; choose another model for it$/, "$1 لا يستطيع أن يبدأ الفيديو بصورة. اختر نموذجًا آخر"],
    [/^that is a video: choose a picture$/, "هذا فيديو. اختر صورة"],
    [/^say what the film is about$/, "اكتب موضوع الفيلم"],
    [/^the plan could not be written: (.*)$/s, "تعذّرت كتابة الخطة: $1"],
    [/^no such film project$/, "مشروع الفيلم غير موجود"],
    [/^the film was begun: ask for a change of one shot$/, "بدأ صنع الفيلم. غيّر لقطة واحدة بدل الخطة"],
    [/^say what should change$/, "اكتب ما تريد أن يتغير"],
    [/^the film is being made already$/, "الفيلم قيد الصنع بالفعل"],
    [/^another film is being made: wait for it or stop it$/, "يُصنع فيلم آخر الآن. انتظره أو أوقفه"],
    [/^the film is finished: ask for a change of one shot$/, "الفيلم مكتمل. اختر لقطة لإعادتها"],
    [/^the film is not being made$/, "الفيلم ليس قيد الصنع"],
    [/^the film is being made: stop it first or wait for it$/, "الفيلم قيد الصنع. أوقفه أولًا أو انتظره"],
    [/^there is no such shot$/, "هذه اللقطة غير موجودة"],
    [/^a shot has no picture$/, "إحدى اللقطات بلا صورة"],
    [/^the work was lost$/, "ضاع العمل قبل أن يكتمل"],
    [/^give a length for each part of the film$/, "حدد مدة لكل جزء من الفيلم"],
    [/^describe the sound$/, "صِف الصوت الذي تريده"],
    [/^(.+) cannot make music; choose another model for it$/, "$1 لا يصنع الموسيقى. اختر نموذجًا آخر"],
    [/^(.+) cannot make sound effects; choose another model for it$/, "$1 لا يصنع المؤثرات. اختر نموذجًا آخر"],
    [/^(.+) cannot sing; choose another model for it$/, "$1 لا يغني. اختر نموذجًا آخر أو احذف الكلمات"],
    [/^the sound program is not at (.+) \(\[studio\] in jarvis\.toml\)$/, "برنامج الصوت غير موجود في $1. عدّل [studio] في jarvis.toml"],
    [/^(.+) makes sounds of 0\.5 to (\d+) seconds$/, "يصنع $1 أصواتًا من نصف ثانية إلى $2 ثانية"],
    [/^write the text to read$/, "اكتب النص الذي يُقرأ"],
    [/^no such voice$/, "هذا الصوت القارئ غير موجود"],
    [/^no voice could read the text$/, "لم يستطع أي محرك صوت قراءة النص"],
    [/^that is a picture: choose a video$/, "هذه صورة. اختر فيديو"],
    [/^choose the sounds of the video$/, "اختر أصوات الفيديو"],
    [/^a video takes at most (\d+) sounds$/, "الفيديو يتسع لـ$1 صوتًا على الأكثر"],
    [/^no such sound$/, "هذا الصوت غير موجود في الاستوديو"],
    [/^a sound begins after the end of the video$/, "أحد الأصوات يبدأ بعد نهاية الفيديو"],
    [/^the volume must be 0 to 4$/, "مستوى الصوت من 0 إلى 4"],
    [/^the narration ends (.+) seconds after the video: shorten the text or begin it earlier$/, "ينتهي التعليق بعد الفيديو بـ$1 ثانية. اختصر النص أو ابدأه أبكر"],
    [/^there is no sound in that file that can be read$/, "لا يوجد في الملف صوت يمكن قراءته"],
    [/^the sound is longer than an hour$/, "الصوت أطول من ساعة"],
    [/^the sound is silent: describe it in other words$/, "خرج الصوت صامتًا. صِفه بكلمات أخرى"],
    [/^the sound model failed: it said nothing$/, "فشل نموذج الصوت دون ذكر السبب"],
    [/^the sound model failed: (.*)$/s, "فشل نموذج الصوت: $1"],
    [/^choose the file of the part (.+)$/, "اختر ملف الجزء $1"],
    [/^say whether the model makes music or sound effects$/, "حدد هل يصنع النموذج الموسيقى أم المؤثرات"],
    [/^steps must be 1 to 200$/, "الخطوات من 1 إلى 200"],
    [/^the lengths must be 0\.5 to (\d+) seconds, the usual one between the shortest and the longest$/, "المدد من نصف ثانية إلى $1 ثانية، والمعتادة بين الأقصر والأطول"],
    [/^choose the pictures and clips of the film$/, "اختر صور الفيلم ومقاطعه"],
    [/^a film has at most (\d+) parts$/, "الفيلم يتسع لـ$1 جزءًا على الأكثر"],
    [/^a picture is shown for 1 to 30 seconds$/, "تُعرض الصورة من 1 إلى 30 ثانية"],
    [/^unknown movement (.+)$/, "حركة غير معروفة: $1"],
    [/^the sound did not arrive whole$/, "لم يصل ملف الصوت كاملًا"],
    [/^ffmpeg is not installed: (.+)$/, "برنامج ffmpeg غير مثبت: $1"],
    [/^ffmpeg failed: (.*)$/s, "فشل ffmpeg: $1"],
    [/^a video model needs 1 to 60 frames a second and 5 to 1000 frames, the usual not above the longest$/, "نموذج الفيديو: من 1 إلى 60 إطارًا في الثانية، ومن 5 إلى 1000 إطار، والمعتاد لا يزيد على الأكثر"],
    [/^the noise levels must fall, one more of them than steps$/, "مستويات الضجيج يجب أن تتناقص، وعددها أكثر من الخطوات بواحد"],
    [/^the size step must be 16, 32 or 64$/, "مضاعفات الحجم: 16 أو 32 أو 64"],
    [/^the flow shift must be 0 to 30$/, "قيمة flow shift من 0 إلى 30"],
    [/^(.+) needs files that are not in (.+?): (.+)$/, "ملفات ناقصة للنموذج $1 في $2: $3"],
    [/^unknown style (.+)$/, "أسلوب غير معروف: $1"],
    [/^unknown shape (.+)$/, "شكل غير معروف: $1"],
    [/^no such picture(?: in the studio)?$/, "هذه الصورة غير موجودة في الاستوديو"],
    [/^the picture is gone$/, "حُذفت الصورة قبل أن يبدأ تعديلها"],
    [/^the marked place does not fit the picture$/, "المكان الملوّن لا يطابق حجم الصورة"],
    [/^nothing is marked$/, "لم تلوّن أي مكان"],
    [/^too much is waiting already$/, "قائمة الانتظار ممتلئة. انتظر حتى ينتهي أحد الأعمال"],
    [/^the model changed nothing: say it in other words, or mark the place$/, "لم يغيّر النموذج شيئًا. صِف التعديل بكلمات أخرى أو لوّن المكان"],
    [/^not enough free memory: (.+) GB, (.+) GB needed\. Close some programs or ask for a smaller picture$/, "الذاكرة لا تكفي: المتاح $1 GB والمطلوب $2 GB. أغلق بعض البرامج أو اطلب صورة أصغر"],
    [/^the model did not start: (.*)$/s, "لم يبدأ النموذج: $1"],
    [/^the drawing program did not answer in time$/, "لم يستجب برنامج الرسم في الوقت المحدد"],
    [/^cannot start (.+?): (.*)$/s, "تعذّر تشغيل $1: $2"],
    [/^it took too long and was stopped$/, "استغرق الرسم وقتًا طويلًا فأُوقف"],
    [/^the drawing program stopped: (.*)$/s, "توقّف برنامج الرسم: $1"],
    [/^the drawing program refused: (.*)$/s, "رفض برنامج الرسم الطلب: $1"],
    [/^no picture came back$/, "لم تصل صورة من برنامج الرسم"],
    [/^the model failed: no reason given$/, "فشل النموذج دون ذكر السبب"],
    [/^the model failed: (.*)$/s, "فشل النموذج: $1"],
    [/^stopped: the computer was running out of memory$/, "أُوقف الرسم لأن ذاكرة الجهاز أوشكت على النفاد"],
    [/^stopped: the graphics chip was getting stuck\. Try a smaller picture or another model$/, "أُوقف الرسم لأن كرت الشاشة بدأ يتعثر. جرّب صورة أصغر أو نموذجًا آخر"],
    [/^the picture cannot be read: (.*)$/s, "تعذّرت قراءة الصورة: $1"],
    [/^the picture did not arrive whole$/, "لم تصل الصورة كاملة"],
    [/^the model's id may hold small letters, digits, - _ and \. only$/, "معرّف النموذج يقبل الحروف الإنجليزية الصغيرة والأرقام و - _ . فقط"],
    [/^give the model a name$/, "اكتب اسمًا للنموذج"],
    [/^unknown part (.+) \(known: (.+)\)$/, "جزء غير معروف: $1 (المعروف: $2)"],
    [/^choose the model's main file$/, "اختر ملف النموذج الرئيسي"],
    [/^a part has no file$/, "أحد الأجزاء بلا ملف"],
    [/^steps must be 1 to 100 and cfg 0 to 30$/, "الخطوات من 1 إلى 100، وCFG من 0 إلى 30"],
    [/^sizes must be (\d+) to (\d+), the usual one not above the longest$/, "الأحجام من $1 إلى $2، والمعتاد لا يزيد على الأكبر"],
    [/^the memory it needs must be 0\.5 to 512 GB$/, "الذاكرة المطلوبة من 0.5 إلى 512 GB"],
    [/^which model\? There are: (.*)$/, "أي نموذج؟ الموجود: $1"],
    [/^no model can do this: add one in the studio$/, "لا يوجد نموذج يستطيع ذلك. أضف واحدًا من قسم النماذج"],
    [/^that is not one of your own models$/, "هذا ليس من النماذج التي أضفتها"],
  ];
  function problem(text) {
    if (I18N?.lang !== "ar") return text;
    const known = PROBLEMS.find(([said]) => said.test(text));
    return known ? text.replace(known[0], known[1]) : text;
  }

  const STAGES = { reading: "stReading", starting: "stStarting", sampling: "stSampling", vae_decode: "stHandling", encoding: "stHandling", tiling: "stHandling", joining: "stJoining", composing: "stComposing", speaking: "stSpeaking", mixing: "stMixing" };
  const SIZES = [512, 768, 1024, 1280, 1536, 2048];
  /** What each kind of change says to the model, and whether the whole picture may change. */
  const CHANGES = {
    one: { wish: (w) => w, whole: false, mark: true },
    remove: { wish: (w) => `Remove this from the picture and fill its place with what is behind it: ${w}`, whole: false, mark: true },
    background: { wish: (w) => `Change only the background to: ${w}. Keep the main subject exactly the same.`, whole: true, mark: false },
    whole: { wish: (w) => w, whole: true, mark: false },
  };

  const state = { data: null, mounted: false, open: false, timer: 0, picture: "", painted: false, tab: "pictures" };
  const url = (id) => `/api/studio/pictures/${encodeURIComponent(id)}`;

  async function api(path, opts = {}) {
    const raw = (document.querySelector('meta[name="jarvis-token"]')?.content || "").trim();
    const headers = { "Content-Type": "application/json" };
    if (raw && raw !== "__JARVIS_TOKEN__") headers.Authorization = `Bearer ${raw}`;
    const res = await fetch(path, { ...opts, headers });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(data.detail || `HTTP ${res.status}`);
    return data;
  }
  const post = (path, body) => api(path, { method: "POST", body: JSON.stringify(body ?? {}) });

  /** Run what a button does; the button waits, a problem is shown. */
  async function doing(button, work) {
    if (button) button.disabled = true;
    try { return await work(); }
    catch (err) { toast(problem(err.message), "err"); return null; }
    finally { if (button) button.disabled = false; }
  }

  const clock = (seconds) => `${Math.floor(seconds / 60)}:${String(Math.floor(seconds % 60)).padStart(2, "0")}`;
  const options = (list, label, chosen) => list.map((v) => `<option value="${esc(v)}" ${v === chosen ? "selected" : ""}>${esc(label(v))}</option>`).join("");
  const panel = (title, tag, body, extra = "") => `
    <article class="hud-panel ${extra}"><header class="panel-head"><h2 class="panel-title">${esc(t(title))}</h2>${tag}</header>${body}</article>`;
  const CAN = { create: (m) => !m.video, edit: (m) => !m.video && m.edits, video: (m) => !!m.video };
  const modelsFor = (work) => state.data.models.filter((m) => !m.missing.length && CAN[work](m));
  const picked = () => state.data.pictures.find((p) => p.id === state.picture);

  const video = window.JarvisStudioVideo({
    $, t, tr, esc, toast, confirm, post, doing, options, panel, modelsFor, picked, url, state,
    sizesOf: (card, select) => sizesOf(card, select), load: () => load(),
  });
  const sound = window.JarvisStudioSound({
    $, t, tr, esc, toast, confirm, post, api, doing, options, panel, picked, state, clock,
    number: (...field) => number(...field), idFrom: (name) => idFrom(name), modelRows: (...rows) => modelRows(...rows), load: () => load(),
  });
  const director = window.JarvisStudioDirector({
    $, t, tr, esc, confirm, post, api, doing, panel, problem, url, state, show: (id) => show(id), load: () => load(),
  });
  const TABS = { director: "stTabDirector", pictures: "stTabPictures", video: "stTabVideo", sound: "stTabSound" };

  // ------------------------------------------------------------------ the frame
  function mount() {
    const root = $("studioSectionRoot");
    if (!root || state.mounted) return !!root;
    root.innerHTML = `<div id="stEngine"></div><div class="studio-grid">
      <div class="studio-side">
        <div class="studio-tabs" role="group">${Object.entries(TABS).map(([tab, name]) => `<button class="hud-btn" type="button" data-tab="${tab}">${esc(t(name))}</button>`).join("")}</div>
        <div data-for="director">${director.html()}</div>
        <div class="studio-side" data-for="video">${video.html()}</div>
        <div class="studio-side" data-for="sound">${sound.html()}</div>
        <div data-for="pictures">${panel("stNew", "", `<form class="stack-form" id="stNewForm">
          <textarea class="hud-input" id="stPromptInput" rows="4" dir="auto" required maxlength="4000" placeholder="${esc(t("stPrompt"))}" aria-label="${esc(t("stPrompt"))}"></textarea>
          <div class="studio-fields">
            <label class="field">${esc(t("stStyle"))}<select class="hud-select" id="stStyleInput"><option value="">${esc(t("stFree"))}</option>${options(state.data.styles, (s) => t(`stS_${s}`))}</select></label>
            <label class="field">${esc(t("stShape"))}<select class="hud-select" id="stShapeInput">${options(state.data.shapes, (s) => t(`stH_${s}`))}</select></label>
            <label class="field">${esc(t("stModel"))}<select class="hud-select" id="stModelInput"></select></label>
            <label class="field">${esc(t("stSize"))}<select class="hud-select" id="stSizeInput"></select></label>
          </div>
          <div class="form-row-end"><label class="hud-btn studio-file">${esc(t("stBring"))}<input type="file" id="stBringInput" accept="image/png,image/jpeg,image/webp,image/bmp"></label>
            <button class="hud-btn primary" type="submit">${esc(t("stDraw"))}</button></div></form>`)}</div>
        <div id="stJobs"></div>
        <div data-for="sound">${sound.modelsHtml()}</div>
        <div data-for="pictures video">${panel("stModels", `<button class="hud-btn sm" type="button" id="stAddBtn">${esc(t("stAdd"))}</button>`, `<div id="stModels"></div><form class="stack-form hidden studio-card-form" id="stCardForm"></form>`)}</div>
      </div>
      <div class="studio-main">
        <div data-for="director">${director.listHtml()}</div>
        <div data-for="sound">${sound.listHtml()}</div>
        <div id="stViewer"></div>
        ${panel("stPictures", "", `<div class="studio-shots" id="stPictures"></div>`)}
      </div></div>`;
    state.mounted = true;
    video.wire();
    sound.wire();
    director.wire();
    root.querySelectorAll("[data-tab]").forEach((b) => b.addEventListener("click", () => { state.tab = b.dataset.tab; showTab(); video.render(); }));
    showTab();
    $("stModelInput").addEventListener("change", fillSizes);
    $("stNewForm").addEventListener("submit", (e) => {
      e.preventDefault();
      doing(e.submitter, async () => {
        await post("/api/studio/make", {
          prompt: $("stPromptInput").value.trim(), style: $("stStyleInput").value, shape: $("stShapeInput").value,
          model: $("stModelInput").value, size: Number($("stSizeInput").value) || null,
        });
        await load();
      });
    });
    $("stBringInput").addEventListener("change", (e) => {
      const file = e.target.files[0];
      e.target.value = "";
      if (file) bring(file);
    });
    $("stAddBtn").addEventListener("click", () => cardForm(null));
    return true;
  }

  function showTab() {
    document.querySelectorAll("#studioSectionRoot [data-tab]").forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.tab === state.tab)));
    document.querySelectorAll("#studioSectionRoot [data-for]").forEach((box) => { box.hidden = !box.dataset.for.split(" ").includes(state.tab); });
  }

  function bring(file) {
    const reader = new FileReader();
    reader.onload = () => doing(null, async () => {
      const picture = await post("/api/studio/bring", { data: reader.result });
      state.picture = picture.id;
      await load();
    });
    reader.readAsDataURL(file);
  }

  // ------------------------------------------------------------------ new picture
  function sizesOf(card, select) {
    if (!card) { select.innerHTML = ""; return; }
    const sizes = [...new Set([card.size, ...SIZES.filter((s) => s <= card.max_size), card.max_size])].sort((a, b) => a - b);
    select.innerHTML = options(sizes, String, card.size);
  }
  const fillSizes = () => sizesOf(state.data.models.find((m) => m.id === $("stModelInput").value), $("stSizeInput"));

  function fillModels() {
    const select = $("stModelInput");
    const key = JSON.stringify([state.data.models, state.data.chosen]);
    if (select.dataset.key === key) return;
    select.dataset.key = key;
    select.innerHTML = options(modelsFor("create").map((m) => m.id), (id) => state.data.models.find((m) => m.id === id).name, state.data.chosen.create);
    fillSizes();
  }

  // ------------------------------------------------------------------ jobs
  const stageOf = (j) => (j.stage === "sampling" && ["music", "effect"].includes(j.work) ? "stMakingSound" : STAGES[j.stage] || "stStarting");

  function renderJobs() {
    const jobs = state.data.jobs.filter((j) => ["waiting", "working", "failed"].includes(j.state)).slice(0, 8);
    const rows = jobs.map((j) => {
      const seconds = j.started ? Math.max(0, Date.now() / 1000 - j.started) : 0;
      let text = t("stWaiting");
      let bar = "";
      if (j.state === "working") {
        const counted = ["sampling", "composing"].includes(j.stage) && j.total ? ` ${j.done ?? 0}/${j.total}` : "";
        text = `${t(stageOf(j))}${counted} · ${clock(seconds)}${j.expected ? ` · ${tr("stUsual", { m: clock(j.expected) })}` : ""}`;
        bar = j.expected ? `<progress class="studio-bar" max="100" value="${Math.min(97, (seconds / j.expected) * 100)}"></progress>` : `<progress class="studio-bar"></progress>`;
      } else if (j.state === "failed") {
        text = `${t("stFailed")}: ${problem(j.error)}`;
      }
      return `<div class="row-card"><div class="row-main"><div class="row-title" dir="auto">${esc(j.prompt || t("stFilm"))}</div>
          <div class="row-sub ${j.state === "failed" ? "err" : ""}" dir="auto">${esc(text)}</div>${bar}</div>
          ${j.state === "failed" ? "" : `<button class="hud-btn sm danger" type="button" data-stop="${esc(j.id)}">${esc(t("stStop"))}</button>`}</div>`;
    }).join("");
    $("stJobs").innerHTML = rows ? panel("stJobs", "", `<div class="list-stack" role="status">${rows}</div>`) : "";
    $("stJobs").querySelectorAll("[data-stop]").forEach((b) => b.addEventListener("click", () => doing(b, () => post(`/api/studio/cancel/${encodeURIComponent(b.dataset.stop)}`))));
  }

  // ------------------------------------------------------------------ pictures
  const nameOf = (p) => p.prompt || t(p.video ? "stFilm" : "stMine");
  const videoUrl = (id) => `/api/studio/videos/${encodeURIComponent(id)}`;

  function renderPictures() {
    const box = $("stPictures");
    box.innerHTML = state.data.pictures.map((p) => `<div class="studio-cell ${p.video ? "is-video" : ""}"><button class="studio-shot" type="button" data-picture="${esc(p.id)}" aria-pressed="${p.id === state.picture}" title="${esc(nameOf(p))}">
      <img src="${esc(url(p.id))}" alt="${esc(nameOf(p))}" loading="lazy"></button><button class="studio-add" type="button" data-add="${esc(p.id)}" hidden>+</button></div>`).join("") || `<div class="muted">${esc(t("stNone"))}</div>`;
    box.querySelectorAll("[data-picture]").forEach((b) => b.addEventListener("click", () => {
      show(b.dataset.picture);
      $("stViewer").scrollIntoView({ block: "nearest" });
    }));
  }

  function show(id) {
    state.picture = id;
    renderViewer();
    video.render();
    sound.render();
    document.querySelectorAll("#stPictures [data-picture]").forEach((b) => b.setAttribute("aria-pressed", String(b.dataset.picture === id)));
  }

  function renderViewer() {
    const box = $("stViewer");
    const p = picked();
    if (!p) { box.innerHTML = ""; box.dataset.id = ""; return; }
    // Paint and a half-written wish survive a refresh.
    if (box.dataset.id === p.id) return;
    box.dataset.id = p.id;
    state.painted = false;
    const parent = state.data.pictures.find((o) => o.id === p.parent);
    const editors = p.video ? [] : modelsFor("edit");
    const about = [`${p.width}×${p.height}`, p.video ? `${p.video.length.toFixed(1)} s` : "", p.model, p.seconds ? clock(p.seconds) : ""].filter(Boolean).join(" · ");
    box.innerHTML = panel(p.video ? "stVideo" : "stPicture", `<span class="feed-tag" dir="ltr">${esc(about)}</span>`, `
      <div class="studio-stage" id="stStage">${p.video ? `<video src="${esc(videoUrl(p.id))}" poster="${esc(url(p.id))}" controls loop playsinline preload="metadata"></video>` : ""}<img id="stImage" ${p.video ? "hidden" : ""} src="${esc(url(p.id))}" alt="${esc(nameOf(p))}" draggable="false"><canvas id="stPaint" ${p.video ? "hidden" : ""} width="${p.width}" height="${p.height}"></canvas></div>
      <p class="row-sub" dir="auto">${esc(nameOf(p))}</p>
      ${p.sent && p.sent !== p.prompt ? `<p class="row-sub studio-sent" dir="auto">${esc(tr("stSent", { s: p.sent }))}</p>` : ""}
      <div class="inline-form">
        ${parent && !p.video ? `<button class="hud-btn sm" type="button" id="stBeforeBtn">${esc(t("stBefore"))}</button><button class="hud-btn sm" type="button" id="stBackBtn">${esc(t("stBack"))}</button>` : ""}
        ${p.prompt && !p.parent && !(p.video && !p.model) ? `<button class="hud-btn sm" type="button" id="stAgainBtn">${esc(t("stAgain"))}</button>` : ""}
        <a class="hud-btn sm" href="${esc(p.video ? videoUrl(p.id) : url(p.id))}" download="jarvis-${esc(p.id)}.${p.video ? "mp4" : "png"}">${esc(t("stSave"))}</a>
        <button class="hud-btn sm danger" type="button" id="stDeleteBtn">${esc(t("stDelete"))}</button>
      </div>
      ${editors.length ? `<form class="stack-form studio-change" id="stChangeForm">
        <div class="studio-fields">
          <label class="field">${esc(t("stChange"))}<select class="hud-select" id="stKindInput">${options(Object.keys(CHANGES), (k) => t(`stK_${k}`))}</select></label>
          <label class="field">${esc(t("stModel"))}<select class="hud-select" id="stEditModelInput">${options(editors.map((m) => m.id), (id) => editors.find((m) => m.id === id).name, state.data.chosen.edit)}</select></label>
          <label class="field">${esc(t("stSize"))}<select class="hud-select" id="stEditSizeInput"></select></label>
        </div>
        <textarea class="hud-input" id="stWishInput" rows="2" dir="auto" maxlength="3500" placeholder="${esc(t("stWish"))}" aria-label="${esc(t("stWish"))}"></textarea>
        <div id="stMarkTools"><p class="row-sub">${esc(t("stMark"))}</p>
          <div class="inline-form"><label class="studio-brush">${esc(t("stBrush"))}<input type="range" id="stBrushInput" min="2" max="30" value="8"></label>
            <button class="hud-btn sm" type="button" id="stClearBtn">${esc(t("stClear"))}</button></div></div>
        <div class="form-row-end"><button class="hud-btn primary" type="submit">${esc(t("stApply"))}</button></div></form>` : ""}`);
    wireViewer(p, parent);
  }

  function wireViewer(p, parent) {
    const image = $("stImage");
    const before = $("stBeforeBtn");
    if (before) {
      const swap = (to) => () => { image.src = url(to); };
      before.addEventListener("pointerdown", swap(parent.id));
      for (const end of ["pointerup", "pointerleave", "pointercancel", "keyup", "blur"]) before.addEventListener(end, swap(p.id));
      before.addEventListener("keydown", (e) => { if (e.key === " " || e.key === "Enter") swap(parent.id)(); });
      $("stBackBtn").addEventListener("click", () => show(parent.id));
    }
    $("stAgainBtn")?.addEventListener("click", () => {
      state.tab = p.video ? "video" : "pictures";
      showTab();
      video.render();
      const input = $(p.video ? "stClipPrompt" : "stPromptInput");
      input.value = p.prompt;
      input.focus();
    });
    $("stDeleteBtn").addEventListener("click", async (e) => {
      const button = e.currentTarget;
      if (!await confirm({ title: t("stDelete"), body: t(p.video ? "stDeleteVideoQ" : "stDeleteQ"), danger: true, confirmLabel: t("stDelete") })) return;
      doing(button, async () => {
        await api(url(p.id), { method: "DELETE" });
        state.picture = p.parent || "";
        await load();
      });
    });
    const form = $("stChangeForm");
    if (!form) return;
    const canvas = $("stPaint");
    const kind = $("stKindInput");
    const fit = () => {
      const mark = CHANGES[kind.value].mark;
      $("stMarkTools").classList.toggle("hidden", !mark);
      canvas.classList.toggle("hidden", !mark);
    };
    kind.addEventListener("change", fit);
    fit();
    const sizes = () => sizesOf(state.data.models.find((m) => m.id === $("stEditModelInput").value), $("stEditSizeInput"));
    $("stEditModelInput").addEventListener("change", sizes);
    sizes();
    paintable(canvas);
    const wipe = () => { canvas.getContext("2d").clearRect(0, 0, canvas.width, canvas.height); state.painted = false; };
    $("stClearBtn").addEventListener("click", wipe);
    form.addEventListener("submit", (e) => {
      e.preventDefault();
      const wish = $("stWishInput").value.trim();
      if (!wish) { toast(t("stNeedWish"), "err"); $("stWishInput").focus(); return; }
      const change = CHANGES[kind.value];
      doing(e.submitter, async () => {
        await post("/api/studio/make", {
          prompt: change.wish(wish), picture: p.id, whole: change.whole, model: $("stEditModelInput").value,
          size: Number($("stEditSizeInput").value) || null, mask: change.mark && state.painted ? maskOf(canvas) : "",
        });
        // Sent: nothing here is unfinished work now, so the result may take its place.
        $("stWishInput").value = "";
        wipe();
        await load();
      });
    });
  }

  /** Paint on the picture with a mouse, a pen or a finger. */
  function paintable(canvas) {
    const pen = canvas.getContext("2d");
    let last = null;
    const at = (e) => {
      const box = canvas.getBoundingClientRect();
      return { x: ((e.clientX - box.left) / box.width) * canvas.width, y: ((e.clientY - box.top) / box.height) * canvas.height };
    };
    const stroke = (from, to) => {
      pen.strokeStyle = "rgb(34, 211, 238)";
      pen.lineCap = "round";
      pen.lineWidth = (Number($("stBrushInput").value) / 100) * Math.max(canvas.width, canvas.height);
      pen.beginPath();
      pen.moveTo(from.x, from.y);
      pen.lineTo(to.x + 0.01, to.y);
      pen.stroke();
      state.painted = true;
    };
    canvas.addEventListener("pointerdown", (e) => {
      if (e.button) return;
      canvas.setPointerCapture(e.pointerId);
      last = at(e);
      stroke(last, last);
    });
    canvas.addEventListener("pointermove", (e) => {
      if (!last) return;
      const now = at(e);
      stroke(last, now);
      last = now;
    });
    for (const end of ["pointerup", "pointercancel"]) canvas.addEventListener(end, () => { last = null; });
  }

  /** The paint as the server wants it: white on black. */
  function maskOf(canvas) {
    const mask = document.createElement("canvas");
    [mask.width, mask.height] = [canvas.width, canvas.height];
    const pen = mask.getContext("2d");
    pen.drawImage(canvas, 0, 0);
    pen.globalCompositeOperation = "source-in";
    pen.fillStyle = "#fff";
    pen.fillRect(0, 0, mask.width, mask.height);
    pen.globalCompositeOperation = "destination-over";
    pen.fillStyle = "#000";
    pen.fillRect(0, 0, mask.width, mask.height);
    return mask.toDataURL("image/png");
  }

  // ------------------------------------------------------------------ models
  function renderModels() {
    const box = $("stModels");
    const { models, chosen, folder } = state.data;
    const choice = (work, label) => `<label class="field">${esc(t(label))}<select class="hud-select" data-work="${work}">${options(modelsFor(work).map((m) => m.id), (id) => models.find((m) => m.id === id).name, chosen[work])}</select></label>`;
    box.innerHTML = `<p class="row-sub desk-hint" dir="auto">${esc(tr("stModelsHint", { p: folder }))}</p>
      <div class="studio-fields">${choice("create", "stCreates")}${choice("edit", "stEdits")}${choice("video", "stVideos")}</div>
      <div class="list-stack desk-gap"></div>`;
    modelRows(box, models, "/api/studio/models", cardForm);
  }

  /** The cards in the box's list, and what its choices and buttons do; for pictures' and sounds' alike. */
  function modelRows(box, models, path, edit) {
    box.querySelector(".list-stack").innerHTML = models.map((m) => `<div class="row-card"><div class="row-main">
          <div class="row-title" dir="auto">${esc(m.name)}</div>
          ${m.missing.length ? `<div class="row-sub err" dir="auto">${esc(tr("stFilesMissing", { f: m.missing.join(t("stComma")) }))}</div>` : ""}</div>
          <div class="row-actions"><button class="hud-btn sm" type="button" data-card="${esc(m.id)}">${esc(t("stEditCard"))}</button>
          ${m.mine ? `<button class="hud-btn sm danger" type="button" data-forget="${esc(m.id)}" aria-label="${esc(`${t("stDelete")}: ${m.name}`)}">✕</button>` : ""}</div></div>`).join("");
    box.querySelectorAll("[data-work]").forEach((s) => s.addEventListener("change", () => doing(s, async () => {
      await post("/api/studio/choose", { work: s.dataset.work, model: s.value });
      await load();
      refreshEditor();
    })));
    box.querySelectorAll("[data-card]").forEach((b) => b.addEventListener("click", () => edit(models.find((m) => m.id === b.dataset.card))));
    box.querySelectorAll("[data-forget]").forEach((b) => b.addEventListener("click", async () => {
      const card = models.find((m) => m.id === b.dataset.forget);
      if (!await confirm({ title: t("stDelete"), body: tr("stForgetQ", { n: card.name }), danger: true, confirmLabel: t("stDelete") })) return;
      doing(b, async () => { await api(`${path}/${encodeURIComponent(card.id)}`, { method: "DELETE" }); await load(); });
    }));
  }

  /** The open picture offers the models there are now, unless work on it has begun. */
  function refreshEditor() {
    if (state.painted || $("stWishInput")?.value.trim()) return;
    $("stViewer").dataset.id = "";
    renderViewer();
  }

  const number = (name, label, value, min, max, step) => `<label class="field">${esc(t(label))}<input class="hud-input" name="${name}" type="number" required min="${min}" max="${max}" step="${step}" value="${esc(value)}"></label>`;
  const idFrom = (name) => name.toLowerCase().replace(/[^a-z0-9._-]+/g, "-").replace(/^-+|-+$/g, "") || `model-${Date.now()}`;

  function cardForm(card) {
    const form = $("stCardForm");
    const c = card || { id: "", name: "", files: {}, steps: 20, cfg: 1, size: 512, max_size: 1024, edits: false, memory_gb: 4 };
    const clips = c.video || { fps: 16, frames: 17, max_frames: 81, from_picture: false };
    const whole = "model" in c.files;
    const parts = state.data.parts.filter((p) => p !== "model" && p !== "diffusion-model");
    // A file that is missing or lies elsewhere stays in its list.
    const files = [...new Set([...state.data.files, ...Object.values(c.files)])];
    const file = (part, value) => `<select class="hud-select" data-part="${part}" dir="ltr"><option value="">${esc(t(part === "main" ? "stMain" : "stNoFile"))}</option>${options(files, String, value)}</select>`;
    form.innerHTML = `
      <label class="field">${esc(t("stName"))}<input class="hud-input" name="name" dir="auto" required maxlength="60" value="${esc(c.name)}"></label>
      <label class="field">${esc(t("stMain"))}${file("main", c.files["diffusion-model"] || c.files.model || "")}</label>
      <label class="checkbox-field"><input type="checkbox" name="whole" ${whole ? "checked" : ""}> ${esc(t("stAllInOne"))}</label>
      ${parts.map((p) => `<label class="field">${esc(t(`stP_${p}`))}${file(p, c.files[p] || "")}</label>`).join("")}
      <div class="studio-fields">${number("steps", "stSteps", c.steps, 1, 100, 1)}${number("cfg", "stCfg", c.cfg, 0, 30, 0.1)}
        ${number("size", "stUsualSize", c.size, 256, 2048, 16)}${number("max_size", "stMaxSize", c.max_size, 256, 2048, 16)}${number("memory_gb", "stMemory", c.memory_gb, 0.5, 512, 0.5)}</div>
      <label class="checkbox-field"><input type="checkbox" name="edits" ${c.edits ? "checked" : ""}> ${esc(t("stCanEdit"))}</label>
      <label class="field">${esc(t("stSampler"))}<input class="hud-input" name="sampler" dir="ltr" maxlength="40" placeholder="euler" value="${esc(c.sampler || "")}"></label>
      <label class="field">${esc(t("stSigmas"))}<input class="hud-input" name="sigmas" dir="ltr" maxlength="400" placeholder="1.0, 0.757, 0.522, 0.0" value="${esc((c.sigmas || []).join(", "))}"></label>
      <label class="field">${esc(t("stNegative"))}<input class="hud-input" name="negative" dir="ltr" maxlength="1000" value="${esc(c.negative || "")}"></label>
      <label class="checkbox-field"><input type="checkbox" name="video" ${c.video ? "checked" : ""}> ${esc(t("stIsVideo"))}</label>
      <fieldset class="studio-clips" id="stCardClips"><div class="studio-fields">${number("fps", "stFps", clips.fps, 1, 60, 1)}${number("frames", "stFrames", clips.frames, 5, 1000, 1)}${number("max_frames", "stMaxFrames", clips.max_frames, 5, 1000, 1)}${number("grid", "stGrid", clips.grid || 16, 16, 64, 16)}
        <label class="field">${esc(t("stFlowShift"))}<input class="hud-input" name="flow_shift" type="number" min="0" max="30" step="0.1" value="${esc(clips.flow_shift ?? "")}"></label></div>
        <label class="checkbox-field"><input type="checkbox" name="from_picture" ${clips.from_picture ? "checked" : ""}> ${esc(t("stFromPicture"))}</label></fieldset>
      <div class="form-row-end"><button class="hud-btn" type="button" id="stCardClose">${esc(t("stClose"))}</button><button class="hud-btn primary" type="submit">${esc(t("stKeep"))}</button></div>`;
    form.classList.remove("hidden");
    form.elements.name.focus();
    const fitClips = () => { $("stCardClips").hidden = $("stCardClips").disabled = !form.elements.video.checked; };
    form.elements.video.addEventListener("change", fitClips);
    fitClips();
    $("stCardClose").addEventListener("click", () => form.classList.add("hidden"));
    form.onsubmit = (e) => {
      e.preventDefault();
      const value = (name) => form.elements[name].value;
      const chosen = {};
      form.querySelectorAll("[data-part]").forEach((s) => {
        if (s.value) chosen[s.dataset.part === "main" ? (form.elements.whole.checked ? "model" : "diffusion-model") : s.dataset.part] = s.value;
      });
      const id = c.id || idFrom(value("name"));
      doing(e.submitter, async () => {
        await post("/api/studio/models", {
          sampler: value("sampler").trim(), sigmas: value("sigmas").split(/[\s,،]+/).filter(Boolean).map(Number), id, name: value("name").trim(), files: chosen, edits: form.elements.edits.checked,
          negative: value("negative").trim(),
          video: form.elements.video.checked ? {
            fps: Number(value("fps")), frames: Number(value("frames")), max_frames: Number(value("max_frames")), grid: Number(value("grid")),
            from_picture: form.elements.from_picture.checked, flow_shift: value("flow_shift") === "" ? null : Number(value("flow_shift")),
          } : null,
          steps: Number(value("steps")), cfg: Number(value("cfg")), size: Number(value("size")), max_size: Number(value("max_size")), memory_gb: Number(value("memory_gb")),
        });
        form.classList.add("hidden");
        toast(t("stKept"));
        await load();
        refreshEditor();
      });
    };
  }

  // ------------------------------------------------------------------ loading
  async function load() {
    let data;
    try { data = await api("/api/studio"); }
    catch (err) { const root = $("studioSectionRoot"); if (root && !state.mounted) root.innerHTML = `<div class="err">${esc(problem(err.message))}</div>`; return; }
    state.data = data;
    if (!mount()) return;
    if (!picked()) state.picture = data.pictures[0]?.id || "";
    $("stEngine").innerHTML = data.installed ? "" : `<div class="row-card"><div class="row-sub err" dir="auto">${esc(tr("stMissingEngine", { p: data.engine }))}</div></div>`;
    fillModels();
    renderJobs();
    renderViewer();
    renderPictures();
    video.render();
    sound.render();
    director.render();
    renderModels();
  }

  function onViewChange(name) {
    state.open = name === "studio";
    clearInterval(state.timer);
    // The seconds of the picture being drawn.
    if (state.open) state.timer = setInterval(() => { if (!document.hidden && state.mounted && state.data.jobs.some((j) => j.state === "working")) renderJobs(); }, 1000);
  }

  function handleEvent(m) {
    if (m?.type === "studio" && state.data) {
      const jobs = state.data.jobs;
      const at = jobs.findIndex((j) => j.id === m.job.id);
      if (at < 0) jobs.unshift(m.job); else jobs[at] = m.job;
      if (state.open && state.mounted) renderJobs();
    } else if (m?.type === "studio_project" && state.data) {
      director.told(m.project);
    } else if (m?.type === "studio_part") {
      if (state.open) load();
    } else if (m?.type === "studio_done") {
      toast(t(m.sound ? "stSoundReady" : m.picture.video ? "stVideoReady" : "stReady"));
      if (!state.open) return;
      if (m.sound) { load(); return; }
      // The new picture is shown, unless you are at work on another.
      if (!state.painted && !($("stWishInput")?.value.trim() && m.picture.parent !== state.picture)) state.picture = m.picture.id;
      load();
    }
  }

  window.addEventListener("jarvis:lang", () => {
    if (!state.mounted) return;
    state.mounted = false;
    if (state.open) load();
  });

  window.JarvisStudio = { open: load, onViewChange, handleEvent };
})();
