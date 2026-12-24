/* JARVIS Command Center — Pure Lightweight DOM & SVG View Renderers */
(function () {
  "use strict";

  const $ = (id) => document.getElementById(id);
  const t = (k, fallback) => {
    if (window.JarvisI18n) {
      const val = window.JarvisI18n.t(k);
      if (val && val !== k) return val;
    }
    return fallback !== undefined ? fallback : k;
  };
  const tr = (k, vars) => (window.JarvisI18n?.tr ? window.JarvisI18n.tr(k, vars) : k);
  const when = (v) => (window.JarvisUI && v ? window.JarvisUI.fmtWhen(v) : String(v || ""));

  window.JarvisI18n?.add({
    roleUser: ["أنت", "You"],
    roleAssistant: ["Jarvis", "Jarvis"],
    roleTool: ["أداة", "Tool"],
    speakBtn: ["قراءة بصوت", "Speak"],
    vComplete: ["إنجاز", "Complete"],
    vDelete: ["حذف", "Delete"],
    snooze10: ["تأجيل 10 د", "Snooze 10m"],
    snooze10Title: ["أجّل هذا التذكير 10 دقائق", "Snooze this reminder for 10 minutes"],
    snoozedToast: ["أُجّل التذكير 10 دقائق", "Snoozed for 10 minutes"],
    agentIdle: ["خامل", "idle"],
    promoteCore: ["رفع إلى الذاكرة الأساسية", "Promote to core"],
    restoreFact: ["استعادة", "Restore"],
    archiveFact: ["أرشفة", "Archive"],
    tier_core: ["أساسية", "core"],
    tier_archive: ["مؤرشفة", "archive"],
    tier_working: ["عاملة", "working"],
    fact_promoted: ["رُفعت الحقيقة إلى الأساسية", "Fact promoted"],
    fact_archived: ["أُرشفت الحقيقة", "Fact archived"],
    fact_restored: ["استُعيدت الحقيقة", "Fact restored"],
    convActive: ["نشطة", "ACTIVE"],
    convArchived: ["مؤرشفة", "ARCHIVED"],
    exportMd: ["تصدير Markdown", "Export Markdown"],
    convRenamed: ["أُعيدت تسمية المحادثة", "Conversation renamed"],
    exportedMd: ["صُدّرت المحادثة", "Exported Markdown"],
    mcpError: ["خطأ", "Error"],
    mcpOffline: ["غير متصل", "Offline"],
    toolsCount: ["{n} أدوات", "{n} tools"],
    auditIntact: ["سليم ({n})", "INTACT ({n})"],
    auditBroken: ["تالف ({n})", "BROKEN ({n})"],
    stepsCount: ["{n} خطوات", "{n} steps"],
    runModeTitle: ["تشغيل الوضع", "Run mode"],
    deleteModeBtn: ["حذف الوضع", "Delete mode"],
    modeDeleted: ["حُذف الوضع: {n}", "Deleted mode: {n}"],
    rs_running: ["يعمل", "running"],
    rs_planning: ["يخطط", "planning"],
    rs_starting: ["يبدأ", "starting"],
    rs_verifying: ["يتحقق", "verifying"],
    rs_paused: ["متوقف مؤقتًا", "paused"],
    rs_waiting: ["ينتظر ردك", "waiting"],
    rs_interrupted: ["انقطع", "interrupted"],
    rs_done: ["انتهى", "done"],
    rs_done_unverified: ["انتهى دون تحقق", "done (unverified)"],
    rs_failed: ["فشل", "failed"],
    rs_cancelled: ["أُلغي", "cancelled"],
    rs_idle: ["خامل", "idle"],
    runPause: ["إيقاف مؤقت", "Pause"],
    runResume: ["استئناف", "Resume"],
    runReply: ["رد", "Reply"],
    runContinue: ["متابعة", "Continue"],
    runCancel: ["إلغاء", "Cancel"],
    run_pause: ["أُوقفت المهمة مؤقتًا", "Run paused"],
    run_resume: ["استُؤنفت المهمة", "Run resumed"],
    run_continue: ["تُتابَع المهمة", "Run continued"],
    answerTitle: ["الرد على المهمة", "Answer the run"],
    answerSent: ["أُرسل الرد", "Answer sent"],
    risk_read: ["قراءة", "read"],
    risk_safe: ["آمن", "safe"],
    risk_write_new: ["إنشاء ملف", "new file"],
    risk_write: ["تعديل", "write"],
    risk_danger: ["خطر", "danger"],
  });
  const runState = (st) => {
    const v = t(`rs_${st}`);
    return v && v !== `rs_${st}` ? v : st;
  };

  function esc(str) {
    return String(str ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  function getToken() {
    const raw = (document.querySelector('meta[name="jarvis-token"]')?.content || "").trim();
    return raw && raw !== "__JARVIS_TOKEN__" ? raw : "";
  }

  async function apiFallback(path, opts = {}) {
    const headers = Object.assign({ "Content-Type": "application/json" }, opts.headers || {});
    const tok = getToken();
    if (tok) headers.Authorization = `Bearer ${tok}`;
    const res = await fetch(path, { ...opts, headers });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(data.detail || `HTTP ${res.status}`);
    return data;
  }

  function toastFallback(msg, kind = "") {
    if (window.JarvisUI) {
      window.JarvisUI.toast(msg, kind);
      return;
    }
    const stack = $("toastStack");
    if (!stack || !msg) return;
    const el = document.createElement("div");
    el.className = "toast";
    el.textContent = String(msg);
    stack.appendChild(el);
    setTimeout(() => el.remove(), 3400);
  }

  async function copyText(text, btn) {
    const str = String(text ?? "");
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        await navigator.clipboard.writeText(str);
      } else {
        const ta = document.createElement("textarea");
        ta.value = str;
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.appendChild(ta);
        ta.select();
        document.execCommand("copy");
        ta.remove();
      }
      if (btn) {
        const orig = btn.textContent;
        btn.textContent = "✓";
        setTimeout(() => {
          btn.textContent = orig;
        }, 1400);
      }
      return true;
    } catch {
      return false;
    }
  }

  /* ==================== SAFE MARKDOWN-LITE FORMATTER ==================== */
  function formatInline(escapedLine) {
    // Inline code first so markdown inside code is not transformed
    const codeSpans = [];
    let s = escapedLine.replace(/`([^`\n]+)`/g, (_, code) => {
      const idx = codeSpans.length;
      codeSpans.push(`<code class="md-inline">${code}</code>`);
      return `\u0000CODE${idx}\u0000`;
    });
    // Bold **text**
    s = s.replace(/\*\*([^*\n]+)\*\*/g, "<strong>$1</strong>");
    // Italic *text*
    s = s.replace(/(^|[^*])\*([^*\n]+)\*(?!\*)/g, "$1<em>$2</em>");
    // Restore inline code
    s = s.replace(/\u0000CODE(\d+)\u0000/g, (_, i) => codeSpans[Number(i)] || "");
    return s;
  }

  function formatMarkdown(raw) {
    const text = String(raw ?? "");
    if (!text) return "";

    // Extract fenced code blocks before line processing
    const blocks = [];
    const normalized = text.replace(/\r\n/g, "\n");
    const withPlaceholders = normalized.replace(
      /```([a-zA-Z0-9_+-]*)\n?([\s\S]*?)```/g,
      (_, lang, code) => {
        const idx = blocks.length;
        const cleanCode = code.replace(/\n$/, "");
        const langTag = lang ? `<span class="md-code-lang">${esc(lang)}</span>` : "";
        blocks.push(
          `<div class="md-code-wrap">` +
            `<div class="md-code-bar">${langTag}<button class="hud-btn sm md-code-copy" type="button" data-copy-code="${idx}">${esc(t("copyBtn", "Copy"))}</button></div>` +
            `<pre class="md-code"><code data-code-block="${idx}">${esc(cleanCode)}</code></pre>` +
          `</div>`
        );
        return `\n\u0000BLOCK${idx}\u0000\n`;
      }
    );

    const lines = withPlaceholders.split("\n");
    const out = [];
    let listType = null; // "ul" | "ol" | null

    const closeList = () => {
      if (listType) {
        out.push(`</${listType}>`);
        listType = null;
      }
    };

    for (let i = 0; i < lines.length; i++) {
      const line = lines[i];
      const blockMatch = line.match(/^\u0000BLOCK(\d+)\u0000$/);
      if (blockMatch) {
        closeList();
        out.push(blocks[Number(blockMatch[1])] || "");
        continue;
      }

      const ulMatch = line.match(/^\s*[-*•]\s+(.+)$/);
      if (ulMatch) {
        if (listType !== "ul") {
          closeList();
          out.push('<ul class="md-list">');
          listType = "ul";
        }
        out.push(`<li>${formatInline(esc(ulMatch[1]))}</li>`);
        continue;
      }

      const olMatch = line.match(/^\s*\d+[.)]\s+(.+)$/);
      if (olMatch) {
        if (listType !== "ol") {
          closeList();
          out.push('<ol class="md-list">');
          listType = "ol";
        }
        out.push(`<li>${formatInline(esc(olMatch[1]))}</li>`);
        continue;
      }

      closeList();

      const hMatch = line.match(/^(#{1,3})\s+(.+)$/);
      if (hMatch) {
        const level = hMatch[1].length;
        out.push(`<div class="md-h md-h${level}">${formatInline(esc(hMatch[2]))}</div>`);
        continue;
      }

      if (!line.trim()) {
        out.push('<div class="md-br"></div>');
      } else {
        out.push(`<div class="md-p">${formatInline(esc(line))}</div>`);
      }
    }
    closeList();
    return out.join("");
  }

  /* ==================== SYSTEM MONITOR GAUGES ==================== */
  function setGauge(arcId, valId, pct) {
    const clamped = Math.max(0, Math.min(100, Math.round(Number(pct) || 0)));
    const arc = $(arcId);
    const val = $(valId);
    const circ = 201.06;
    if (arc) {
      arc.style.strokeDashoffset = String((circ * (1 - clamped / 100)).toFixed(2));
      arc.style.stroke = clamped > 85 ? "#f87171" : clamped > 70 ? "#fbbf24" : "#22d3ee";
    }
    if (val) val.textContent = `${clamped}%`;
  }

  function renderResources(res) {
    if (!res) return;
    setGauge("gaugeCpuArc", "gaugeCpuVal", res.cpu_percent || 0);
    const ramPct = res.memory_total ? (res.memory_used / res.memory_total) * 100 : 0;
    setGauge("gaugeRamArc", "gaugeRamVal", ramPct);
    const diskPct = res.disk_total ? (res.disk_used / res.disk_total) * 100 : 0;
    setGauge("gaugeDiskArc", "gaugeDiskVal", diskPct);

    const net = $("dockNetVal");
    if (net) {
      const rx = Number(res.network_rx_per_s ?? res.net_rx_rate ?? 0);
      const tx = Number(res.network_tx_per_s ?? res.net_tx_rate ?? 0);
      const rate = (rx + tx) / 1024;
      net.textContent = rate > 1 ? `${rate.toFixed(1)} KB/s` : t("statusOptimal", "Optimal");
    }
  }

  /* ==================== LIVE INTELLIGENCE FEED ==================== */
  function renderFeed(state, handlers = {}) {
    const el = $("liveFeedList");
    if (!el) return;
    const items = [];

    const UI = window.JarvisUI;
    const evName = (n) => (UI ? UI.eventLabel(n) : n);
    (state.pendingConfirmations || []).forEach((c) => {
      items.push({
        kind: "err",
        tag: t("feedTagApprove", "APPROVE"),
        title: `${c.tool}: ${c.summary || ""}`,
        meta: c.risk ? t(`risk_${c.risk}`, c.risk) : t("feedNeedsApproval", "Waiting for your approval"),
        confirmId: c.id,
        jump: "approvals",
      });
    });

    (state.tasks || []).filter((x) => !x.done).slice(0, 2).forEach((task) => {
      items.push({
        kind: "warn",
        tag: t("feedTagTask", "TASK"),
        title: task.text,
        meta: task.due ? (UI ? UI.fmtWhen(task.due) : task.due) : t("pending", "Pending"),
        jump: "tasks",
      });
    });

    (state.activity || []).slice(-6).reverse().forEach((ev) => {
      const type = ev.type || "event";
      const title = ev.tool
        ? `${ev.tool}${ev.ok === false ? ` (${t("feedFailed", "failed")})` : ""}`
        : type === "error" && UI ? UI.friendlyError(ev.message) : ev.message || ev.text || evName(type);
      const kind = type === "error" || ev.ok === false ? "err" : type === "tool_call" ? "info" : "ok";
      let jump = "tools";
      if (type.startsWith("council")) jump = "workflows";
      else if (type.startsWith("agent")) jump = "agents";
      else if (type === "user_text" || type === "assistant_done" || type === "log") jump = "chat";
      items.push({
        kind,
        tag: type === "tool_call" ? t("feedTagTool", "TOOL") : type === "error" ? t("feedTagErr", "ERR") : t("feedTagLive", "LIVE"),
        title: String(title).slice(0, 68),
        meta: evName(type),
        jump,
      });
    });

    if (!items.length) {
      items.push({
        kind: "ok",
        tag: t("feedTagLive", "LIVE"),
        title: t("feedNominal", "All JARVIS subsystems nominal"),
        meta: state.model || "AI Core",
        jump: "chat",
      });
    }

    el.innerHTML = items.slice(0, 6).map((item) => `
      <div class="feed-item ${item.kind} ${item.jump ? "feed-clickable" : ""}" ${item.jump ? `data-feed-jump="${esc(item.jump)}" role="button" tabindex="0"` : ""}>
        <div class="feed-main">
          <div class="feed-title">${esc(item.title)}</div>
          <div class="feed-meta">${esc(item.meta)}</div>
        </div>
        ${item.confirmId ? `
          <div class="row-actions">
            <button class="hud-btn sm primary" type="button" data-approve="${esc(item.confirmId)}">${esc(t("approve", "Approve"))}</button>
            <button class="hud-btn sm danger" type="button" data-deny="${esc(item.confirmId)}">${esc(t("deny", "Deny"))}</button>
          </div>
        ` : `<span class="feed-tag ${item.kind}">${esc(item.tag)}</span>`}
      </div>
    `).join("");

    el.querySelectorAll("[data-approve]").forEach((b) => {
      b.addEventListener("click", (e) => {
        e.stopPropagation();
        if (handlers.onConfirm) handlers.onConfirm(b.dataset.approve, true);
      });
    });
    el.querySelectorAll("[data-deny]").forEach((b) => {
      b.addEventListener("click", (e) => {
        e.stopPropagation();
        if (handlers.onConfirm) handlers.onConfirm(b.dataset.deny, false);
      });
    });
    el.querySelectorAll("[data-feed-jump]").forEach((row) => {
      const trigger = () => {
        const target = row.dataset.feedJump;
        if (target === "approvals" && handlers.onOpenApprovals) {
          handlers.onOpenApprovals();
        } else if (handlers.onJump && target) {
          handlers.onJump(target === "approvals" ? "tools" : target);
        }
      };
      row.addEventListener("click", trigger);
      row.addEventListener("keydown", (e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          trigger();
        }
      });
    });
  }

  /* ==================== OVERVIEW AGENTS ==================== */
  const AGENT_STATUS_KEYS = { running: "agentRunning", done: "done", error: "statusError", stopped: "agentStopped" };

  function renderOverviewAgents(agents, onOpenAgents) {
    const grid = $("overviewAgentsGrid");
    if (!grid) return;
    const live = (Array.isArray(agents) ? agents : []).slice(0, 6);
    if (!live.length) {
      grid.innerHTML = `
        <div class="empty-cta">
          <span>${esc(t("noAgentsYet", "No agents are running."))}</span>
          <button class="hud-btn sm primary" type="button" data-open-agents>${esc(t("startAgentCta", "Start an agent"))}</button>
        </div>`;
      grid.querySelector("[data-open-agents]")?.addEventListener("click", () => onOpenAgents?.());
      return;
    }
    grid.innerHTML = live.map((a) => {
      const status = String(a.status || "");
      const active = status === "running";
      const sub = AGENT_STATUS_KEYS[status] ? t(AGENT_STATUS_KEYS[status], status) : status;
      return `
        <button class="agent-tile ${active ? "active" : ""}" type="button">
          <div class="agent-tile-head">
            <span class="agent-tile-ico">${active ? "◉" : "○"}</span>
            <div style="min-width:0">
              <div class="agent-tile-name">${esc(a.name || a.id)}</div>
              <div class="agent-tile-status">• ${esc(sub)}${a.model ? ` · ${esc(a.model)}` : ""}</div>
            </div>
          </div>
        </button>
      `;
    }).join("");
    if (onOpenAgents) {
      grid.querySelectorAll(".agent-tile").forEach((b) => b.addEventListener("click", onOpenAgents));
    }
  }

  /* ==================== MISSION TIMELINE ==================== */
  function renderMissionTimeline(tasks, reminders) {
    const el = $("missionTimelineList");
    if (!el) return;
    const entries = [];
    const when = (v) => (window.JarvisUI ? window.JarvisUI.fmtWhen(v) : String(v || ""));
    (reminders || []).slice(0, 3).forEach((r) => {
      const due = r.due || r.due_at || r.when || "";
      entries.push({
        time: due ? when(due) : "",
        title: r.text || t("reminderWord", "Reminder"),
        pct: r.done ? 100 : 0,
        done: Boolean(r.done),
        status: r.repeat ? t(`repeat${String(r.repeat)[0].toUpperCase()}${String(r.repeat).slice(1)}`, r.repeat) : t("scheduledWord", "Scheduled"),
      });
    });
    (tasks || []).slice(0, 4).forEach((tk) => {
      entries.push({
        time: tk.due ? when(tk.due) : t("taskWord", "Task"),
        title: tk.text,
        pct: tk.done ? 100 : 0,
        done: Boolean(tk.done),
        status: tk.done ? t("done", "Done") : t("pending", "Pending"),
      });
    });

    if (!entries.length) {
      el.innerHTML = `<div class="muted" style="padding:12px 0">${esc(t("emptyState", "No items yet."))}</div>`;
      return;
    }

    el.innerHTML = entries.slice(0, 4).map((e) => `
      <div class="tl-row">
        <span class="tl-time">${esc(e.time)}</span>
        <div class="tl-main">
          <div class="tl-title">${esc(e.title)}</div>
          <div class="tl-bar ${e.done ? "done" : ""}"><i style="width:${e.pct}%"></i></div>
        </div>
        <span class="tl-status ${e.done ? "ok" : ""}">${esc(e.status)}</span>
      </div>
    `).join("");
  }

  /* ==================== MEMORY GRAPH (CLICKABLE NODES) ==================== */
  function renderMemoryGraph(svgId, graphData, compact, onSelectNode) {
    const svg = $(svgId);
    if (!svg) return;
    const rawNodes = (graphData && graphData.nodes) || [];
    const rawLinks = (graphData && (graphData.links || graphData.edges)) || [];
    const nodes = rawNodes.slice(0, compact ? 14 : 50);
    const edges = rawLinks.slice(0, compact ? 18 : 80);
    const w = compact ? 180 : 500;
    const h = compact ? 86 : 340;

    if (!nodes.length) {
      // No facts yet: say so instead of drawing a made-up graph.
      svg.innerHTML = `<text x="${w / 2}" y="${h / 2}" text-anchor="middle" dominant-baseline="middle"
        fill="rgba(127,163,196,0.85)" font-size="${compact ? 9 : 13}">${esc(t("memEmptyGraph", "No memories yet"))}</text>`;
      return;
    }

    const pos = new Map();
    const nodeById = new Map();
    nodes.forEach((n, i) => {
      const angle = (i / Math.max(1, nodes.length)) * Math.PI * 2;
      const rx = (w * 0.36) * (0.45 + ((i * 37) % 55) / 100);
      const ry = (h * 0.36) * (0.45 + ((i * 53) % 55) / 100);
      const key = String(n.id);
      nodeById.set(key, n);
      pos.set(key, {
        id: key,
        x: w / 2 + Math.cos(angle) * rx,
        y: h / 2 + Math.sin(angle) * ry,
        label: n.label || n.text || "",
        tier: n.tier || "",
        strength: Number(n.strength || 0.5),
      });
    });

    const lines = edges.map((e) => {
      const src = String(e.a ?? e.source ?? "");
      const dst = String(e.b ?? e.target ?? "");
      const a = pos.get(src);
      const b = pos.get(dst);
      if (!a || !b) return "";
      return `<line x1="${a.x.toFixed(1)}" y1="${a.y.toFixed(1)}" x2="${b.x.toFixed(1)}" y2="${b.y.toFixed(1)}" stroke="rgba(34,211,238,0.28)" stroke-width="1"/>`;
    }).join("");

    const dots = Array.from(pos.values()).map((p) => {
      const fill = p.tier === "core" ? "#34d399" : p.tier === "archive" ? "#94a3b8" : "#67e8f9";
      const radius = compact ? 2.5 : Math.max(4, Math.min(8, 4 + p.strength * 3.5));
      const shortLbl = p.label.length > 20 ? `${p.label.slice(0, 19)}…` : p.label;
      return `
        <g class="mem-node" data-node-id="${esc(p.id)}" style="${compact ? "" : "cursor:pointer"}">
          <circle cx="${p.x.toFixed(1)}" cy="${p.y.toFixed(1)}" r="${radius.toFixed(1)}" fill="${fill}" stroke="rgba(2,8,18,0.8)" stroke-width="1.2">
            <title>${esc(p.label)}</title>
          </circle>
          ${!compact && nodes.length <= 18 ? `<text x="${(p.x + radius + 3).toFixed(1)}" y="${(p.y + 3).toFixed(1)}" fill="#7fa3c4" font-size="9">${esc(shortLbl)}</text>` : ""}
        </g>
      `;
    }).join("");

    svg.innerHTML = lines + dots;

    if (!compact) {
      svg.querySelectorAll(".mem-node").forEach((g) => {
        g.addEventListener("click", () => {
          const id = g.dataset.nodeId;
          const node = nodeById.get(id);
          if (!node) return;
          svg.querySelectorAll(".mem-node circle").forEach((c) => c.setAttribute("stroke", "rgba(2,8,18,0.8)"));
          g.querySelector("circle")?.setAttribute("stroke", "#ffffff");

          // Highlight matching fact card in the facts list if present
          const factCard = document.querySelector(`#memoryFactsList [data-fact-id="${CSS.escape(id)}"]`);
          if (factCard) {
            document.querySelectorAll("#memoryFactsList .row-card.selected").forEach((c) => c.classList.remove("selected"));
            factCard.classList.add("selected");
            factCard.scrollIntoView({ behavior: "smooth", block: "nearest" });
          }

          // Render node detail card if container exists
          const detail = $("memoryNodeDetail");
          if (detail) {
            detail.classList.remove("hidden");
            detail.innerHTML = `
              <div class="row-card">
                <div class="row-main">
                  <div class="row-title">${esc(node.text || node.label || "")}</div>
                  <div class="row-sub">${esc(node.tags || "")} ${node.tier ? `• ${esc(node.tier)}` : ""} ${node.uses != null ? `• ${node.uses} uses` : ""}</div>
                </div>
              </div>
            `;
          }

          if (typeof onSelectNode === "function") onSelectNode(node);
        });
      });
    }
  }

  /* ==================== LLM STATUS ==================== */
  function renderLlmStatus(modelsData, currentModel, onSelectModel) {
    const grid = $("llmStatusGrid");
    const countEl = $("llmConnectedCount");
    const ovEl = $("ovLlmsVal");
    if (!grid) return;
    const providers = (modelsData && modelsData.providers) || [];
    const connected = providers.filter((p) => p.configured && !p.error);
    const tr = (k, v, fb) => (window.JarvisI18n?.tr ? window.JarvisI18n.tr(k, v) : fb);
    const countText = connected.length
      ? tr("connectedCount", { n: connected.length }, `${connected.length} connected`)
      : t("noneConnected", "None connected");
    if (countEl) countEl.textContent = countText;
    if (ovEl) {
      ovEl.textContent = countText;
      ovEl.classList.toggle("warn", !connected.length);
    }

    if (!providers.length) {
      grid.innerHTML = `
        <div class="empty-cta">
          <span>${esc(t("noProvidersYet", "No AI provider is connected yet."))}</span>
          <button class="hud-btn sm primary" type="button" data-open-providers>${esc(t("connectProvider", "Connect a provider"))}</button>
        </div>`;
      grid.querySelector("[data-open-providers]")?.addEventListener("click", () => onSelectModel?.());
      return;
    }

    const curProvider = (currentModel || "").split("/")[0];
    grid.innerHTML = providers.slice(0, 9).map((p) => {
      const ok = Boolean(p.configured && !p.error);
      const isCur = p.name === curProvider;
      return `
        <button class="llm-card ${ok ? "connected" : ""} ${isCur ? "current" : ""}" type="button" data-provider="${esc(p.name)}" title="${esc(p.error || p.name)}">
          <span class="llm-dot"></span>
          <span class="llm-meta">
            <span class="llm-name">${esc(p.name)}</span>
            <span class="llm-st">${esc(isCur ? t("inUse", "In use") : ok ? t("connected", "Connected") : t("notLinked", "Not Linked"))}</span>
          </span>
        </button>
      `;
    }).join("");

    // A card opens that provider's models; switching needs an explicit "Use" click.
    grid.querySelectorAll(".llm-card").forEach((btn) => {
      btn.addEventListener("click", () => onSelectModel?.(btn.dataset.provider));
    });
  }

  /* ==================== CHAT (MARKDOWN-LITE + COPY + SPEAK) ==================== */
  function renderChat(messages, streamingText, handlers = {}) {
    const box = $("chatMessages");
    if (!box) return;
    const list = Array.isArray(messages) ? messages : [];
    const rawTexts = [];

    const html = list.map((m, idx) => {
      const role = m.role || "assistant";
      const content = String(m.content || m.text || "");
      rawTexts[idx] = content;
      if (role === "error") {
        const UI = window.JarvisUI;
        const fixable = UI?.isProviderError(content);
        return `
        <div class="msg-bubble error" role="alert">
          <div class="msg-head"><span class="msg-role">⚠ ${esc(t("statusError"))}</span></div>
          <div class="msg-body">
            <p>${esc(UI ? UI.friendlyError(content) : content)}</p>
            ${UI && UI.friendlyError(content) !== content ? `<details><summary>${esc(t("errDetails"))}</summary><code>${esc(content)}</code></details>` : ""}
            ${fixable ? `<button class="hud-btn sm primary" type="button" data-fix-msg>${esc(t("connectProvider"))}</button>` : ""}
          </div>
        </div>`;
      }
      const rendered = role === "tool" ? `<pre class="md-code"><code>${esc(content)}</code></pre>` : formatMarkdown(content);
      const kept = (Array.isArray(m.attachments) ? m.attachments : []).filter((a) => a && a.url);
      const keptHtml = kept.length ? `<div class="msg-attachments">${kept.map((a) => a.video ? `<video src="${esc(a.url)}" controls playsinline preload="metadata"></video>` : a.audio ? `<audio src="${esc(a.url)}" controls preload="metadata"></audio>` : a.image
        ? `<a href="${esc(a.url)}" target="_blank" rel="noopener"><img src="${esc(a.url)}" alt="${esc(a.name)}" loading="lazy"></a>`
        : `<a class="msg-file" href="${esc(a.url)}" download="${esc(a.name)}">📄 ${esc(a.name)}</a>`).join("")}</div>` : "";
      return `
        <div class="msg-bubble ${esc(role)}">
          <div class="msg-head">
            <span class="msg-role">${esc(t(role === "user" ? "roleUser" : role === "tool" ? "roleTool" : "roleAssistant", role))}</span>
            <span class="msg-actions">
              <button class="hud-btn sm" type="button" data-copy-msg="${idx}">${esc(t("copyBtn", "Copy"))}</button>
              ${role !== "tool" ? `<button class="hud-btn sm" type="button" data-speak-msg="${idx}" title="${esc(t("speakBtn"))}" aria-label="${esc(t("speakBtn"))}">🔊</button>` : ""}
            </span>
          </div>
          ${keptHtml}<div class="msg-body">${rendered}</div>
        </div>
      `;
    });

    if (streamingText) {
      html.push(`
        <div class="msg-bubble assistant streaming">
          <div class="msg-head">
            <span class="msg-role">JARVIS</span>
          </div>
          <div class="msg-body">${formatMarkdown(streamingText)}</div>
        </div>
      `);
    }

    box.innerHTML = html.join("") || `<div class="muted">${esc(t("emptyState", "No items yet."))}</div>`;

    // Wire per-message copy buttons
    box.querySelectorAll("[data-copy-msg]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const text = rawTexts[Number(btn.dataset.copyMsg)] || "";
        copyText(text, btn);
      });
    });

    box.querySelectorAll("[data-fix-msg]").forEach((btn) => {
      btn.addEventListener("click", () => handlers.onFix?.());
    });

    // Wire per-code-block copy buttons
    box.querySelectorAll("[data-copy-code]").forEach((btn) => {
      btn.addEventListener("click", () => {
        const wrap = btn.closest(".md-code-wrap");
        const codeEl = wrap ? wrap.querySelector("code") : null;
        if (codeEl) copyText(codeEl.textContent || "", btn);
      });
    });

    // Wire per-message speak buttons
    box.querySelectorAll("[data-speak-msg]").forEach((btn) => {
      btn.addEventListener("click", async () => {
        const text = rawTexts[Number(btn.dataset.speakMsg)] || "";
        if (!text.trim()) return;
        if (typeof handlers.onSpeak === "function") {
          handlers.onSpeak(text);
          return;
        }
        try {
          await apiFallback("/api/voice/speak", {
            method: "POST",
            body: JSON.stringify({ text }),
          });
        } catch (err) {
          toastFallback(err.message);
        }
      });
    });

    box.scrollTop = box.scrollHeight;
  }

  /* ==================== TASKS ==================== */
  function renderTasksFull(tasks, handlers = {}) {
    const el = $("tasksFullList");
    if (!el) return;
    if (!tasks || !tasks.length) {
      el.innerHTML = `<div class="muted">${esc(t("emptyState", "No items yet."))}</div>`;
      return;
    }
    el.innerHTML = tasks.map((tk) => `
      <div class="row-card ${tk.done ? "done" : ""}">
        <div class="row-main">
          <div class="row-title">${esc(tk.text)}</div>
          <div class="row-sub">${esc(when(tk.due))}</div>
        </div>
        <div class="row-actions">
          ${tk.done ? "" : `<button class="hud-btn sm primary" type="button" data-complete-task="${tk.id}" title="${esc(t("vComplete"))}" aria-label="${esc(t("vComplete"))}">✓</button>`}
          <button class="hud-btn sm danger" type="button" data-remove-task="${tk.id}" title="${esc(t("vDelete"))}" aria-label="${esc(t("vDelete"))}">✕</button>
        </div>
      </div>
    `).join("");
    el.querySelectorAll("[data-complete-task]").forEach((b) =>
      b.addEventListener("click", () => handlers.onCompleteTask && handlers.onCompleteTask(Number(b.dataset.completeTask), false))
    );
    el.querySelectorAll("[data-remove-task]").forEach((b) =>
      b.addEventListener("click", () => handlers.onCompleteTask && handlers.onCompleteTask(Number(b.dataset.removeTask), true))
    );
  }

  /* ==================== REMINDERS (SNOOZE +10M & DELETE) ==================== */
  function renderRemindersFull(reminders, handlersOrOnDelete) {
    const el = $("remindersFullList");
    if (!el) return;
    const handlers = typeof handlersOrOnDelete === "function"
      ? { onDelete: handlersOrOnDelete }
      : (handlersOrOnDelete || {});

    if (!reminders || !reminders.length) {
      el.innerHTML = `<div class="muted">${esc(t("emptyState", "No items yet."))}</div>`;
      return;
    }
    el.innerHTML = reminders.map((r) => `
      <div class="row-card">
        <div class="row-main">
          <div class="row-title">${esc(r.text)}</div>
          <div class="row-sub">${esc(when(r.due || r.due_at || r.when))} ${r.repeat ? `• ${esc(t(`repeat${String(r.repeat)[0].toUpperCase()}${String(r.repeat).slice(1)}`, r.repeat))}` : ""}</div>
        </div>
        <div class="row-actions">
          <button class="hud-btn sm" type="button" data-snooze-rem="${r.id}" title="${esc(t("snooze10Title"))}">⏰ ${esc(t("snooze10"))}</button>
          <button class="hud-btn sm danger" type="button" data-del-rem="${r.id}" title="${esc(t("vDelete"))}" aria-label="${esc(t("vDelete"))}">✕</button>
        </div>
      </div>
    `).join("");

    el.querySelectorAll("[data-snooze-rem]").forEach((b) =>
      b.addEventListener("click", async () => {
        const id = Number(b.dataset.snoozeRem);
        if (typeof handlers.onSnooze === "function") {
          handlers.onSnooze(id, 10);
          return;
        }
        try {
          await apiFallback(`/api/reminders/${id}/snooze?minutes=10`, { method: "POST", body: "{}" });
          toastFallback(t("snoozedToast"));
          if (typeof handlers.onRefresh === "function") handlers.onRefresh();
        } catch (err) {
          toastFallback(err.message);
        }
      })
    );
    el.querySelectorAll("[data-del-rem]").forEach((b) =>
      b.addEventListener("click", () => handlers.onDelete && handlers.onDelete(Number(b.dataset.delRem)))
    );
  }

  /* ==================== AGENTS ==================== */
  function renderAgentsFull(agents, onStop) {
    const el = $("agentsFullList");
    if (!el) return;
    if (!agents || !agents.length) {
      el.innerHTML = `<div class="muted">${esc(t("emptyState", "No items yet."))}</div>`;
      return;
    }
    el.innerHTML = agents.map((a) => `
      <article class="hud-panel">
        <header class="panel-head">
          <h3 class="panel-title">${esc(a.name || a.id)}</h3>
          <span class="feed-tag ${a.status === "running" ? "ok" : ""}">${esc(runState(a.status || "idle"))}</span>
        </header>
        <div class="row-sub">${esc(a.task || "")}</div>
        ${a.output ? `<div class="row-sub" style="margin-top:6px;white-space:pre-wrap">${esc(String(a.output).slice(0, 260))}</div>` : ""}
        <div class="form-row-end">
          ${a.status === "running" ? `<button class="hud-btn sm danger" type="button" data-stop-agent="${esc(a.id)}">${esc(t("stopBtn", "Stop"))}</button>` : ""}
        </div>
      </article>
    `).join("");
    el.querySelectorAll("[data-stop-agent]").forEach((b) =>
      b.addEventListener("click", () => onStop && onStop(b.dataset.stopAgent))
    );
  }

  /* ==================== MEMORY FACTS (PROMOTE, ARCHIVE/RESTORE, DELETE) ==================== */
  function renderMemoryFacts(facts, handlersOrOnDelete) {
    const el = $("memoryFactsList");
    if (!el) return;
    const handlers = typeof handlersOrOnDelete === "function"
      ? { onDelete: handlersOrOnDelete }
      : (handlersOrOnDelete || {});

    if (!facts || !facts.length) {
      el.innerHTML = `<div class="muted">${esc(t("emptyState", "No items yet."))}</div>`;
      return;
    }

    el.innerHTML = facts.map((f) => {
      const tier = String(f.tier || "");
      const isArchived = tier === "archive";
      const isCore = tier === "core";
      return `
        <div class="row-card" data-fact-id="${esc(f.id)}">
          <div class="row-main">
            <div class="row-title">${esc(f.text)}</div>
            <div class="row-sub">
              ${f.tags ? esc(f.tags) : ""}
              ${tier ? `<span class="feed-tag ${isCore ? "ok" : isArchived ? "warn" : ""}">${esc(t(`tier_${tier}`, tier))}</span>` : ""}
            </div>
          </div>
          <div class="row-actions">
            ${!isCore && !isArchived ? `<button class="hud-btn sm primary" type="button" data-promote-fact="${f.id}" title="${esc(t("promoteCore"))}" aria-label="${esc(t("promoteCore"))}">⬆</button>` : ""}
            ${isArchived
              ? `<button class="hud-btn sm" type="button" data-restore-fact="${f.id}" title="${esc(t("restoreFact"))}" aria-label="${esc(t("restoreFact"))}">↩</button>`
              : `<button class="hud-btn sm" type="button" data-archive-fact="${f.id}" title="${esc(t("archiveFact"))}" aria-label="${esc(t("archiveFact"))}">📦</button>`}
            <button class="hud-btn sm danger" type="button" data-del-fact="${f.id}" title="${esc(t("vDelete"))}" aria-label="${esc(t("vDelete"))}">✕</button>
          </div>
        </div>
      `;
    }).join("");

    const runLayer = async (id, action, cb) => {
      if (typeof cb === "function") {
        cb(id);
        return;
      }
      try {
        await apiFallback(`/api/memory/${id}/${action}`, { method: "POST", body: "{}" });
        toastFallback(t(`fact_${action}d`, `Fact ${action}d`));
        if (typeof handlers.onRefresh === "function") handlers.onRefresh();
      } catch (err) {
        toastFallback(err.message);
      }
    };

    el.querySelectorAll("[data-promote-fact]").forEach((b) =>
      b.addEventListener("click", () => runLayer(Number(b.dataset.promoteFact), "promote", handlers.onPromote))
    );
    el.querySelectorAll("[data-archive-fact]").forEach((b) =>
      b.addEventListener("click", () => runLayer(Number(b.dataset.archiveFact), "archive", handlers.onArchive))
    );
    el.querySelectorAll("[data-restore-fact]").forEach((b) =>
      b.addEventListener("click", () => runLayer(Number(b.dataset.restoreFact), "restore", handlers.onRestore))
    );
    el.querySelectorAll("[data-del-fact]").forEach((b) =>
      b.addEventListener("click", () => handlers.onDelete && handlers.onDelete(Number(b.dataset.delFact)))
    );
  }

  /* ==================== CONVERSATIONS (RENAME, EXPORT .MD, ACTIVATE, DELETE) ==================== */
  function downloadMarkdown(filename, content) {
    const blob = new Blob([content], { type: "text/markdown;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = filename.endsWith(".md") ? filename : `${filename}.md`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  function renderConversations(data, handlers = {}) {
    const el = $("conversationsFullList");
    if (!el) return;
    const list = (data && data.conversations) || [];
    if (!list.length) {
      el.innerHTML = `<div class="muted">${esc(t("emptyState", "No items yet."))}</div>`;
      return;
    }
    el.innerHTML = list.map((c) => `
      <div class="row-card">
        <div class="row-main">
          <div class="row-title">
            ${esc(c.title || c.id)}
            ${c.id === data.current ? `<span class="feed-tag ok">${esc(t("convActive"))}</span>` : ""}
            ${c.archived ? `<span class="feed-tag warn">${esc(t("convArchived"))}</span>` : ""}
          </div>
          <div class="row-sub">${esc(c.model || "")} ${c.updated_at ? `• ${esc(when(c.updated_at))}` : ""}</div>
        </div>
        <div class="row-actions">
          <button class="hud-btn sm primary" type="button" data-act-conv="${esc(c.id)}">${esc(t("openBtn", "Open"))}</button>
          <button class="hud-btn sm" type="button" data-rename-conv="${esc(c.id)}" data-conv-title="${esc(c.title || "")}">${esc(t("renameBtn", "Rename"))}</button>
          <button class="hud-btn sm" type="button" data-export-conv="${esc(c.id)}" data-conv-title="${esc(c.title || c.id)}" title="${esc(t("exportMd"))}" aria-label="${esc(t("exportMd"))}">.md</button>
          <button class="hud-btn sm danger" type="button" data-del-conv="${esc(c.id)}" title="${esc(t("vDelete"))}" aria-label="${esc(t("vDelete"))}">✕</button>
        </div>
      </div>
    `).join("");

    el.querySelectorAll("[data-act-conv]").forEach((b) =>
      b.addEventListener("click", () => handlers.onActivate && handlers.onActivate(b.dataset.actConv))
    );
    el.querySelectorAll("[data-rename-conv]").forEach((b) =>
      b.addEventListener("click", async () => {
        const id = b.dataset.renameConv;
        const currentTitle = b.dataset.convTitle || "";
        const nextTitle = window.JarvisUI
          ? await window.JarvisUI.promptDialog({ title: t("renameTitle"), body: t("renamePrompt"), value: currentTitle })
          : window.prompt(t("renamePrompt", "New conversation title:"), currentTitle);
        if (nextTitle === null || !nextTitle.trim()) return;
        if (typeof handlers.onRename === "function") {
          handlers.onRename(id, nextTitle.trim());
          return;
        }
        try {
          await apiFallback(`/api/conversations/${encodeURIComponent(id)}`, {
            method: "PATCH",
            body: JSON.stringify({ title: nextTitle.trim() }),
          });
          toastFallback(t("convRenamed"));
          if (typeof handlers.onRefresh === "function") handlers.onRefresh();
        } catch (err) {
          toastFallback(err.message);
        }
      })
    );
    el.querySelectorAll("[data-export-conv]").forEach((b) =>
      b.addEventListener("click", async () => {
        const id = b.dataset.exportConv;
        const title = (b.dataset.convTitle || id).replace(/[^a-zA-Z0-9_\-\u0600-\u06FF]+/g, "_").slice(0, 48) || id;
        if (typeof handlers.onExport === "function") {
          handlers.onExport(id, title);
          return;
        }
        try {
          const out = await apiFallback(`/api/conversations/${encodeURIComponent(id)}/export`);
          downloadMarkdown(`jarvis-${title}.md`, out.markdown || "");
          toastFallback(t("exportedMd"));
        } catch (err) {
          toastFallback(err.message);
        }
      })
    );
    el.querySelectorAll("[data-del-conv]").forEach((b) =>
      b.addEventListener("click", () => handlers.onDelete && handlers.onDelete(b.dataset.delConv))
    );
  }

  /* ==================== NOTES ==================== */
  function renderNotes(notes, onSelect) {
    const el = $("notesList");
    if (!el) return;
    if (!notes || !notes.length) {
      el.innerHTML = `<div class="muted">${esc(t("emptyState", "No items yet."))}</div>`;
      return;
    }
    el.innerHTML = notes.map((n) => `
      <button class="row-card" type="button" data-note-title="${esc(n.title || n)}">
        <div class="row-main">
          <div class="row-title">${esc(n.title || n)}</div>
          <div class="row-sub">${esc(n.preview || "")}</div>
        </div>
      </button>
    `).join("");
    el.querySelectorAll("[data-note-title]").forEach((b) =>
      b.addEventListener("click", () => onSelect && onSelect(b.dataset.noteTitle))
    );
  }

  /* ==================== TOOLS, AUDIT & MCP ==================== */
  function renderMcp(mcpData) {
    const serversEl = $("mcpServersList");
    const snippetsEl = $("mcpSnippetsList");
    if (!serversEl && !snippetsEl) return;

    const servers = (mcpData && mcpData.servers) || [];
    if (serversEl) {
      if (!servers.length) {
        serversEl.innerHTML = `<div class="muted">${esc(t("mcpNoServers", "No external MCP servers configured."))}</div>`;
      } else {
        serversEl.innerHTML = servers.map((s) => `
          <div class="row-card">
            <div class="row-main">
              <div class="row-title">
                ${esc(s.name)}
                <span class="feed-tag ${s.connected ? "ok" : s.error ? "err" : ""}">${esc(s.connected ? t("connected", "Connected") : s.error ? t("mcpError") : t("mcpOffline"))}</span>
              </div>
              <div class="row-sub">${esc(s.transport || "stdio")} • ${esc(tr("toolsCount", { n: (s.tools || []).length }))} ${s.error ? `• ${esc(s.error)}` : ""}</div>
            </div>
          </div>
        `).join("");
      }
    }

    if (snippetsEl) {
      const snippets = (mcpData && mcpData.snippets) || {};
      const entries = Object.entries(snippets);
      if (!entries.length) {
        snippetsEl.innerHTML = `<div class="muted">${esc(t("emptyState", "No items yet."))}</div>`;
        return;
      }
      const rawMap = {};
      snippetsEl.innerHTML = entries.map(([key, val]) => {
        const text = typeof val === "string" ? val : JSON.stringify(val, null, 2);
        rawMap[key] = text;
        const label = key.replace(/_/g, " ");
        return `
          <div class="mcp-snippet-card">
            <div class="mcp-snippet-head">
              <span class="row-title">${esc(label)}</span>
              <button class="hud-btn sm" type="button" data-copy-mcp="${esc(key)}">${esc(t("copyBtn", "Copy"))}</button>
            </div>
            <pre class="md-code mcp-snippet-code"><code>${esc(text)}</code></pre>
          </div>
        `;
      }).join("");

      snippetsEl.querySelectorAll("[data-copy-mcp]").forEach((btn) => {
        btn.addEventListener("click", () => {
          const text = rawMap[btn.dataset.copyMcp] || "";
          copyText(text, btn);
        });
      });
    }
  }

  function renderToolsAndAudit(toolsData, auditData, mcpData) {
    const tEl = $("toolsFullList");
    if (tEl) {
      const list = (toolsData && toolsData.tools) || [];
      tEl.innerHTML = list.map((item) => `
        <div class="row-card">
          <div class="row-main">
            <div class="row-title">${esc(item.name)}</div>
            <div class="row-sub">${esc((item.description || "").slice(0, 80))}</div>
          </div>
        </div>
      `).join("") || `<div class="muted">${esc(t("emptyState", "No items yet."))}</div>`;
    }
    const aEl = $("auditLogList");
    if (aEl) {
      const rows = (auditData && auditData.rows) || [];
      const badge = $("auditIntegrityBadge");
      if (badge && auditData && typeof auditData.checked === "number") {
        const ok = auditData.intact !== false;
        badge.className = `feed-tag ${ok ? "ok" : "err"}`;
        badge.textContent = ok
          ? tr("auditIntact", { n: auditData.checked })
          : tr("auditBroken", { n: auditData.broken || 1 });
      }
      aEl.innerHTML = rows.slice(0, 30).map((r) => `
        <div class="row-card">
          <div class="row-main">
            <div class="row-title">${esc(r.tool || r.action || "event")}</div>
            <div class="row-sub">${esc(r.decision ? t(`audit${String(r.decision)[0].toUpperCase()}${String(r.decision).slice(1)}`, r.decision) : "")} ${r.created_at ? `• ${esc(when(r.created_at))}` : ""}</div>
          </div>
        </div>
      `).join("") || `<div class="muted">${esc(t("emptyState", "No items yet."))}</div>`;
    }
    if (mcpData) renderMcp(mcpData);
  }

  /* ==================== WORKFLOWS (MODES DICT/ARRAY + RUNS) ==================== */
  function renderWorkflows(modesData, runsData, handlers = {}) {
    const mEl = $("modesFullList");
    if (mEl) {
      const rawModes = modesData && modesData.modes;
      const modes = Array.isArray(rawModes)
        ? rawModes.map((m) => (typeof m === "string" ? { name: m, steps: [] } : m))
        : rawModes && typeof rawModes === "object"
          ? Object.entries(rawModes).map(([name, steps]) => ({ name, steps: Array.isArray(steps) ? steps : [] }))
          : [];

      mEl.innerHTML = modes.map((m) => `
        <div class="row-card">
          <div class="row-main">
            <div class="row-title">${esc(m.name)}</div>
            <div class="row-sub">${(m.steps || []).length ? esc(tr("stepsCount", { n: m.steps.length })) : ""}</div>
          </div>
          <div class="row-actions">
            <button class="hud-btn sm primary" type="button" data-run-mode="${esc(m.name)}" title="${esc(t("runModeTitle"))}" aria-label="${esc(t("runModeTitle"))}">▶</button>
            <button class="hud-btn sm danger" type="button" data-del-mode="${esc(m.name)}" title="${esc(t("deleteModeBtn"))}" aria-label="${esc(t("deleteModeBtn"))}">✕</button>
          </div>
        </div>
      `).join("") || `<div class="muted">${esc(t("emptyState", "No items yet."))}</div>`;

      mEl.querySelectorAll("[data-run-mode]").forEach((b) =>
        b.addEventListener("click", () => handlers.onRunMode && handlers.onRunMode(b.dataset.runMode))
      );
      mEl.querySelectorAll("[data-del-mode]").forEach((b) =>
        b.addEventListener("click", async () => {
          const name = b.dataset.delMode;
          const ok = window.JarvisUI
            ? await window.JarvisUI.confirmDialog({
              title: t("deleteModeTitle"),
              body: window.JarvisI18n.tr("deleteModeBody", { n: name }),
              confirmLabel: t("uiDelete"),
              danger: true,
            })
            : true;
          if (!ok) return;
          if (typeof handlers.onDeleteMode === "function") {
            handlers.onDeleteMode(name);
            return;
          }
          try {
            await apiFallback(`/api/modes/${encodeURIComponent(name)}`, { method: "DELETE" });
            toastFallback(tr("modeDeleted", { n: name }));
            if (typeof handlers.onRefresh === "function") handlers.onRefresh();
          } catch (err) {
            toastFallback(err.message);
          }
        })
      );
    }

    const rEl = $("runsFullList");
    if (rEl) {
      const runs = (runsData && runsData.runs) || [];
      rEl.innerHTML = runs.map((r) => {
        const st = String(r.state || r.status || "idle");
        const active = st === "running" || st === "planning" || st === "starting" || st === "verifying";
        const paused = st === "paused";
        const waiting = st === "waiting" && r.question;
        const resumable = st === "interrupted" || st === "done_unverified";
        return `
          <div class="row-card">
            <div class="row-main">
              <div class="row-title">${esc(r.goal || r.id)}</div>
              <div class="row-sub">
                <span class="feed-tag ${active || st === "done" ? "ok" : st === "failed" ? "err" : paused || waiting || resumable ? "warn" : ""}">${esc(runState(st))}</span>
                ${waiting ? ` <strong>${esc(r.question)}</strong>` : r.summary ? ` ${esc(String(r.summary).slice(0, 90))}` : ""}
              </div>
            </div>
            <div class="row-actions">
              ${active ? `<button class="hud-btn sm" type="button" data-run-ctrl="pause" data-run-id="${esc(r.id)}" title="${esc(t("runPause"))}" aria-label="${esc(t("runPause"))}">⏸</button>` : ""}
              ${paused ? `<button class="hud-btn sm primary" type="button" data-run-ctrl="resume" data-run-id="${esc(r.id)}" title="${esc(t("runResume"))}" aria-label="${esc(t("runResume"))}">▶</button>` : ""}
              ${waiting ? `<button class="hud-btn sm primary" type="button" data-run-answer="${esc(r.id)}" data-run-question="${esc(r.question || "")}">${esc(t("runReply"))}</button>` : ""}
              ${resumable ? `<button class="hud-btn sm primary" type="button" data-run-ctrl="continue" data-run-id="${esc(r.id)}" title="${esc(t("runContinue"))}" aria-label="${esc(t("runContinue"))}">↻</button>` : ""}
              ${active || paused || waiting ? `<button class="hud-btn sm danger" type="button" data-cancel-run="${esc(r.id)}" title="${esc(t("runCancel"))}" aria-label="${esc(t("runCancel"))}">✕</button>` : ""}
            </div>
          </div>
        `;
      }).join("") || `<div class="muted">${esc(t("emptyState", "No items yet."))}</div>`;

      rEl.querySelectorAll("[data-run-ctrl]").forEach((b) =>
        b.addEventListener("click", async () => {
          const id = b.dataset.runId;
          const action = b.dataset.runCtrl;
          try {
            await apiFallback(`/api/runs/${encodeURIComponent(id)}/${action}`, { method: "POST", body: "{}" });
            toastFallback(t(`run_${action}`, `Run ${action}d`));
            if (typeof handlers.onRefresh === "function") handlers.onRefresh();
          } catch (err) {
            toastFallback(err.message);
          }
        })
      );
      rEl.querySelectorAll("[data-run-answer]").forEach((b) =>
        b.addEventListener("click", async () => {
          const id = b.dataset.runAnswer;
          const ans = window.JarvisUI
            ? await window.JarvisUI.promptDialog({ title: t("answerTitle"), body: b.dataset.runQuestion || "", multiline: true })
            : window.prompt(t("answerTitle"));
          if (!ans || !ans.trim()) return;
          try {
            await apiFallback(`/api/runs/${encodeURIComponent(id)}/answer`, {
              method: "POST",
              body: JSON.stringify({ answer: ans.trim() }),
            });
            toastFallback(t("answerSent"));
            if (typeof handlers.onRefresh === "function") handlers.onRefresh();
          } catch (err) {
            toastFallback(err.message);
          }
        })
      );
      rEl.querySelectorAll("[data-cancel-run]").forEach((b) =>
        b.addEventListener("click", () => handlers.onCancelRun && handlers.onCancelRun(b.dataset.cancelRun))
      );
    }
  }

  /* ==================== APPROVALS ==================== */
  /* Floating approval card: the oldest request, with buttons right on it. */
  function renderApprovalDock(list, onConfirm) {
    const dock = $("approvalDock");
    if (!dock) return;
    const items = Array.isArray(list) ? list : [];
    if (!items.length) {
      dock.classList.add("hidden");
      dock.innerHTML = "";
      return;
    }
    const c = items[0];
    const args = c.arguments && Object.keys(c.arguments).length ? JSON.stringify(c.arguments, null, 2) : "";
    const more = items.length - 1;
    dock.innerHTML = `
      <div class="approval-card" role="alertdialog" aria-labelledby="approvalDockTitle" aria-describedby="approvalDockBody">
        <div class="approval-head">
          <span class="approval-ico" aria-hidden="true">⚠</span>
          <strong id="approvalDockTitle">${esc(t("approvalNeeded", "Approval needed"))}</strong>
          ${more > 0 ? `<span class="approval-more">${esc(window.JarvisI18n?.tr ? window.JarvisI18n.tr("approvalMore", { n: more }) : `+${more}`)}</span>` : ""}
          ${c.risk ? `<span class="approval-risk ${c.risk === "danger" ? "danger" : ""}">${esc(t(`risk_${c.risk}`, c.risk))}</span>` : ""}
        </div>
        <div class="approval-body" id="approvalDockBody">
          <code class="approval-tool">${esc(c.tool)}</code>
          ${c.summary ? `<div class="approval-summary">${esc(c.summary)}</div>` : ""}
          ${args ? `<details><summary>${esc(t("errDetails", "Details"))}</summary><pre>${esc(args)}</pre></details>` : ""}
        </div>
        <div class="approval-actions">
          <button class="hud-btn danger" type="button" data-dock-no="${esc(c.id)}">${esc(t("deny", "Deny"))}</button>
          <button class="hud-btn primary" type="button" data-dock-ok="${esc(c.id)}">${esc(t("approve", "Approve"))}</button>
        </div>
      </div>`;
    dock.classList.remove("hidden");
    dock.querySelector("[data-dock-ok]")?.addEventListener("click", (e) => { e.currentTarget.disabled = true; onConfirm && onConfirm(c.id, true); });
    dock.querySelector("[data-dock-no]")?.addEventListener("click", (e) => { e.currentTarget.disabled = true; onConfirm && onConfirm(c.id, false); });
  }

  function renderApprovals(list, onConfirm) {
    renderApprovalDock(list, onConfirm);
    const el = $("pendingApprovalsList");
    const dot = $("notifDot");
    if (dot) dot.classList.toggle("hidden", !(list && list.length));
    if (!el) return;
    if (!list || !list.length) {
      el.innerHTML = `<div class="muted">${esc(t("emptyState", "No items yet."))}</div>`;
      return;
    }
    el.innerHTML = list.map((c) => `
      <div class="row-card">
        <div class="row-main">
          <div class="row-title">${esc(c.tool)}</div>
          <div class="row-sub">${esc(c.summary || JSON.stringify(c.arguments || {}))}</div>
        </div>
        <div class="row-actions">
          <button class="hud-btn sm primary" type="button" data-m-ok="${esc(c.id)}">${esc(t("approve", "Approve"))}</button>
          <button class="hud-btn sm danger" type="button" data-m-no="${esc(c.id)}">${esc(t("deny", "Deny"))}</button>
        </div>
      </div>
    `).join("");
    el.querySelectorAll("[data-m-ok]").forEach((b) => b.addEventListener("click", () => onConfirm && onConfirm(b.dataset.mOk, true)));
    el.querySelectorAll("[data-m-no]").forEach((b) => b.addEventListener("click", () => onConfirm && onConfirm(b.dataset.mNo, false)));
  }

  window.JarvisViews = {
    esc,
    copyText,
    formatMarkdown,
    renderResources,
    renderFeed,
    renderOverviewAgents,
    renderMissionTimeline,
    renderMemoryGraph,
    renderLlmStatus,
    renderChat,
    renderTasksFull,
    renderRemindersFull,
    renderAgentsFull,
    renderMemoryFacts,
    renderConversations,
    renderNotes,
    renderMcp,
    renderToolsAndAudit,
    renderWorkflows,
    renderApprovals,
  };
})();
