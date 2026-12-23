# Jarvis

Jarvis, rewritten in Rust as a desktop app.

- **All logic is Rust:** model providers, the tool engine and its permissions, the shell
  policy, memory and the HTTP/WebSocket API.
- **The window is Tauri.** It shows Jarvis's own dashboard (Arabic and English,
  right-to-left), unchanged.
- **The dashboard talks to the Rust core** over the same routes and events as the Python
  server.

## Run

Speech-to-text runs on the GPU through Vulkan, so building needs `libvulkan-dev` and
`glslc` (`cargo build --release -p jarvis-core --no-default-features` builds without them,
CPU only).

```bash
cargo build --release
./target/release/jarvis import          # once: memory, profile and skills from Jarvis
./target/release/jarvis-desktop         # the desktop app (closing hides it to the tray)

./target/release/jarvis serve           # or: the dashboard in a browser, port 8766
./target/release/jarvis chat            # or: chat in the terminal (--once "question")
./target/release/jarvis tools           # the tools and their risks
./target/release/jarvis doctor          # is everything in place (keys, speech, providers…)
./target/release/jarvis logs -f         # Jarvis's log, <data>/logs/jarvis.log, secrets masked
```

To keep Jarvis running after you close the window (reminders, Telegram, phone calls):

```bash
./target/release/jarvis install-service --enable   # systemd --user unit jarvis-rs.service
```

The desktop app then opens that Jarvis instead of starting a second one. `jarvis serve`
refuses to start while another Jarvis runs. `<data>/server.json` says where the running
one listens; `scripts/twring_turn.py` reads it.

Other commands: `jarvis memory` (list, search, add, forget, clear, organize, explore, vault), `jarvis device`
(a key for your phone or tablet, removable one by one), `jarvis hermes` (status, models,
on/off, skills, update, rollback), `jarvis models`, `jarvis config` (`--prompt`),
`jarvis council "task"`, `jarvis popup` (`--install-hotkey` on XFCE), `jarvis backup`,
`jarvis usage`, `jarvis audit`, `jarvis eval`, `jarvis index`, `jarvis mcp`.

## Debian package

```bash
scripts/build_deb.sh            # release build, then target/debian/jarvis-rs_<version>_<arch>.deb
sudo apt install ./target/debian/jarvis-rs_0.1.0_amd64.deb
systemctl --user enable --now jarvis-rs.service   # optional: keep it running
```

The package holds both programs, a menu entry, the default config in
`/usr/share/jarvis-rs/config` (used when no other `jarvis.toml` is found; copy it to
`~/.config/jarvis-rs/` to change it), the Twring scripts, and a `systemd --user` unit that
nobody has enabled yet.

