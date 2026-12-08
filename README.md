# Jarvis

Jarvis, rewritten in Rust as a desktop app.

- **All logic is Rust:** model providers, the tool engine and its permissions, the shell
  policy, memory and the HTTP/WebSocket API.
- **The window is Tauri.** It shows Jarvis's own dashboard (Arabic and English,
  right-to-left), unchanged.
- **The dashboard talks to the Rust core** over the same routes and events as the Python
  server.

## Run

```bash
cargo build --release
./target/release/jarvis import          # once: memory, profile and skills from Jarvis
./target/release/jarvis-desktop         # the desktop app (closing hides it to the tray)

./target/release/jarvis serve           # or: the dashboard in a browser, port 8766
./target/release/jarvis chat            # or: chat in the terminal (--once "question")
./target/release/jarvis tools           # the tools and their risks
```

Settings live in `config/jarvis.toml` (the same layout as the Python version's) and it also
reads `config/prompts/`. Keys come from `.env`, never from the file.

Data is kept in `~/.local/share/jarvis-rs` (folder 0700, files 0600). `jarvis import`:
- copies Jarvis's `memory.db` with `VACUUM INTO`, which is safe while Jarvis runs;
- copies `profile.json` and your skills;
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
| `tools/shell_policy.rs` | the bash parser that decides read / write / danger / blocked |
| `tools/exec.rs` | clean environment, process-group kill, bubblewrap sandbox |
| `tools/{files,shell,system,web,memory_tools}.rs` | 43 tools |
| `tools/hints.rs` | the lean, request-filtered tool list for local models |
| `server/` | the dashboard API (token, host and origin checks) |
| `import.rs` | the one-time copy from Jarvis |
| `jarvis-desktop/` | the Tauri window and tray |
| `ui/` | Jarvis's dashboard, built into the program |

`cargo test` runs the unit tests: providers, shell policy, sandbox, files, memory,
permissions, the assistant loop and import.

## Phases

| Phase | Scope | State |
|---|---|---|
| 1 Core | window, chat, 4 providers, streaming, permissions, files, shell, system, web, memory, conversations, import | **done** |
| 2 Voice | wake word (ONNX), whisper.cpp, VAD, TTS (edge, ElevenLabs, Piper), voice loop and barge-in, dialects, persona, identity, Arabic numbers, profile and voice routes, speaker ID | next |
| 3 Life | reminders, notes and tasks, modes, calendar, Gmail inbox, morning digest, proactive offers, desktop routes | |
| 4 Agents | task runs, scheduler, council, agent pool, research, page monitor, coding-agent connectors, Hermes, router, learned skills, custom skills, MCP client and server, knowledge index | |
| 5 Rest | security tools, screen and AT-SPI control, embedded browser, Telegram, Twring, audit log, backup, usage and budget, evals, `.deb` | |

A route of a later phase answers `501` with a short reason. The dashboard shows that
reason in the section and keeps working.

## Differences from Jarvis today

- **Voice:** Rust-native engines only. XTTS, Audar and Kokoro are not ported (decided
  2026-12-05).
- **The shell policy:** its own bash tokenizer instead of `bashlex`, with the same rule.
  Anything it cannot prove to be a read is at least a write, and text it cannot parse
  is a danger.
- **The profile route:** `/api/profile` arrives with phase 2. Until then the voice and
  persona settings in the dashboard answer 501.
