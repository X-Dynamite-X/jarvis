//! Which tool schemas a model gets. API models get all of them; local models (Ollama)
//! get the lean "core" set, trimmed to the tools whose bilingual hints match the request,
//! and none for small talk — a long tool list makes a small local model crawl.

use regex::Regex;

use super::Tool;
use crate::textsim::normalize_ar;

pub const CORE_TOOLS: &[&str] = &["active_connections", "add_task", "android_files", "android_install", "android_screen", "android_status", "app_install", "app_search", "apply_council_patch", "arrange_windows", "battery_status", "bluetooth_scan", "break_reminder", "browser_click", "browser_open", "browser_read", "browser_type", "calculate", "calendar_add", "calendar_change", "calendar_events", "calendar_free", "camera_look", "clipboard_read", "clipboard_write", "close_window", "complete_task", "conversation_read", "convert_units", "currency_convert", "cve_lookup", "decode_data", "delete_file", "delete_mode", "disk_clean", "disk_report", "face_id", "fact_check", "file_ask", "files_batch", "film_direct", "film_make", "find_files", "focus_mode", "focus_window", "forget_memory", "game", "game_wiki", "gesture_control", "get_brightness", "get_time", "get_volume", "get_weather", "git_commit", "git_look", "guard", "hardware_status", "hash_data", "home_control", "home_devices", "image_change", "image_edit", "image_generate", "image_look", "inbox_check", "inbox_sort", "ip_lookup", "kill_process", "lan_devices", "list_agents", "list_available_models", "list_checkpoints", "list_dir", "list_modes", "list_monitors", "list_processes", "list_reminders", "list_tasks", "list_windows", "lock_screen", "make_document", "make_sheet", "make_slides", "market_price", "media_control", "media_convert", "meeting_list", "meeting_start", "meeting_stop", "meeting_transcribe", "memory_explain", "memory_explore", "memory_path", "message_agent", "message_person", "mute_audio", "network_info", "note_delete", "note_read", "note_save", "notify", "open_app", "open_in_jarvis", "open_url", "open_with", "organize_memory", "password_strength", "pointed_window", "port_scan", "power", "power_profile", "prayer_times", "press_keys", "read_file", "recall", "remember", "remind_me", "remove_reminder", "research_cancel", "research_start", "research_status", "run_council", "run_mode", "run_shell", "save_mode", "screen_copy_region", "screen_crop", "screen_draw", "screen_look", "screen_point", "screen_recent_text", "screen_region", "screen_translate", "screenshot", "search_conversations", "search_text", "security_audit", "set_assistant_name", "set_brightness", "set_dialect", "set_incognito", "set_language", "set_permission_mode", "set_persona", "set_proactive", "set_radio", "set_timer", "set_user_gender", "set_user_name", "set_voice", "set_volume", "site_certificate", "sound_make", "spawn_agent", "speed_test", "spotify_play", "start_task", "stop_agent", "studio", "switch_model", "system_info", "task_answer", "task_control", "task_status", "teach_mode", "type_text", "ui_click_at", "ui_goal", "ui_list", "ui_run", "undo_last_change", "undo_setting", "video_generate", "video_sound", "video_summary", "voice_status", "watch_add", "watch_downloads", "watch_list", "watch_remove", "web_fetch", "web_search", "wikipedia", "world_time", "write_file"];
pub const VOICE_TOOLS: &[&str] = &["active_connections", "add_task", "android_files", "android_install", "android_screen", "android_status", "app_install", "app_search", "apply_council_patch", "arrange_windows", "battery_status", "bluetooth_scan", "break_reminder", "browser_click", "browser_open", "browser_read", "browser_type", "calculate", "calendar_add", "calendar_change", "calendar_events", "calendar_free", "camera_look", "clipboard_read", "clipboard_write", "close_window", "complete_task", "conversation_read", "convert_units", "currency_convert", "cve_lookup", "delete_file", "delete_mode", "disk_clean", "disk_report", "face_id", "fact_check", "file_ask", "files_batch", "film_direct", "film_make", "focus_mode", "focus_window", "game", "game_wiki", "gesture_control", "get_brightness", "get_time", "get_volume", "get_weather", "git_commit", "git_look", "guard", "hardware_status", "home_control", "home_devices", "image_change", "image_edit", "image_generate", "image_look", "inbox_check", "inbox_sort", "ip_lookup", "lan_devices", "list_agents", "list_available_models", "list_checkpoints", "list_dir", "list_modes", "list_monitors", "list_reminders", "list_tasks", "list_windows", "lock_screen", "make_document", "make_sheet", "make_slides", "market_price", "media_control", "media_convert", "meeting_list", "meeting_start", "meeting_stop", "meeting_transcribe", "memory_explore", "message_agent", "message_person", "mute_audio", "network_info", "note_delete", "note_read", "note_save", "notify", "open_app", "open_in_jarvis", "open_url", "open_with", "organize_memory", "password_strength", "pointed_window", "port_scan", "power", "power_profile", "prayer_times", "press_keys", "read_file", "recall", "remember", "remind_me", "remove_reminder", "research_cancel", "research_start", "research_status", "run_council", "run_mode", "run_shell", "save_mode", "screen_copy_region", "screen_crop", "screen_draw", "screen_look", "screen_point", "screen_recent_text", "screen_region", "screen_translate", "screenshot", "search_conversations", "security_audit", "set_assistant_name", "set_brightness", "set_dialect", "set_incognito", "set_language", "set_permission_mode", "set_persona", "set_proactive", "set_radio", "set_timer", "set_user_gender", "set_user_name", "set_voice", "set_volume", "site_certificate", "sound_make", "spawn_agent", "speed_test", "spotify_play", "start_task", "stop_agent", "studio", "switch_model", "system_info", "task_answer", "task_control", "task_status", "teach_mode", "type_text", "ui_click_at", "ui_goal", "ui_list", "ui_run", "undo_last_change", "undo_setting", "video_generate", "video_sound", "video_summary", "voice_status", "watch_add", "watch_downloads", "watch_list", "watch_remove", "web_fetch", "web_search", "wikipedia", "world_time", "write_file"];
pub const TOOL_HINTS: &[(&str, &[&str])] = &[
    ("get_time", &["time", "clock", "date", "وقت", "الساعة", "التاريخ", "تاريخ", "اليوم"]),
    ("system_info", &["system", "cpu", "ram", "disk", "uptime", "memory usage", "النظام", "المعالج", "القرص", "الرام", "الذاكرة"]),
    ("get_volume", &["volume", "sound", "مستوى", "الصوت", "صوت"]),
    ("set_volume", &["volume", "louder", "quieter", "raise", "lower", "الصوت", "مستوى", "ارفع", "اخفض", "اضبط"]),
    ("mute_audio", &["mute", "unmute", "كتم", "صامت", "الغاء الكتم"]),
    ("media_control", &["play", "pause", "music", "song", "next", "previous", "media", "شغل", "موسيقى", "أغنية", "اغنية", "التالي", "السابق", "أوقف", "ايقاف"]),
    ("open_in_jarvis", &["جارفيس", "jarvis", "داخل", "inside", "هنا"]),
    ("open_with", &["open", "افتح", "في", "with", "folder", "مجلد", "ملف", "file", "vscode", "code", "vlc"]),
    ("spotify_play", &["spotify", "سبوتيفاي", "song", "music", "play", "أغنية", "اغنية", "شغل", "موسيقى", "ألبوم", "البوم"]),
    ("open_app", &["open", "launch", "app", "application", "browser", "firefox", "chrome", "terminal", "افتح", "شغل", "تطبيق", "المتصفح", "متصفح", "فايرفوكس", "كروم", "الطرفية", "الحاسبة"]),
    ("telegram_send", &["telegram", "تيليجرام", "تليجرام", "تلغرام", "تيلغرام", "على الهاتف", "على جوالي", "على تلفوني", "ابعثلي", "ارسل لي"]),
    ("image_generate", &["draw", "picture of", "image of", "generate", "illustration", "logo", "ارسم", "إرسم", "رسمة", "صورة ل", "أنشئ صورة", "انشئ صورة", "اعمل صورة", "اعملي صورة", "ولّد", "ولد صورة", "صمم", "صمّم", "شعار"]),
    ("image_change", &["change the picture", "edit the picture", "in the picture", "in the image", "remove the", "replace the", "background", "عدل الصورة", "عدّل الصورة", "تعديل الصورة", "غير لون", "غيّر لون", "بالصورة", "في الصورة", "من الصورة", "الخلفية", "استبدل"]),
    ("video_generate", &["make a video", "create a video", "generate a video", "video clip", "فيديو", "فديو", "مقطع", "كليب"]),
    ("film_make", &["film from", "slideshow", "animate", "montage", "join the clips", "فيلم من الصور", "فيلم من صور", "مونتاج", "حرك الصورة", "حرّك الصورة", "فيديو من الصور", "فيديو من صور", "ادمج المقاطع", "عرض صور"]),
    ("film_direct", &["film", "movie", "short film", "documentary", "story video", "make a video", "advert", "فيلم", "فلم", "وثائقي", "فيديو", "فديو", "قصة مصورة", "إعلان", "اعلان", "اللقطة", "لقطة", "لقطات", "المخرج", "كمل الفيلم", "أكمل الفيلم"]),
    ("sound_make", &["make music", "compose", "song about", "sound effect", "narrate", "narration", "read aloud", "ألّف", "لحّن", "لحن", "أغنية عن", "اغنية عن", "اصنع موسيقى", "أنشئ موسيقى", "انشئ موسيقى", "اعمل موسيقى", "مؤثر صوتي", "مؤثرات", "صوت ل", "تعليق صوتي", "اقرأ النص"]),
    ("video_sound", &["sound to the video", "music to the video", "soundtrack", "voice over", "صوت للفيديو", "موسيقى للفيديو", "على الفيديو", "صوت إلى الفيديو", "موسيقى تصويرية", "للفيلم"]),
    ("studio", &["studio", "image model", "الاستوديو", "استوديو", "ستوديو", "نموذج الصور", "موديل الصور", "الصورة جاهزة", "أوقف الرسم", "اوقف الرسم"]),
    ("game", &["game", "godot", "platformer", "لعبة", "اللعبة", "لعبه", "ألعاب", "العاب", "الألعاب", "الالعاب", "جودو", "غودو"]),
    ("open_url", &["url", "website", "site", "link", "browser", "رابط", "موقع", "ويب", "انترنت"]),
    ("screenshot", &["screenshot", "capture", "لقطة", "سكرين", "صورة", "الشاشة"]),
    ("lock_screen", &["lock", "قفل", "اقفل", "أقفل"]),
    ("power", &["shutdown", "reboot", "restart", "sleep", "power off", "اطفئ", "أطفئ", "اطفاء", "إطفاء", "اعادة تشغيل", "إعادة تشغيل", "سبات", "ايقاف النظام"]),
    ("set_timer", &["timer", "remind", "reminder", "مؤقت", "ذكرني", "تذكير", "دقيقة", "دقائق", "ثانية", "ثواني", "alarm", "wake me", "منبه", "نبهني", "نبّهني", "أيقظني", "ايقظني", "صحيني"]),
    ("notify", &["notify", "notification", "إشعار", "اشعار", "تنبيه", "أخبر", "اخبر"]),
    ("clipboard_read", &["clipboard", "paste", "الحافظة", "لصق"]),
    ("clipboard_write", &["clipboard", "copy", "انسخ", "الحافظة", "نسخ"]),
    ("type_text", &["type", "typing", "اكتب", "كتابة", "نص"]),
    ("press_keys", &["press", "hotkey", "shortcut", "key", "اضغط", "مفتاح", "اختصار", "مفاتيح"]),
    ("list_windows", &["windows", "النوافذ", "نوافذ"]),
    ("focus_window", &["focus", "switch", "window", "ركز", "بدل", "نافذة"]),
    ("close_window", &["close", "اغلق", "أغلق", "اغلاق", "إغلاق", "النافذة"]),
    ("read_file", &["read", "cat", "file", "اقرأ", "اقرا", "قراءة", "الملف", "ملف", "محتوى"]),
    ("write_file", &["write", "save", "create", "append", "اكتب", "احفظ", "حفظ", "أنشئ", "انشئ", "عدل", "عدّل", "الملف", "ملف"]),
    ("delete_file", &["delete", "remove", "trash", "احذف", "حذف", "امسح", "مسح", "إزالة", "ازالة"]),
    ("list_dir", &["list", "directory", "folder", "ls", "contents", "اعرض", "قائمة", "مجلد", "المجلد", "مجلدات", "الملفات"]),
    ("find_files", &["find", "locate", "ابحث", "بحث", "وجد", "اعثر", "ملفات"]),
    ("search_text", &["grep", "search inside", "search text", "ابحث في", "نص", "داخل"]),
    ("run_shell", &["shell", "terminal", "command", "bash", "نفذ", "نفّذ", "أمر", "امر", "الطرفية"]),
    ("kill_process", &["kill", "process", "أنه", "انه", "اقتل", "عملية"]),
    ("list_processes", &["processes", "process list", "العمليات", "المهام"]),
    ("remember", &["remember", "memorize", "تذكر", "تذكّر", "احفظ", "سجل", "تسجيل"]),
    ("recall", &["recall", "memory", "تتذكر", "تتذكري", "ذاكرة", "ماذا تعرف"]),
    ("forget_memory", &["forget", "انسى", "أنسى", "احذف من الذاكرة"]),
    ("memory_explore", &["what do you know about", "tell me about", "who is", "memory", "تعرف عن", "ماذا تعرف", "شو بتعرف", "من هو", "من هي", "ذاكرة", "ذاكرتك", "تتذكر"]),
    ("memory_explain", &["everything about", "who is", "كل شيء عن", "كل ما تعرفه عن", "من هو", "من هي"]),
    ("memory_path", &["connected", "relation between", "how is", "related to", "العلاقة بين", "علاقة", "مرتبط", "صلة"]),
    ("conversation_read", &["that conversation", "conv_", "we talked", "المحادثة", "محادثة", "تحدثنا", "ناقشنا", "حكينا"]),
    ("search_conversations", &["previous conversation", "earlier chat", "what did we discuss", "المحادثات السابقة", "محادثة سابقة", "تحدثنا", "ناقشنا"]),
    ("get_brightness", &["brightness", "screen brightness", "سطوع", "السطوع", "إضاءة", "اضاءة"]),
    ("set_brightness", &["brightness", "brighter", "dimmer", "سطوع", "السطوع", "إضاءة", "اضاءة"]),
    ("get_weather", &["weather", "temperature", "forecast", "طقس", "الطقس", "الجو", "حرارة", "مطر"]),
    ("web_fetch", &["fetch", "http://", "https://", "اقرأ رابط", "محتوى الرابط"]),
    ("web_search", &["search web", "search the web", "search online", "google", "online", "ابحث في الانترنت", "ابحث في الويب", "بحث ويب", "النت", "الإنترنت", "الانترنت", "الانترنيت", "أونلاين", "اونلاين", "جوجل", "غوغل"]),
    ("undo_last_change", &["undo", "revert", "roll back", "تراجع", "رجّع التعديل", "رجع التعديل", "ارجع التعديل", "استرجع الملف", "الغي التعديل", "ألغِ التعديل"]),
    ("list_checkpoints", &["checkpoint", "save point", "نقاط الحفظ", "نقطة حفظ", "نسخ الحفظ"]),
    ("research_start", &["research", "deep research", "report with sources", "بحث معمق", "بحث عميق", "ابحث بعمق", "تقرير بمراجع", "تقرير مع مصادر", "ابحث لي عن"]),
    ("browser_open", &["open the site", "open the page", "in the browser", "fill the form", "click", "افتح موقع", "افتح الموقع", "افتح صفحة", "بالمتصفح", "في المتصفح", "عبي النموذج", "املأ النموذج", "اضغط على"]),
    ("browser_read", &["the page", "الصفحة", "شو مكتوب", "اقرأ الصفحة"]),
    ("browser_click", &["click", "press the button", "اضغط", "كبس"]),
    ("browser_type", &["type", "fill", "write in", "اكتب في", "عبي", "املأ"]),
    ("research_status", &["research", "البحث", "بحث معمق", "نتيجة البحث", "خلص البحث"]),
    ("switch_model", &["switch model", "change model", "use model", "use claude", "use codex", "use agy", "use opencode", "local model", "بدل الموديل", "بدّل الموديل", "بدل إلى", "بدّل إلى", "حول إلى", "حوّل إلى", "غير الموديل", "غيّر الموديل", "استخدم موديل", "الموديل المحلي", "النموذج المحلي", "محلي", "كوديكس", "كلود", "أنتيجرافيتي", "انتيجرافيتي", "أوبن كود"]),
    ("organize_memory", &["memory", "archive", "restore", "الذاكرة", "ذاكرة", "أرشف", "ارشف"]),
    ("note_save", &["note", "notes", "write down", "ملاحظة", "ملاحظه", "سجل", "سجّل", "دوّن", "دون"]),
    ("note_read", &["note", "notes", "ملاحظة", "ملاحظه", "ملاحظات", "ملاحظاتي"]),
    ("note_delete", &["delete the note", "احذف الملاحظة", "امسح الملاحظة"]),
    ("remind_me", &["remind", "reminder", "ذكرني", "ذكّرني", "ذكريني", "ذكّريني", "فكرني", "فكّرني", "نبهني", "نبّهني", "تذكير"]),
    ("list_reminders", &["reminder", "reminders", "تذكيرات", "تذكيراتي", "التذكيرات"]),
    ("remove_reminder", &["reminder", "تذكير", "التذكير"]),
    ("run_mode", &["mode", "my usual", "وضع", "المعتاد"]),
    ("save_mode", &["mode", "وضع"]),
    ("teach_mode", &["teach", "learn this", "علمني", "تعلم", "تعلّم", "خلصت", "علمك", "أعلمك"]),
    ("list_modes", &["modes", "الأوضاع", "اوضاع", "أوضاعي"]),
    ("delete_mode", &["delete mode", "احذف وضع", "احذف الوضع"]),
    ("pointed_window", &["this window", "that window", "pointing at", "النافذة هذه", "هذه النافذة", "هذي النافذة", "هاي النافذة", "هذا الشباك", "اللي أشير", "التي أشير", "أشير إليها", "اشير اليها", "هذه", "هذي", "هاي"]),
    ("gesture_control", &["gesture", "gestures", "hand control", "hands", "camera control", "إيماءات", "الإيماءات", "ايماءات", "الايماءات", "إيماءة", "إشارات اليد", "اشارات اليد", "بيدي", "يدي", "حركة اليد", "حركات اليد", "التحكم باليد", "الكاميرا"]),
    ("focus_mode", &["focus", "do not disturb", "dnd", "تركيز", "التركيز", "لا تزعجني", "عدم الإزعاج", "عدم الازعاج"]),
    ("set_proactive", &["suggestions", "proactive", "gaming", "اقتراحات", "المبادرة", "الألعاب"]),
    ("game_wiki", &["game", "boss", "quest", "لعبة", "اللعبة", "باللعبة"]),
    ("calendar_events", &["calendar", "schedule", "meeting", "appointment", "free time", "تقويم", "التقويم", "مواعيد", "موعد", "مواعيدي", "اجتماع", "اجتماعات", "فاضي", "فاضية", "وقت فراغ", "جدولي", "أجندة", "اجندة"]),
    ("calendar_free", &["free time", "free slot", "فاضي", "فاضية", "وقت فراغ", "متى أنا فاضي", "متى فاضي"]),
    ("calendar_add", &["add to calendar", "add event", "book a meeting", "ضيف موعد", "أضف موعد", "اضف موعد", "حط موعد", "سجل موعد", "احجز"]),
    ("calendar_change", &["move the meeting", "cancel the meeting", "delete event", "أجل الموعد", "أجّل", "الغي الموعد", "ألغِ الموعد", "احذف الموعد", "انقل الموعد"]),
    ("inbox_check", &["email", "mail", "inbox", "gmail", "بريد", "البريد", "إيميل", "ايميل"]),
    ("inbox_sort", &["email", "inbox", "sort", "البريد", "ايميلاتي", "إيميلاتي"]),
    ("image_look", &["picture", "image", "photo", "صورة", "الصورة", "صوره"]),
    ("file_ask", &["pdf", "document", "word", "excel", "ملف", "المستند", "الملف"]),
    ("fact_check", &["fact check", "is it true", "verify", "هل صحيح", "تأكد", "تحقق", "صحة"]),
    ("start_task", &["task", "in the background", "step by step", "مهمة", "بالخلفية", "خطوة خطوة"]),
    ("task_status", &["task", "progress", "المهمة", "وين وصلت", "أين وصلت", "التقدم"]),
    ("task_control", &["task", "pause", "resume", "cancel", "المهمة", "أوقف", "وقف", "كمّل", "كمل", "ألغ", "الغ"]),
    ("task_answer", &["task", "answer", "المهمة", "جواب", "الجواب"]),
    ("make_document", &["word", "docx", "document", "report", "وورد", "مستند", "تقرير"]),
    ("make_slides", &["slides", "powerpoint", "pptx", "presentation", "شرائح", "بوربوينت", "عرض تقديمي"]),
    ("make_sheet", &["excel", "xlsx", "spreadsheet", "sheet", "اكسل", "إكسل", "جدول"]),
    ("image_edit", &["image", "photo", "picture", "resize", "compress", "صورة", "الصورة", "صغر", "صغّر", "ضغط"]),
    ("media_convert", &["video", "audio", "mp3", "mp4", "convert", "فيديو", "مقطع", "حوّل", "حول"]),
    ("watch_downloads", &["download", "downloads", "تنزيل", "التنزيلات", "تحميل"]),
    ("screen_translate", &["translate", "ترجم", "ترجمة", "ترجملي"]),
    ("screen_copy_region", &["copy", "clipboard", "انسخ", "نسخ", "الحافظة"]),
    ("screen_look", &["screen", "what do you see", "look at", "الشاشة", "شاشتي", "شو شايف", "ماذا ترى", "ايش تشوف"]),
    ("screen_draw", &["show me where", "where do i click", "circle", "point to", "highlight", "how do i", "وين اضغط", "وين أضغط", "أين أضغط", "اين اضغط", "وريني وين", "ورّيني", "دلني", "دلّني", "أشر على", "اشر على", "حوّط", "ضع دائرة", "ارسم دائرة", "ارسم سهم", "على الشاشة", "علمني كيف", "علّمني كيف", "امسح الرسم"]),
    ("screen_crop", &["zoom", "كبر", "كبّر", "جزء من الشاشة"]),
    ("screen_point", &["pointing", "what is this", "this thing", "أشير", "اشير", "المؤشر", "شو هاد", "شو هذا", "ما هذا", "ايش هذا"]),
    ("screen_region", &["select a region", "region", "حدد منطقة", "منطقة من الشاشة", "تحديد منطقة"]),
    ("screen_recent_text", &["text on the screen", "ocr", "نص الشاشة", "اقرأ الشاشة", "اقرا الشاشة"]),
    ("ui_list", &["button", "buttons", "menu", "زر", "الزر", "أزرار", "القائمة", "عناصر"]),
    ("ui_run", &["press", "click", "type in", "اضغط", "انقر", "اكبس", "اكتب في"]),
    ("ui_click_at", &["click at", "انقر عند"]),
    ("ui_goal", &["in the app", "inside the app", "داخل التطبيق", "في التطبيق", "بالتطبيق"]),
    ("arrange_windows", &["arrange", "side by side", "tile", "layout", "رتب النوافذ", "رتّب النوافذ", "ترتيب النوافذ", "جنب بعض", "النوافذ"]),
    ("list_monitors", &["monitor", "monitors", "displays", "الشاشات"]),
    ("app_search", &["install", "find an app", "program", "ثبت", "ثبّت", "تثبيت", "برنامج"]),
    ("app_install", &["install", "ثبت", "ثبّت", "تثبيت"]),
    ("set_incognito", &["incognito", "private mode", "off the record", "الخفي", "خفي", "متخفي"]),
    ("files_batch", &["move", "copy", "rename", "organize", "organise", "folder", "انقل", "نقل", "انسخ", "نسخ", "رتب", "رتّب", "ترتيب", "نظم", "نظّم", "مجلد"]),
    ("set_permission_mode", &["permission mode", "strict mode", "balanced mode", "full mode", "وضع الصلاحيات", "الصلاحيات"]),
    ("run_council", &["council", "debate", "critique project", "المجلس", "مجلس", "نقاش الوكلاء", "انقد المشروع"]),
    ("set_dialect", &["dialect", "accent", "speak syrian", "speak lebanese", "speak egyptian", "speak british", "speak american", "لهجة", "اللهجة", "احكي", "احكيلي", "تكلم", "تكلمي", "سوري", "لبناني", "أردني", "اردني", "مصري", "سعودي", "فصحى", "بريطاني", "أمريكي", "امريكي"]),
    ("set_voice", &["voice", "change voice", "male voice", "female voice", "الصوت", "صوت", "غير الصوت", "غيري الصوت", "صوت رجال", "صوت رجالي", "صوت بنت", "صوت نسائي"]),
    ("set_language", &["reply in", "answer in", "respond in", "speak english", "speak arabic", "in english", "in arabic", "language", "لغة", "اللغة", "بالعربي", "بالعربية", "بالانجليزي", "بالإنجليزي", "بالانجليزية", "بالإنجليزية"]),
    ("set_persona", &["persona", "personality", "شخصية", "الشخصية", "دلوعة", "شقية", "جريئة", "منحرفة", "مثيرة", "رسمي", "مهني"]),
    ("set_user_name", &["call me", "my name is", "ناديني", "سميني", "اسمي", "نادني"]),
    ("set_user_gender", &["i am a woman", "i am a man", "i'm a girl", "أنا بنت", "انا بنت", "أنا شب", "انا شب", "أنا رجل", "أنا أنثى", "أنا ذكر", "جنسي"]),
    ("set_assistant_name", &["your name", "rename you", "اسمك", "سميتك", "رح سميك"]),
    ("voice_status", &["voice status", "which voice", "أي صوت", "شو اللهجة", "إعدادات الصوت"]),
    ("spawn_agent", &["spawn agent", "parallel agent", "delegate", "شغل وكيل", "وكيل جديد", "وكلاء متوازيين"]),
    ("list_agents", &["list agents", "agent status", "حالة الوكلاء", "اعرض الوكلاء"]),
    ("message_agent", &["message agent", "tell agent", "راسل الوكيل", "أرسل للوكيل"]),
    ("stop_agent", &["stop agent", "cancel agent", "أوقف الوكيل", "الغ الوكيل"]),
    ("list_available_models", &["available models", "list models", "الموديلات المتاحة", "اعرض الموديلات"]),
    ("apply_council_patch", &["apply patch", "council patch", "merge patch", "طبق الرقعة", "تطبيق الرقعة", "رقعة المجلس"]),
    ("battery_status", &["battery", "charge", "charging", "بطارية", "البطارية", "الشحن", "شحن", "الشاحن"]),
    ("network_info", &["network", "internet", "wifi", "wi-fi", "ip address", "connected", "الشبكة", "شبكة", "الانترنت", "الإنترنت", "انترنت", "الواي فاي", "واي فاي", "متصل"]),
    ("set_radio", &["wifi", "wi-fi", "bluetooth", "الواي فاي", "واي فاي", "الوايفاي", "البلوتوث", "بلوتوث"]),
    ("calculate", &["calculate", "compute", "math", "plus", "minus", "times", "divided", "sqrt", "percent", "احسب", "حساب", "يساوي", "زائد", "ناقص", "ضرب", "قسمة", "تقسيم", "جذر", "بالمئة", "بالمية", "مضروب", "مجموع"]),
    ("convert_units", &["convert", "conversion", "how many", "in km", "in miles", "celsius", "fahrenheit", "حول", "حوّل", "تحويل", "كم يساوي", "بالكيلو", "بالميل", "بالمتر", "مئوية", "فهرنهايت"]),
    ("world_time", &["time", "الساعة", "time in", "timezone", "time zone", "what time is it in", "الوقت في", "الساعة في", "التوقيت", "توقيت", "فرق التوقيت"]),
    ("add_task", &["todo", "to-do", "task", "add task", "مهمة", "مهام", "المهام", "أضف مهمة", "اضف مهمة", "قائمة المهام"]),
    ("list_tasks", &["todo", "to-do", "tasks", "my list", "مهامي", "المهام", "قائمة المهام", "ماذا علي"]),
    ("complete_task", &["done", "complete task", "finish task", "انهيت", "أنهيت", "خلصت", "أنجزت", "انجزت", "المهمة"]),
    ("prayer_times", &["prayer", "salah", "adhan", "fajr", "maghrib", "الصلاة", "صلاة", "الأذان", "الاذان", "اذان", "أذان", "الفجر", "الظهر", "العصر", "المغرب", "العشاء", "مواقيت"]),
    ("currency_convert", &["currency", "exchange rate", "usd", "eur", "dollar", "euro", "عملة", "العملة", "سعر الصرف", "صرف", "دولار", "يورو", "ريال", "درهم", "جنيه", "دينار", "ليرة"]),
    ("wikipedia", &["wikipedia", "wiki", "who is", "who was", "what is", "ويكيبيديا", "ويكي", "من هو", "من هي", "ما هو", "ما هي", "معلومات عن"]),
    ("security_audit", &["security", "audit", "secure", "hardening", "vulnerable", "posture", "firewall", "أمن", "الأمن", "أمني", "امني", "الأمان", "الامان", "فحص أمني", "فحص امني", "ثغرات", "محمي", "اختراق", "مخترق", "الجدار الناري", "جدار ناري", "تحصين"]),
    ("port_scan", &["port scan", "scan ports", "open ports", "nmap", "ports", "فحص المنافذ", "المنافذ", "منافذ", "بورت", "البورتات", "افحص"]),
    ("active_connections", &["connections", "who is connected", "netstat", "exfiltration", "beacon", "الاتصالات", "اتصالات", "متصل بجهازي", "تجسس", "يتجسس"]),
    ("cve_lookup", &["cve", "vulnerability", "vulnerabilities", "exploit", "epss", "kev", "cvss", "ثغرة", "ثغرات", "الثغرة", "استغلال"]),
    ("ip_lookup", &["whois", "rdap", "ip address", "who owns", "domain", "reverse dns", "reputation", "عنوان ip", "الآيبي", "الايبي", "آي بي", "اي بي", "دومين", "النطاق", "نطاق"]),
    ("hash_data", &["hash", "sha256", "md5", "sha1", "checksum", "integrity", "هاش", "بصمة", "تجزئة", "سلامة الملف"]),
    ("decode_data", &["decode", "base64", "jwt", "token", "hex", "encoded", "فك", "فك الترميز", "ترميز", "مشفر", "التوكن", "توكن"]),
    ("password_strength", &["password", "passphrase", "pwned", "breach", "كلمة المرور", "كلمة السر", "باسورد", "الباسورد", "كلمة مرور", "تسريب", "مسربة"]),
    ("opencode_run", &["opencode", "open code", "أوبن كود", "اوبن كود"]),
    ("claude_code_run", &["claude", "claude code", "كلود كود"]),
    ("codex_run", &["codex", "openai codex", "كوديكس"]),
    ("antigravity_run", &["agy", "antigravity", "أنتيجرافيتي", "انتيجرافيتي"]),
    ("antigravity_open", &["open antigravity", "antigravity", "أنتيجرافيتي", "انتيجرافيتي"]),
    ("hermes_run", &["hermes", "هيرمس", "هرمس", "هيرميس"]),
    ("delegate_task", &["delegate", "agent", "repo", "repository", "research", "وكيل", "الوكيل", "مستودع", "المستودع", "بحث مفصل", "بحث شامل", "مين ينفذ", "حدا ينفذ"]),
    ("hermes_status", &["hermes", "هيرمس", "هرمس", "هيرميس"]),
    ("hermes_control", &["hermes", "هيرمس", "هرمس", "هيرميس"]),
    ("hermes_models", &["hermes", "هيرمس", "هرمس", "هيرميس"]),
    ("hermes_power", &["hermes", "هيرمس", "هرمس", "هيرميس"]),
    ("hardware_status", &["temperature", "hot", "heat", "fan", "gpu", "حرارة الجهاز", "حرارة المعالج", "سخونة", "ساخن", "حامي", "مروحة", "كرت الشاشة"]),
    ("git_look", &["git", "commit", "diff", "branch", "repo", "changes", "كوميت", "المستودع", "تعديلات الكود", "فرع"]),
    ("git_commit", &["commit", "كوميت", "احفظ التعديلات"]),
    ("disk_report", &["disk space", "largest files", "disk full", "free up", "المساحة", "مساحة القرص", "أكبر الملفات", "اكبر الملفات", "القرص ممتلئ"]),
    ("disk_clean", &["clean", "cache", "empty trash", "free up", "نظف", "نظّف", "تنظيف", "الكاش", "سلة المهملات", "فضي مساحة"]),
    ("android_status", &["phone", "android", "mobile", "adb", "هاتفي", "الهاتف", "موبايلي", "جوالي", "تلفوني", "أندرويد", "اندرويد"]),
    ("android_files", &["phone", "android", "هاتفي", "الهاتف", "موبايلي", "جوالي", "تلفوني", "أندرويد"]),
    ("android_screen", &["phone screen", "mirror", "android", "شاشة الهاتف", "شاشة الموبايل", "شاشة الجوال", "شاشة هاتفي", "اعرض الهاتف"]),
    ("android_install", &["apk", "install on phone", "ثبت على الهاتف", "ثبّت على الهاتف"]),
    ("lan_devices", &["who is on my wifi", "devices on the network", "lan", "الأجهزة المتصلة", "الاجهزة المتصلة", "مين على الشبكة", "من على الشبكة", "أجهزة الشبكة"]),
    ("speed_test", &["speed test", "internet speed", "سرعة النت", "سرعة الإنترنت", "سرعة الانترنت", "قياس السرعة"]),
    ("site_certificate", &["certificate", "ssl", "tls", "https", "شهادة", "الشهادة"]),
    ("bluetooth_scan", &["bluetooth", "بلوتوث", "البلوتوث"]),
    ("video_summary", &["youtube", "video summary", "summarize video", "youtu.be", "يوتيوب", "لخص الفيديو", "لخّص الفيديو", "ملخص الفيديو", "الفيديو"]),
    ("market_price", &["bitcoin", "stock", "crypto", "share price", "btc", "بيتكوين", "بتكوين", "سهم", "الأسهم", "عملة رقمية", "سعر السهم"]),
    ("home_devices", &["smart home", "lights", "home assistant", "البيت الذكي", "الأضواء", "أجهزة البيت", "المنزل الذكي"]),
    ("home_control", &["light", "lamp", "lights", "air conditioner", "smart home", "الضوء", "ضوء", "النور", "اللمبة", "المكيف", "الأضواء"]),
    ("power_profile", &["performance mode", "power saver", "battery saver", "وضع الأداء", "أداء عالي", "توفير الطاقة", "وضع الطاقة"]),
    ("undo_setting", &["undo", "put it back", "as it was", "رجع الصوت", "رجّع الصوت", "رجع السطوع", "رجعه كما كان", "تراجع"]),
    ("message_person", &["whatsapp", "discord", "message to", "email to", "واتساب", "واتس", "ديسكورد", "راسل", "رسالة إلى", "ابعث ل", "أرسل إلى"]),
    ("camera_look", &["look at me", "camera", "webcam", "what am i holding", "كاميرا", "الكاميرا", "انظر إلي", "شوفني", "شو بإيدي", "ماذا أحمل", "كيف شكلي"]),
    ("face_id", &["my face", "face id", "recognize me", "وجهي", "بصمة الوجه", "تعرف علي"]),
    ("guard", &["guard", "watch my desk", "intruder", "احرس", "حراسة", "الحراسة", "راقب الجهاز"]),
    ("meeting_start", &["record", "meeting", "call", "سجل الاجتماع", "سجّل الاجتماع", "اجتماع", "المكالمة", "تسجيل"]),
    ("meeting_stop", &["stop recording", "meeting", "أوقف التسجيل", "اوقف التسجيل", "انتهى الاجتماع", "خلص الاجتماع"]),
    ("meeting_list", &["meetings", "recordings", "اجتماعاتي", "الاجتماعات", "ملخص الاجتماع"]),
    ("meeting_transcribe", &["transcribe", "transcript", "فرّغ", "فرغ", "تفريغ", "التسجيل الصوتي", "حول الصوت لنص"]),
    ("break_reminder", &["break", "rest", "استراحة", "راحة", "الاستراحة"]),
    ("watch_add", &["watch", "monitor", "tell me when", "price drop", "راقب", "راقبلي", "أخبرني إذا", "خبرني إذا", "مراقبة"]),
    ("watch_list", &["watching", "watches", "ماذا تراقب", "المراقبات"]),
    ("watch_remove", &["stop watching", "أوقف المراقبة", "اوقف المراقبة"]),
];