Settings live in `config/jarvis.toml` (the same layout as the Python version's) and it also
reads `config/prompts/`. Keys come from `.env`, never from the file.

Gmail and Google Calendar need `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET` in `.env` (a
"desktop app" OAuth client). The refresh token lives in the system keyring under the same
names as Jarvis's, so a connection made in one app works in the other.

Data is kept in `~/.local/share/jarvis-rs` (folder 0700, files 0600). `jarvis import`:
- copies Jarvis's `memory.db` with `VACUUM INTO`, which is safe while Jarvis runs;
- copies `profile.json`, your skills, and your notes, reminders, tasks and modes;
- changes nothing in Jarvis's folder.

The desktop app listens on 127.0.0.1 only, on a free port, with a new token on every
start.

## Layout

| Path | What it is |
|---|---|
| `jarvis-core/src/config.rs` | `jarvis.toml`, `.env`, prompts |
| `events.rs` | the event bus (the dashboard's WebSocket events) |
| `permissions.rs` | strict / balanced / full, confirmation requests, timeouts |
| `providers/` | Ollama, OpenAI-compatible, Anthropic (prompt cache), Gemini. All stream and call tools. |
| `assistant.rs` | one conversation: recall, streaming, tool rounds, saved turns |
| `memory.rs`, `textsim.rs` | SQLite memory (Jarvis's schema and FTS), Arabic-aware recall |
| `memory/` | layers (`tiers.rs`), the memory graph (`graph.rs`), reading conversations into it (`organize.rs`), what a turn recalls (`recall.rs`) |
| `obsidian.rs` | memory as pages of an Obsidian vault, and the user's edits read back |
| `tools/shell_policy.rs` | the bash parser that decides read / write / danger / blocked |
| `tools/exec.rs` | clean environment, process-group kill, bubblewrap sandbox |
| `tools/{files,shell,system,web,memory_tools,utility}.rs` | the tools (`calc.rs`: the safe calculator) |
| `tools/documents.rs` | `file_ask` (PDF through `pdftotext`; Word, Excel and PowerPoint read directly) and `fact_check` |
| `life/` | notes, reminders (`when.rs` reads the time in a sentence), tasks, modes, calendar, Gmail inbox, morning digest, proactive offers |
| `google/` | Google sign-in (PKCE, loopback), the refresh token in the keyring (shared with Jarvis) |
| `studio/` | the picture studio: model cards (`models.rs`), the engine (`engine.rs`), changing one place (`area.rs`), films (`video.rs`), what was made (`library.rs`), tools |
| `quick.rs` | the small model for short jobs (sorting mail, the digest) |
| `instant.rs` | plain commands done without a model, and the words that stop a turn |
| `tools/hints.rs` | the lean, request-filtered tool list for local models |
| `games/` | the game studio: Godot and its box (`engine.rs`, `probe.gd`), who writes the code (`writer.rs`), the levels a game begins as (`start/`), tools |
| `server/` | the dashboard API (token, host and origin checks); `life_routes.rs`, `desktop_routes.rs`, `desk_routes.rs`, `studio_routes.rs`, `games_routes.rs`, `google_routes.rs`, `day_routes.rs` (digest, proactive, quick ask) |
| `import.rs` | the one-time copy from Jarvis |
| `jarvis-desktop/` | the Tauri window and tray |
| `ui/` | Jarvis's dashboard, built into the program |

`cargo test` runs the unit tests: providers, shell policy, sandbox, files, memory,
permissions, the assistant loop and import.

## Phases

| Phase | Scope | State |
|---|---|---|
| 1 Core | window, chat, 4 providers, streaming, permissions, files, shell, system, web, memory, conversations, import | **done** |
| 2 Voice | identity (8 dialects, 7 personas, gender agreement, Arabic numbers, Latin words in Arabic letters), wake word, whisper.cpp / Groq / ElevenLabs speech-to-text, edge / ElevenLabs / Piper voices, the voice loop, spoken confirmations, profile and voice routes | **done** (see below for what is left) |
| 3 Life | reminders, notes and tasks, modes, calendar, Gmail inbox, morning digest, proactive offers, asking files, fact checks, the quick-ask popup, desktop routes | **done** (the quick ask's agent mode waits for phase 4 runs; `fact_check` from the screen waits for the phase 5 screen tools) |
| 4 Agents | task runs, scheduler, council, agent pool, research, page monitor, coding-agent connectors and the `cli` provider, Hermes, router, learned skills, custom skills, MCP client and server, knowledge index | **done** (`jarvis index eval` comes with the phase 5 evals) |
| 5 Rest | evals (including `jarvis index eval`), security tools, screen and AT-SPI control, office files, apps and media, embedded browser (tools), Telegram, Twring calls, audit log, backup, checkpoints, usage and budget, fallback models, memory layers and map, the Hermes memory bridge, `doctor` / `logs` / `install-service` / `device` / `memory` / `hermes` commands | **done**, with the `.deb` package and the commands `models`, `config`, `council`, `popup`, `setup`, `voices`, `tts-test`, `ptt`, `voice-enroll` / `voice-verify` |

A route of a later phase answers `501` with a short reason. The dashboard shows that
reason in the section and keeps working.

## Voice

```bash
./target/release/jarvis voice-setup     # once: Whisper large-v3-turbo (q8_0, 870 MB; q5_0 still works)
./target/release/jarvis say "أهلين"      # check the voice
./target/release/jarvis voice           # say "hey jarvis" (--no-wake: listen at once)
./target/release/jarvis ptt             # one question, no wake word
./target/release/jarvis setup           # your name and gender, the assistant's dialect and voice
./target/release/jarvis voices          # every voice (--elevenlabs, --search for ElevenLabs ones)
./target/release/jarvis tts-test --voice egyptian.f2   # hear one without saving it
```

**Speaker voiceprint (optional).** `jarvis voice-enroll` records five sentences and keeps
your voiceprint in `<data>/voiceprint.json` (the speaker model, about 25 MB, is downloaded
once). With `[voice] speaker_id = true`, every spoken turn is compared with it:
- your voice: everything works as before;
- maybe yours: Jarvis answers, but a spoken "yes" approves nothing (the screen decides);
- someone else's: only the time and the weather, no memory, no other tool.

`jarvis voice-verify` shows how your voice scores (`--forget` deletes the voiceprint).
A recording or a cloned voice can fool it: it is a convenience, not strong security.

The dashboard's voice button, push-to-talk, "speak this reply" and the voice settings
work the same as in the Python version.

- **Audio:** PipeWire/PulseAudio's own `parec` and `pacat`, so no audio library is needed.
- **Wake word:** openWakeWord's ONNX models, built into the program.
- **Speech-to-text:** whisper.cpp, or Groq / ElevenLabs Scribe with `[voice] stt_engine`.
- **Voices:** edge (free), ElevenLabs, Piper.
- **Before speaking:** Arabic text gets gender agreement fixed, numbers become dialect
  words, and Latin words are written in Arabic letters.

Checked against the Python version on the same inputs:
- gender fixes, number words and Latin spellings: identical;
- the edge-tts token: identical;
- the wake-word score of every 80 ms frame: within 0.05.

Measured on this laptop (i5-1335U, busy):
- whisper.cpp heard "Hey Jarvis, what time is it?" correctly in 67 s, where
  faster-whisper takes 24 s;
- an Arabic sentence took 33 s, also correct.

**Interrupting by speaking.** Talk over a reply and it stops; Jarvis then hears the
rest of your sentence, the first words included. It works where Jarvis cannot hear itself:
- with headphones (`[voice] echo_guard = "auto"` finds them by the output's name and port,
  or `"headphones"` forces it);
- on speakers with `echo_guard = "aec"`, which loads PipeWire's WebRTC echo canceller
  (`module-echo-cancel`, until PipeWire restarts) and uses it for Jarvis only.

**The "jarvis" voice effect** (`[voice] voice_fx = "jarvis"`, always on in J.A.R.V.I.S.
mode): a slightly deeper English voice, studio EQ, two faint reflections and soft
leveling. Arabic comes out sample for sample as in the Python version; English differs by
under 0.1% of full scale. Gemini Live, which plays as it streams, is not processed.

**ElevenLabs credits:** shown in the voice settings and by `jarvis doctor`, low under 1,000
characters or 10% of the plan.

Speech-to-text speed: Whisper runs on the built-in GPU through Vulkan. On this laptop
(i5-1335U, Iris Xe) a short sentence takes about 6 s, against about 27 s on the CPU; the
first one after a start takes about 20 s while the model loads. q8_0 is 13% quicker than
q5_0 on the CPU (now the default). Fitting Whisper's window to the clip is quicker still
but turns Arabic numbers wrong ("ساعة عشرة" → "19"), so it is not used. Flash attention
and OpenMP are not quicker. `[voice] stt_engine = "groq"` is quicker again, but sends the
audio over the internet.

**Arabic in a tenth of a second.** With `speech_language = "ar"`, a small model hears each
sentence first, on this machine, in about 0.1 s. Its text is used only when it is sure of
every word; Whisper hears the rest as before, and always hears the "yes" or "no" that
allows an action. On 25 new made-up dialect sentences (edge voices) it took 10, with two
small slips ("هلق" → "هل", "شو في" → "شوفي"). It writes ه for ة and leaves hamzas out.
Make it once with `scripts/quick_stt_model.py` (175 MB; the script says what it needs), or
turn it off with `[voice] stt_quick = false`. It is Lemura's dialect fine-tune
(lemuralabs/lemura-arabic-asr-lite) of NVIDIA's Arabic FastConformer, made 8-bit; both are
CC-BY-4.0.

**The end of a sentence** is 0.7 s of silence, or 0.75 s of a steady sound well under your
voice: a fan close to the microphone no longer records on to the 20 s limit.

**After a reply** to "Hey Jarvis" the microphone stays open 4 s for the next question, without
the wake word (`[voice] follow_up_s`; "لا تخليني قول جارفيس كل مرة" or Settings turn it on and
off). **The wake word** needs two frames in a row (`wake_frames = 2`) and then rests 1.5 s, so a
single loud sound or the end of Jarvis's own reply wakes nothing. **Jarvis's own voice** can be
made quieter than the computer ("وطي صوتك": `listening_settings`), which leaves the system
volume as it is.

## Commands without a model

A whole sentence with one plain meaning is done at once, by voice or in the chat, in Arabic
or English; a model is not asked:

| Say | Does |
|---|---|
| وقف الموسيقى، شغل الموسيقى، الأغنية التالية / السابقة | the media player |
| ارفع / وطي الصوت (شوي، كتير)، اضبط الصوت على 50، اكتم الصوت | the volume: steps of 10, 5 or 25 |
| ارفع / اخفض السطوع | the brightness |
| اقفل الشاشة، صور الشاشة، افتح فايرفوكس | lock, screenshot, an app by its exact name |
| **وقف**، توقف، إلغاء، stop, cancel | stops the answer being prepared; else pauses (or cancels) the background task; else "وقف" pauses the music |

Anything else ("ارفع الصوت بعشرين", "لا توقف الموسيقى") goes to the model, and so does a
command that failed. Permissions and the audit are the same as for a model's calls. The voice
loop does not listen while Jarvis thinks: stop it then from the chat.

This, the end of a sentence under noise, and the choice of an element's action come from ideas
in Freefall (MIT).

**Later, and by themselves:**
- *Do it later:* "اقفل الشاشة بعد ساعة", "pause the music at 23:00" (`do_later`). A reminder
  only tells you; this does the thing. If it needs a question, the question is asked now and
  says when; at that time it runs as you allowed it. Kept across restarts; one whose time passed
  more than 10 minutes ago while Jarvis was off is not run, and you are told.
- *Modes that start by themselves* (`mode_trigger`): when you say a phrase ("وقت الدراسة"), or
  when Jarvis starts, the charger or headphones go in or out, or an app opens. A phrase is the
  whole sentence and needs no model.
- *Closing many windows:* the third window closed within a minute asks first.

These, the guide below and the listening after a reply come from ideas in Dexter (a closed
app for streamers): ideas only, no code.

## Point and ask

Hold **Right Ctrl**, say what you want, and circle things on the screen with the mouse
(no button held) while you talk. When you let go, Jarvis answers aloud and does the task
with its tools. It sees two kinds of picture:

- the monitor under the cursor, taken when the key went down;
- each circled area, numbered 1, 2, 3… on the screen as you circle it (8 at most).

The model is told where each picture sits on the screen, so a click can be aimed. Ctrl+C,
Ctrl+click and Ctrl+scroll still work: a shortcut soon after the key goes down cancels
the turn. A short tap does nothing.

- **The drawing:** done by `jarvis-desktop --overlay`, which Jarvis starts by itself. It
  makes one transparent, click-through window per monitor, shown only while the key is
  held. Without it, point and ask still works, with nothing drawn.
- **Privacy:** nothing is captured in incognito mode.
- **Settings:** `[point]` turns it off, picks another key (`Control_L`, `Alt_R`, `F9`…)
  or changes the number of circled areas.
- **Limits:** X11 only. The key is read through XInput2 and never taken from other apps.
- **In the conversation:** your words and the pictures are kept with it. Where each
  picture sits on the screen is told to the model only.

## Show me where, and taking over

- **Drawing on the screen:** ask "where do I click to export?" and Jarvis circles it over the
  app (`screen_draw`: circles, boxes, arrows, lines, notes). It finds the target by its name
  in the accessibility tree, then by OCR, then with the vision model. Clicks go through the
  drawing, and it goes away by itself. Needs the overlay above; off in incognito mode.
- **A guide while you do it yourself:** "علّمني كيف أضيف حساباً في Thunderbird" and Jarvis
  watches the screen, says each next step and circles where it is, until the job is done
  (`screen_guide`). It presses nothing. The screen is looked at every 1.5 s, but the model only
  when the screen changed and held still, or once when a step waits 40 s; at most 80 looks or
  15 minutes. "وقف" ends it. Off in incognito mode.
- **Taking over:** while Jarvis clicks or types, move the mouse, click, or press Esc twice
  and it stops, until your next message. Its own clicks never count as yours, and the mouse
  is free while a confirmation waits. X11 only.
- **Sensitive actions:** Enter, Shift+Delete, buttons such as Send or Delete, and clicks on
  something unnamed ask even in an app you allowed Jarvis to control. Only the `full`
  permission mode runs them without asking.
- **Dialogs:** an OK button means what its dialog asks. In one that speaks of deleting,
  sending or paying, every button but Cancel asks first, and the question quotes the dialog.
- **Browsers and VS Code:** Jarvis turns accessibility on when it starts; VS Code must be
  opened after that. Chromium browsers (Brave, Chrome…) show their buttons and pages only when
  Jarvis opens them itself, for it adds `--force-renderer-accessibility`.
- **Speed:** `ui_goal` plans every step the screen allows in one model call, so the model's
  own speed decides. Set `[models] control` to a quick one; the conversation's model goes on
  if it fails. To skip a question per press, give the app "control" in the apps list.

## Hand gestures

With gesture mode on, the webcam watches your hands and arms and you control the desktop
in the air. A ring on the screen shows where your hand is and what it is doing.

| Gesture | Does |
|---|---|
| Pinch (thumb + index) and move | drags the focused window, onto the other monitor too |
| …let go at the view's left/right edge | snaps it to that half of its monitor (top edge: maximizes) |
| A short pinch | clicks (two quick pinches: double click) |
| Thumb on the middle fingertip | right click |
| Point with the index finger | the mouse follows the fingertip |
| Two fingers (✌) moving up / down | scroll |
| Thumb, index and middle fingertips together, moved up / down | the window grows / shrinks |
| Pinch with both hands, then pull apart / together / move both | stretches the focused window like a picture on a tablet: grows, shrinks, moves (pinch with the second hand while dragging to take it into both) |
| Both fists held a second | pause (again: resume) |
| Point at a window and say "maximize this" / «كبّر هذه» | Jarvis does it to the window under the finger |
| Pinch a window and let go while flicking the hand | throws it: minimize, or `close` to discard it * |
| Open palm turned clockwise / back, like a dial | volume up / down, a step each 15° * |
| Open palm moved up / down quickly | maximize / minimize * |
| Open palm moved left / right quickly | the window to the monitor on that side * |
| ✌ held still | fullscreen on/off * |
| Open palm held still 1.5 s | show the desktop * |
| A fist, then open the hand | the app menu * |
| Three fingers swiped left / right | previous / next window * |
| Thumb up / down | volume up / down (repeats while held) * |
| Right / left arm raised above the head | next / previous workspace * |
| Both arms raised | the list of open windows * |
| Arms crossed in front of the chest | gesture mode off * |

\* The action is set in `[gestures]` in jarvis.toml.

Turn it on by voice ("شغّل الإيماءات"), with the island's hand button, or with
`jarvis gestures` (`on`, `off`, `status`; nothing flips it). `jarvis gestures
--install-hotkey` binds Super+G. It turns itself off after two minutes with no hand in view.

- **How:** ffmpeg reads the camera; MediaPipe's palm detector and hand landmark model,
  and its person detector and pose model for the arms (OpenCV Zoo's ONNX exports, Apache
  2.0, in `models/hands/` and `models/body/`) run in Jarvis through ONNX Runtime. The
  pointer is smoothed with a One Euro filter. Windows are moved with EWMH messages, clicks
  and the wheel sent with XTest. The ring is drawn by `jarvis-desktop --overlay`.
- **Privacy:** frames stay in memory, are never saved and never leave the machine.
- **Settings:** `[gestures]` picks the camera, the speed, whether to watch the arms, and
  the action of each gesture marked * (see the list in `config/jarvis.toml`).
- **Limits:** X11 only.

## Meetings, guard, phone and home

The dashboard's **Devices & Guard** page holds the buttons for these: the guard and its alarm
pictures, your face, recordings and their summaries, the watches, and the state of the phone,
Telegram and the smart home. Break, heat, game and Telegram notice settings saved there take
effect at once and win over `jarvis.toml` (they are kept in `<data>/desk.json`).

| Say | Tools | Notes |
|---|---|---|
| "record this meeting" / «سجل الاجتماع» | `meeting_start`, `meeting_stop`, `meeting_list`, `meeting_transcribe` | microphone and computer sound → transcript → summary, decisions and tasks as a note. `meeting_transcribe` does the same for any audio or video file. Tell the others they are recorded. |
| "guard my desk" / «احرس الجهاز» | `guard`, `face_id` | locks the screen; a picture of whoever comes goes to your Telegram. Enrol your face so that you raise no alarm. Unlocking ends it. |
| "look at me" / «شو بإيدي؟» | `camera_look` | one picture, not kept |
| "summarise this video" | `video_summary` | YouTube captions, through `yt-dlp` |
| "what fills the disk?" | `disk_report`, `disk_clean` | cleaning always asks, and only empties a fixed list of caches and the trash |
| "my phone's battery" | `android_status`, `android_files`, `android_screen`, `android_install` | a phone with USB debugging, through `adb` and `scrcpy` |
| "turn the lamp off" | `home_devices`, `home_control` | Home Assistant: `HOME_ASSISTANT_URL` and `HOME_ASSISTANT_TOKEN` in `.env` |
| "who is on my Wi-Fi?" | `lan_devices`, `speed_test`, `site_certificate`, `bluetooth_scan` | |
| "tell me if bitcoin moves 5%" | `watch_add`, `market_price` | watches: page, site, price, news, coin, stock, ci, release, advisory |
| "write to Ahmad on WhatsApp" | `message_person` | a draft only: you press send |
| "what did I change?" | `git_look`, `git_commit` | never pushes |
| "how hot is the processor?" | `hardware_status`, `power_profile`, `undo_setting`, `break_reminder` | `[hardware]`, `[breaks]` and `[desktop] game_performance` in the config |

Telegram also takes pictures and voice notes, and `/status`, `/screen`, `/camera`, `/lock`.

## Memory graph and Obsidian

Memory works like a knowledge graph. When nothing has been said for a while
(`organize_quiet_minutes`), a model reads each conversation that grew since it was last
read: only what was said, from where it left off (`organizer_model`; by default a local
one, so nothing leaves the machine). It writes a title and a summary, and names the
people, projects, places and topics that matter, how they relate, and lasting facts.
They become nodes, links and facts; nodes that hang together form areas, and each
conversation joins the area it talks about most.

A turn reads only what relates to it. The message's words find a few nodes through the
full-text index, and recall walks one step to their strongest links, taking each node's
facts and the summaries of past conversations about them. All of this stays within about
700 tokens. When old turns of the current conversation have dropped out of the window,
its summary stands in for them. The model asks for more when it needs it:
`memory_explore` (around a subject), `memory_explain` (one thing), `memory_path` (how two
things connect) and `conversation_read` (a past conversation, or only its turns about
something). `jarvis memory explore "…"` shows what a message would get.

With `[obsidian] vault` set, the graph is kept as pages in the vault's `Jarvis/` folder.
Nothing outside that folder is touched. There is a home page (`ذاكرة Jarvis.md`), one
page per person, project, place and topic with `[[links]]`, one per area, and one per
conversation (its summary and links, never the conversation itself). Obsidian's graph
view draws it. Edits come back: change a fact line, remove it (it is archived) or add one;
rewrite a summary and Jarvis keeps your words. Anything under «ملاحظاتي» stays as you
wrote it, and a page you changed is copied to `.history` before it is written again.
Jarvis's notes live in `Jarvis/Notes`. `jarvis memory vault` syncs at once; otherwise the
vault is checked every `sync_seconds`.

## Pictures and files

In the chat, the paperclip adds pictures and files (up to 25 MB each); pasting or
dropping them works too. Pictures go to the model with the message; files are named to it,
and it reads them with `file_ask` (PDF, Word, Excel, PowerPoint, text) or `read_file`.

Both are kept with the conversation under `<data>/attachments/<conversation>/` and shown
in it. In later questions the model is told where they are, and looks at a picture again
with `image_look`, which also works for any picture on disk. Deleting or clearing the
conversation deletes them. In incognito mode, files are kept in a temporary folder and
pictures are not kept at all.

## Local studio

Pictures, videos, sounds and whole films made on this computer with the open-source
[stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp) (MIT), on the
dashboard's Studio page or by asking Jarvis (tools `image_generate`, `image_change`,
`video_generate`, `film_make`, `sound_make`, `video_sound`, `film_direct`, `studio`). Build its `sd-server` with `-DSD_VULKAN=ON` and set its path in `[studio]`.

- **New picture:** a description, a style, a shape, a size and a model.
- **Change one thing:** paint the place, or let Jarvis find it. Only that place is pasted
  on the original; every pixel outside it stays as it was. Changing the background, the
  style or the light redraws the whole picture.
- **Film (Video tab):** pictures and clips joined in the order you choose, with a moving
  camera, soft changes and a sound of yours. ffmpeg does it in seconds, with no model; one
  picture alone is animated. A part of another shape is shown whole, on a blurred copy.
- **Clip (Video tab):** a short video drawn by a model from a description (and from a first
  picture, if the model can). FastWan 2.2 does it by default. On an Iris Xe one second at
  512 × 288 took about a minute and five seconds at 832 × 480 about half an hour, so Jarvis
  tells the time, from the last clip, and asks first.
- Videos are kept as H.264 MP4.
- **Sound (Sound tab):** music and songs ([acestep.cpp](https://github.com/ServeurpersoCom/acestep.cpp)
  with ACE-Step 1.5), sound effects ([sa3.cpp](https://github.com/betweentwomidnights/sa3.cpp) with
  Stable Audio 3 Small SFX) and texts read by Jarvis's voices. Any of them, or a file of yours, can
  be laid under a video; music goes quiet under speech. 30 seconds of music took about a minute
  and a half on an Iris Xe, an effect about ten seconds. Build both programs with Vulkan and set
  `acestep` and `sa3` in `[studio]`.
- **Director (Director tab, or just ask):** one wish becomes a film. Jarvis writes the shots down
  and tells the time; after your yes it draws, animates and looks at each shot, makes a wrong
  picture once more, adds narration, effects and music, and joins it all. A film that was
  stopped goes on where it was, and one shot can be made anew. The shots are looked at by the
  `vision` model of the config, else by the conversation's model; if neither sees, you judge.
- **One at a time:** pictures and videos wait their turn. The engine starts when needed and stops
  after `idle_minutes`, which frees its memory.

**Another model:** put its files in `models_dir`, then Studio → Models → Add a model:
choose its files, steps, guidance and sizes, and tick "It can change pictures" or "It makes videos".
One choice each says which model creates pictures, changes them and makes videos. They count
at once, with no restart and no change in the code. The built-in models are in
`models/studio/cards.json`; yours and your choices in `<data>/studio/models.json`. Any
model stable-diffusion.cpp runs can be added.

The models are too big for git, so they are downloaded apart (about 28 GB in all):

| File | For | Size |
|---|---|---|
| `flux-2-klein-4b-Q4_0.gguf` | pictures: FLUX.2 klein 4B | 2.46 GB |
| `flux2-vae.safetensors` | pictures: VAE of FLUX.2 klein | 0.34 GB |
| `z_image_turbo-Q4_0.gguf` | pictures: Z-Image Turbo | 3.68 GB |
| `ae.safetensors` | pictures: VAE of Z-Image Turbo | 0.34 GB |
| `Qwen3-4B-Q4_K_M.gguf` | pictures: reads the prompt for both models | 2.50 GB |
| `wan2.1_t2v_1.3B_fp16.safetensors` | video: Wan 2.1 1.3B | 2.84 GB |
| `wan_2.1_vae.safetensors` | video: VAE of Wan 2.1 | 0.25 GB |
| `umt5-xxl-encoder-Q4_K_M.gguf` | video: reads the prompt for both video models | 3.66 GB |
| `FastWan2.2-TI2V-5B-q6_k.gguf` | video: FastWan2.2 5B, from words or a picture | 4.21 GB |
| `wan2.2_vae.safetensors` | video: VAE of FastWan2.2 | 1.41 GB |
| `taew2_2.safetensors` | video: light decoder of FastWan2.2, used in place of the VAE | 0.02 GB |
| `music/acestep-v15-turbo-Q8_0.gguf` | sound: ACE-Step 1.5 Turbo: makes the music | 2.55 GB |
| `music/acestep-5Hz-lm-1.7B-Q8_0.gguf` | sound: ACE-Step 1.5: plans the song | 1.98 GB |
| `music/Qwen3-Embedding-0.6B-Q8_0.gguf` | sound: reads the description for ACE-Step 1.5 | 0.78 GB |
| `music/vae-BF16.gguf` | sound: VAE of ACE-Step 1.5 | 0.34 GB |
| `effects/stable-audio-3-small-sfx-dit-0.5B-v1.0-Q8_0.gguf` | sound: Stable Audio 3 Small SFX: makes the sound | 0.49 GB |
| `effects/stable-audio-3-small-sfx-same-s-v1.0-Q8_0.gguf` | sound: decoder of Stable Audio 3 Small SFX | 0.12 GB |
| `effects/stable-audio-3-small-sfx-conditioner-v1.0-F32.gguf` | sound: the length of a Stable Audio 3 sound | 0.00 GB |
| `effects/t5gemma-b-b-ul2-encoder-0.3B-v1.0-Q8_0.gguf` | sound: reads the description for Stable Audio 3 | 0.30 GB |
| `effects/t5gemma-b-b-ul2-v1.0-vocab.gguf` | sound: vocabulary of the same reader | 0.01 GB |

```bash
python3 scripts/studio_models.py                # download what is missing, check each file
python3 scripts/studio_models.py --only image   # only the picture models
python3 scripts/studio_models.py --list         # names, sizes, licences and links
python3 scripts/studio_models.py --check        # check the files already here
```

They go to `~/my-ai/studio/models` (`--dir` for another folder). The links, fixed
revisions and SHA-256 sums are in `models/studio/models.json`. The picture and video
files are listed as Apache 2.0 on Hugging Face, and `taew2_2.safetensors` as MIT on GitHub. The
music files are MIT. The effects files come under the Stability AI Community License (free below
one million dollars of yearly revenue), and their T5Gemma reader under the Gemma terms.

## Game studio

Small games made on this computer with [Godot](https://godotengine.org) 4.8 (MIT): say what
you want on the dashboard's Games page or ask Jarvis (the tool `game`). Install the engine and the
export templates for Linux and the web (225 MB, no root), and `bubblewrap`, `xvfb` and `git`:

```sh
python3 scripts/install_godot.py
```

A game begins as a small level that runs (2D or 3D). For each wish a writer changes its
code, Godot reads all of it, and Jarvis plays it for six seconds on a screen nobody sees:
presses each key, takes three pictures and collects the errors with file and line. What is
wrong goes back to the writer, at most five tries. A model that sees then looks at the
pictures; without one the page tells you to judge it yourself.

- **The writer** is the conversation's model, or a coding agent (Claude Code, OpenCode…)
  that you choose. An agent spends from your account, so you are asked each time; Claude Code gets
  `[connectors] claude_budget_usd` per try, the others have no limit Jarvis can set.
- **Every game runs in a box** (bubblewrap), also when you play it or open the editor from
  Jarvis: no network, and no files but its own. An exported game is an ordinary program
  without that box.
- **Every wish is a version** in the game's own git history; Undo goes back one.
- Games are ordinary Godot projects in `[games] folder`; pictures and sounds of the studio can
  be added to them, and they are exported as a Linux program or a web page.

## Differences from Jarvis today

- **Voice:** Rust-native engines only. XTTS, Audar and Kokoro are not ported (decided
  2026-12-05), and with them `voice-clone` and `voice-bootstrap-audar`.
- **`popup` and `ptt`:** they find the running Jarvis through `<data>/server.json`, so
  there is no `--port`. `ptt` uses the running Jarvis when there is one.
- **The shell policy:** its own bash tokenizer instead of `bashlex`, with the same rule.
  Anything it cannot prove to be a read is at least a write, and text it cannot parse
  is a danger.
- **PDF text:** `pdftotext` (poppler-utils) instead of `pypdf`. Pages and their labels
  are the same; spacing inside a page can differ.
- **Hermes:** all of it, the memory bridge included. As in Jarvis, the bridge works only
  when Hermes runs on this computer.
- **The embedded browser:** its tools only (`browser_open`, `browser_read`,
  `browser_click`, `browser_type`). The live view in the dashboard, app views, embedded
  VS Code and `open_in_jarvis` are not ported, by choice.
- **Images:** `image_edit` writes WebP without loss only (no lossy WebP encoder).
- **The API guard:** `/ws` and every `/ws/*` route need the token too.
- **MCP:** Jarvis's own JSON-RPC client and server instead of the MCP SDK; Rust's SDK
  (`rmcp`) has no client for the older HTTP + SSE transport. Stdio, Streamable HTTP and
  HTTP + SSE servers all work.
  - `/mcp` answers each request in its own response, with no session and no server
    stream.
  - It takes a client token (`jarvis mcp token add`) or the dashboard's token. With no
    token, it answers only while Jarvis listens on this computer alone.
  - `jarvis mcp-server` is stdio only; over HTTP, use `/mcp` of the running Jarvis.
- **MCP tool names over 64 characters:** they end in part of a SHA-256 hash, not SHA-1.
- **The knowledge index:** the same `knowledge.db`, so either version reads it. Folders
  are checked every `rescan_seconds` (at most every ten minutes on battery), with no
  inotify. A saved file can therefore take up to a minute to become searchable, not a few
  seconds.