pub const ALWAYS: &[&str] = &["run_shell"];

/// Does `query` (already lower-cased) hold `word`? Latin words whole; Arabic as a part.
fn has_word(query: &str, word: &str) -> bool {
    if word.is_ascii() {
        Regex::new(&format!(r"\b{}\b", regex::escape(word))).is_ok_and(|re| re.is_match(query))
    } else {
        // "أغنية", "اغنيه": people, and speech-to-text, write the same word either way.
        normalize_ar(query).contains(&normalize_ar(word))
    }
}

/// Does `query` (already lower-cased) ask for the tool named `tool`?
pub fn matches(tool: &str, query: &str) -> bool {
    TOOL_HINTS.iter().find(|(name, _)| *name == tool).is_some_and(|(_, hints)| hints.iter().any(|h| has_word(query, h)))
}

/// Does `query` ask for `tool`, by its built-in hints or by its own trigger words?
fn asks_for(tool: &Tool, query: &str) -> bool {
    matches(&tool.name, query) || tool.triggers.iter().any(|w| w.chars().count() >= 2 && has_word(query, w))
}

/// The names to send for `profile` ("full", "core", "voice") and this request.
pub fn select(tools: &[Tool], profile: &str, query: Option<&str>) -> Vec<String> {
    let allowed: Option<&[&str]> = match profile {
        "core" => Some(CORE_TOOLS),
        "voice" => Some(VOICE_TOOLS),
        _ => None,
    };
    let bridge = |t: &Tool| super::bridge::BRIDGE.contains(&t.name.as_str());
    // Every tool is sent already: the search tools would only add noise.
    let Some(allowed) = allowed else { return tools.iter().filter(|t| !bridge(t)).map(|t| t.name.clone()).collect() };
    let in_profile = |t: &&Tool| allowed.contains(&t.name.as_str()) || t.name.starts_with("mcp__");
    let Some(query) = query else { return tools.iter().filter(in_profile).map(|t| t.name.clone()).collect() };
    let text = query.to_lowercase();
    // Your own skills and the connectors may be called by name even outside the profile.
    let candidate = |t: &&Tool| in_profile(t) || t.tags.iter().any(|tag| ["custom_skill", "connector"].contains(tag));
    let hits: Vec<&Tool> = tools.iter().filter(candidate).filter(|t| asks_for(t, &text)).collect();
    if hits.is_empty() {
        if !tools.iter().any(bridge) {
            return vec![]; // small talk: no tools at all
        }
        // No keyword matched. If the wider search finds a likely tool (dialect or other
        // wording), send it with the search tools; small talk gets none.
        let likely: Vec<String> = super::bridge::rank(tools, query, 3)
            .into_iter()
            .filter(|(_, score)| *score >= super::bridge::STRONG)
            .map(|(name, _)| name)
            .collect();
        if likely.is_empty() {
            return vec![];
        }
        return likely.into_iter().chain(super::bridge::BRIDGE.iter().map(|n| n.to_string())).collect();
    }
    tools
        .iter()
        .filter(|t| hits.iter().any(|h| h.name == t.name) || ALWAYS.contains(&t.name.as_str()))
        .map(|t| t.name.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permissions::Risk;

    fn tool(name: &str) -> Tool {
        Tool::new(name, "", serde_json::json!({}), Risk::Read, |_| async { Ok(String::new()) })
    }

    #[test]
    fn selection() {
        let tools: Vec<Tool> = ["get_time", "get_weather", "run_shell", "read_file", "set_volume"].map(tool).to_vec();
        assert_eq!(select(&tools, "full", Some("hi")).len(), 5);
        assert_eq!(select(&tools, "core", Some("كم الساعة")), vec!["get_time", "run_shell"]);
        assert_eq!(select(&tools, "core", Some("كم الساعه الان")), vec!["get_time", "run_shell"]);
        assert!(select(&tools, "core", Some("احكيلي نكتة")).is_empty());
        assert!(select(&tools, "core", Some("what's the weather in Amman")).contains(&"get_weather".to_string()));
    }

    #[test]
    fn your_skills_come_by_their_own_words() {
        let skill = tool("skill_convert").tags(&["custom_skill"]).triggers(vec!["حول".into(), "convert video".into()]);
        let tools = vec![tool("get_time"), tool("run_shell"), skill];
        assert_eq!(select(&tools, "core", Some("Convert video please")), vec!["run_shell", "skill_convert"]);
        assert_eq!(select(&tools, "core", Some("حولها إلى mp3")), vec!["run_shell", "skill_convert"]);
        assert!(select(&tools, "core", Some("converted")).is_empty());
    }
}
