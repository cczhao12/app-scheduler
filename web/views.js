(function () {
  "use strict";
  const FAS = window.FAS;
  const esc = FAS.esc;
  const icon = FAS.icon;
  const views = (FAS.views = {});

  function supportedStep(step) {
    return step.kind === "app" || (step.kind === "container" && ["start", "stop", "pull"].includes(step.action));
  }

  function taskBusy(state, task) {
    return state.runs.some(function (run) {
      return run.task_id === task.id && (run.state === "queued" || run.state === "running");
    });
  }

  function stateInfo(state, kind, target) {
    const key = kind + ":" + target;
    const value = state.targetStates[key];
    if (value === undefined) return { cls: "muted", label: "检查中" };
    if (value === "running") return { cls: "ok", label: "运行中" };
    if (value === "stopped") return { cls: "neutral", label: "已停止" };
    if (value === "paused") return { cls: "warn", label: "已暂停" };
    if (value === "restarting") return { cls: "warn", label: "重启中" };
    return { cls: "muted", label: "状态未知" };
  }

  function stepWhen(task, step) {
    if (step.enabled === false) return "已停用";
    if (!(task.triggers || []).length) return "仅手动执行";
    const schedules = FAS.schedulesForStep(task.triggers, step);
    return schedules.map(FAS.scheduleText).join(" · ") || "待设置执行时间";
  }

  function stepLine(task, state, step) {
    const label = FAS.targetLabel(state, step.kind, step.target);
    const info = stateInfo(state, step.kind, step.target);
    const showState = step.action !== "pull" && step.enabled !== false;
    const sub = (label !== step.target ? step.target + " · " : "") + stepWhen(task, step);
    return '<div class="task-step' + (step.enabled === false ? " is-off" : "") + '">' +
      '<span class="act-badge tone-' + FAS.toneForAction(step.action) + '">' + FAS.actionLabel(step.action) + "</span>" +
      '<div class="step-copy"><strong>' + esc(label) + "</strong><small>" + esc(sub) + "</small></div>" +
      (showState ? '<span class="state-pill ' + info.cls + '"><i></i>' + info.label + "</span>" : (step.enabled === false ? '<span class="state-pill muted">已停用</span>' : "")) +
      "</div>";
  }

  function nextTaskOf(state) {
    let best = null;
    state.tasks.forEach(function (task) {
      if (!task.enabled || task.blocked || !task.next_run) return;
      const date = FAS.parseDate(task.next_run);
      if (!date) return;
      if (!best || date < best.date) best = { task: task, date: date };
    });
    return best;
  }

  function isExpanded(state, task) {
    return Boolean(state.expandedTasks && state.expandedTasks.has(task.id));
  }

  function taskCard(task, state) {
    const expanded = isExpanded(state, task);
    const steps = (task.steps || []).filter(supportedStep);
    const activeSteps = steps.filter(function (step) { return step.enabled !== false; });
    const visual = activeSteps[0] || steps[0] || { action: task.action || "start" };
    const busy = taskBusy(state, task);
    const next = task.next_run ? FAS.planTime(task.next_run) : (task.enabled && !task.blocked ? "暂无" : "—");
    const nextRel = task.next_run ? FAS.relative(task.next_run) : "";
    const last = task.last_run ? FAS.planTime(task.last_run) : "尚未执行";
    const tags = [];
    if (task.blocked) tags.push('<span class="mini-tag danger">需要处理</span>');
    if (!task.enabled) tags.push('<span class="mini-tag muted">已停用</span>');
    if (task.pause_until) tags.push('<span class="mini-tag warn">' + icon("pause") + "暂停至 " + esc(FAS.planTime(task.pause_until)) + "</span>");
    if (task.skip_slot) tags.push('<span class="mini-tag info">' + icon("skip") + "跳过 " + esc(FAS.planTimeShort(task.skip_slot)) + "</span>");
    if (task.resume_on_boot) tags.push('<span class="mini-tag soft">开机恢复</span>');
    tags.push('<span class="mini-tag soft">' + steps.length + " 个动作</span>");
    // When collapsed, keep the most useful piece of information visible in the header.
    if (!expanded) tags.push('<span class="mini-tag time-tag">' + icon("clock") + esc(task.blocked ? "已暂停" : "下次 " + next) + "</span>");
    const block = task.blocked ? '<div class="block-banner">' + icon("alert") + "<span>" + esc(task.block_reason || "此任务暂时无法执行") + "</span></div>" : "";
    const collapseId = "task-collapse-" + task.id;
    const toggleLabel = expanded ? "收起" : "展开";
    return '<article class="task-card' + (task.enabled ? "" : " is-off") + (task.blocked ? " is-blocked" : "") + (expanded ? " is-expanded" : " is-collapsed") + '" data-task-id="' + task.id + '">' +
      '<div class="task-head">' +
        '<div class="task-icon tone-' + FAS.toneForAction(visual.action) + '">' + icon(visual.action === "start" ? "play" : visual.action === "stop" ? "stop" : "download") + "</div>" +
        '<div class="task-title"><h3>' + esc(task.name) + '</h3><div class="task-tags">' + tags.join("") + "</div></div>" +
        '<div class="task-head-actions">' +
          '<button type="button" class="switch" role="switch" aria-checked="' + Boolean(task.enabled) + '" aria-label="' + (task.enabled ? "停用" : "启用") + " " + esc(task.name) + '" data-action="toggle-task" data-id="' + task.id + '"><span></span></button>' +
          '<button type="button" class="task-toggle" data-action="toggle-expand" data-id="' + task.id + '" aria-expanded="' + expanded + '" aria-controls="' + collapseId + '" aria-label="' + toggleLabel + " " + esc(task.name) + '" title="' + toggleLabel + '">' + icon("down", "task-toggle-icon") + "</button>" +
        "</div>" +
      "</div>" +
      '<div class="task-collapse" id="' + collapseId + '">' +
        '<div class="task-body">' + block +
          (steps.length ? '<div class="task-steps">' + steps.map(function (step) { return stepLine(task, state, step); }).join("") + "</div>" : (!task.blocked ? '<div class="empty-inline">没有可显示的子任务，请编辑任务。</div>' : "")) +
        "</div>" +
        '<div class="task-times">' +
          '<div class="time-cell"><small>' + (task.blocked ? "执行状态" : "下次执行") + '</small><strong>' + esc(task.blocked ? "已暂停" : next) + "</strong>" + (nextRel && !task.blocked ? "<em>" + esc(nextRel) + "</em>" : "") + "</div>" +
          '<div class="time-cell"><small>上次执行</small><span>' + esc(last) + "</span></div>" +
        "</div>" +
        '<div class="task-foot">' +
          '<button type="button" class="btn btn-soft btn-run" data-action="run-task" data-id="' + task.id + '"' + (busy || task.blocked ? " disabled" : "") + ">" + icon(busy ? "clock" : "play") + (busy ? "执行中…" : "立即执行") + "</button>" +
          '<button type="button" class="btn btn-ghost" data-action="edit-task" data-id="' + task.id + '">' + icon("edit") + "编辑</button>" +
          '<button type="button" class="icon-btn icon-btn-outline" data-action="more-task" data-id="' + task.id + '" aria-label="' + esc(task.name) + ' 的更多操作">' + icon("more") + "</button>" +
        "</div>" +
      "</div>" +
    "</article>";
  }

  function emptyIllustration(kind) {
    if (kind === "runs") {
      return '<div class="empty-art"><svg viewBox="0 0 200 150" fill="none" aria-hidden="true"><circle cx="100" cy="74" r="52" fill="var(--brand-soft)"/><circle cx="100" cy="74" r="32" stroke="var(--brand)" stroke-width="5"/><path d="M100 55v20l14 9" stroke="var(--brand)" stroke-width="5" stroke-linecap="round"/><path d="M42 118c24 9 92 9 116 0" stroke="var(--line-strong)" stroke-width="5" stroke-linecap="round"/><circle cx="151" cy="38" r="8" fill="var(--accent)" opacity=".85"/><circle cx="46" cy="45" r="5" fill="var(--brand)" opacity=".35"/></svg></div>';
    }
    if (kind === "preview") {
      return '<div class="empty-art"><svg viewBox="0 0 200 150" fill="none" aria-hidden="true"><rect x="46" y="32" width="108" height="92" rx="18" fill="var(--brand-soft)"/><rect x="46" y="32" width="108" height="92" rx="18" stroke="var(--brand)" stroke-width="4"/><path d="M46 60h108" stroke="var(--brand)" stroke-width="4"/><path d="M76 24v18M124 24v18" stroke="var(--brand)" stroke-width="5" stroke-linecap="round"/><path d="M72 80h22M72 98h44M118 80h12" stroke="var(--brand)" stroke-width="5" stroke-linecap="round"/><circle cx="152" cy="102" r="18" fill="var(--surface)" stroke="var(--accent)" stroke-width="5"/><path d="M152 93v10l6 4" stroke="var(--accent)" stroke-width="4" stroke-linecap="round"/></svg></div>';
    }
    return '<div class="empty-art"><svg viewBox="0 0 220 160" fill="none" aria-hidden="true"><rect x="36" y="26" width="148" height="108" rx="26" fill="var(--brand-soft)"/><circle cx="110" cy="80" r="38" fill="var(--surface)" stroke="var(--brand)" stroke-width="5"/><path d="M110 58v22l15 10" stroke="var(--brand)" stroke-width="5" stroke-linecap="round"/><path d="M110 42v8M148 80h-8M80 80h-8" stroke="var(--brand)" stroke-width="5" stroke-linecap="round"/><circle cx="167" cy="48" r="10" fill="var(--accent)"/><path d="m163.5 48 2.5 2.5 4.5-5" stroke="white" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"/><path d="M46 122c14 9 32 12 46 12" stroke="var(--accent)" stroke-width="5" stroke-linecap="round" opacity=".7"/><circle cx="55" cy="44" r="6" fill="var(--brand)" opacity=".3"/></svg></div>';
  }

  function tasksEmpty() {
    return '<div class="empty-card">' + emptyIllustration("tasks") +
      "<h3>还没有定时任务</h3><p>把经常读写硬盘的应用安排在需要的时候运行，NAS 照常开着，剩下的交给计划。</p>" +
      '<div class="empty-actions"><button type="button" class="btn btn-primary" data-action="new-task">' + icon("plus") + '新建第一条任务</button><button type="button" class="btn btn-soft" data-action="daily-template">' + icon("clock") + "用每天启停模板</button></div>" +
      '<div class="empty-tips"><span>' + icon("bolt") + "到点自动启动或停止</span><span>" + icon("bell") + "失败时通过 Bark 提醒</span></div></div>";
  }

  function filteredTasks(state) {
    const query = (state.search || "").trim().toLowerCase();
    return state.tasks.filter(function (task) {
      if (state.filter === "enabled" && !(task.enabled && !task.blocked)) return false;
      if (state.filter === "disabled" && (task.enabled && !task.blocked)) return false;
      if (!query) return true;
      const haystack = [task.name, task.target, task.block_reason || ""].concat((task.steps || []).map(function (step) {
        return step.target + " " + FAS.targetLabel(state, step.kind, step.target) + " " + FAS.actionLabel(step.action);
      })).join(" ").toLowerCase();
      return haystack.includes(query);
    });
  }

  views.taskList = function (state) {
    if (!state.tasks.length) return tasksEmpty();
    const list = filteredTasks(state);
    if (!list.length) {
      return '<div class="no-match"><div class="no-match-icon">' + icon("search") + "</div><h3>没有匹配的任务</h3><p>换个关键词，或清除筛选条件试试。</p><button type=\"button\" class=\"btn btn-soft btn-sm\" data-action=\"clear-filters\">清除筛选</button></div>";
    }
    return list.map(function (task) { return taskCard(task, state); }).join("");
  };

  function taskCounts(state) {
    const enabled = state.tasks.filter(function (task) { return task.enabled && !task.blocked; }).length;
    return { all: state.tasks.length, enabled: enabled, disabled: state.tasks.length - enabled };
  }

  function needsFnos(state) {
    return state.tasks.some(function (task) {
      return (task.steps || []).some(function (step) { return step.kind === "app" || step.kind === "container"; });
    });
  }

  function fnosHint(state) {
    if (!state.fnos || state.fnos.configured || !needsFnos(state)) return "";
    return '<div class="banner warn fnos-hint">' + icon("alert") +
      "<span>飞牛应用和 Docker 容器的启停需要通过飞牛授权执行，请先在「设置 → 飞牛授权」完成授权。</span>" +
      '<button type="button" class="btn btn-soft btn-sm" data-nav="settings">去授权</button></div>';
  }

  views.tasks = function (state) {
    const counts = taskCounts(state);
    const next = nextTaskOf(state);
    const today = new Date();
    const todayRuns = state.runs.filter(function (run) {
      const date = FAS.parseDate(run.queued);
      return date && FAS.dayDiff(date, today) === 0;
    }).length;
    const nextTitle = next ? FAS.planTime(next.date) : "暂无";
    const nextSub = next ? next.task.name : "创建计划后显示";
    const lastSync = state.lastLoaded ? FAS.hm(new Date(state.lastLoaded)) : "—";
    const filterChips = [
      ["all", "全部", counts.all],
      ["enabled", "已启用", counts.enabled],
      ["disabled", "未启用", counts.disabled],
    ].map(function (item) {
      return '<button type="button" class="chip' + (state.filter === item[0] ? " active" : "") + '" data-action="task-filter" data-filter="' + item[0] + '">' + item[1] + ' <span>' + item[2] + "</span></button>";
    }).join("");
    return '<section class="page tasks-page" aria-labelledby="page-title">' +
      '<header class="page-head" data-region="head"><div><div class="eyebrow">SCHEDULE</div><h1 id="page-title">定时任务</h1><p class="page-sub">让 NAS 按你的节奏启停，安静地运行在后台。</p></div>' +
        '<div class="page-actions"><button type="button" class="btn btn-soft" data-action="daily-template">' + icon("clock") + '每天启停</button><button type="button" class="btn btn-primary" data-action="new-task">' + icon("plus") + "新建任务</button></div></header>" +
      '<div class="overview" data-region="overview">' +
        '<div class="stat-card stat-brand"><div class="stat-icon">' + icon("bolt") + '</div><div><small>正在启用</small><strong>' + counts.enabled + ' <em>条计划</em></strong></div></div>' +
        '<div class="stat-card"><div class="stat-icon tone-pull">' + icon("clock") + '</div><div><small>下一项</small><strong class="stat-time">' + esc(nextTitle) + '</strong><span class="stat-sub">' + esc(nextSub) + "</span></div></div>" +
        '<div class="stat-card"><div class="stat-icon tone-start">' + icon("runs") + '</div><div><small>今日执行</small><strong>' + todayRuns + ' <em>次</em></strong></div></div>' +
      "</div>" +
      (state.error ? '<div class="banner error" data-region="error-banner">' + icon("alert") + "<span>" + esc(state.error) + '</span><button type="button" class="btn btn-ghost btn-sm" data-action="refresh-state">重试</button></div>' : "") +
      fnosHint(state) +
      '<div class="toolbar" data-region="toolbar"><div class="chips" role="group" aria-label="筛选任务">' + filterChips + "</div>" +
        '<div class="toolbar-right"><div class="search-box">' + icon("search") + '<input id="task-search" type="search" placeholder="搜索任务或目标" autocomplete="off" aria-label="搜索任务" value="' + esc(state.search) + '"></div>' +
        '<button type="button" class="icon-btn icon-btn-outline" data-action="refresh-state" aria-label="刷新任务" title="每 30 秒自动刷新">' + icon("refresh") + "</button></div></div>" +
      '<div class="task-list" id="task-list" data-region="task-list" aria-live="polite">' + (state.loading && !state.tasks.length ? '<div class="skeleton-list"><div class="skeleton-row tall"></div><div class="skeleton-row tall"></div><div class="skeleton-row tall"></div></div>' : views.taskList(state)) + "</div>" +
      '<p class="sync-note" data-region="sync-note">' + icon("info") + "最近同步 " + esc(lastSync) + " · 页面可见时每 30 秒自动刷新</p>" +
    "</section>";
  };

  // ---------- Preview ----------
  function previewStep(step, state) {
    const label = FAS.targetLabel(state, step.kind, step.target);
    return '<div class="pv-step"><span class="act-badge tone-' + FAS.toneForAction(step.action) + '">' + FAS.actionLabel(step.action) + '</span><span class="pv-target">' + esc(label) + "</span>" + (label !== step.target ? "<small>" + esc(step.target) + "</small>" : "") + "</div>";
  }

  views.preview = function (state) {
    const preview = state.preview;
    let body = "";
    if (state.previewLoading && !preview) {
      body = '<div class="skeleton-list">' + '<div class="skeleton-row tall"></div>'.repeat(4) + "</div>";
    } else if (state.previewError && !preview) {
      body = '<div class="empty-card compact"><div class="empty-art">' + icon("alert") + "</div><h3>预览加载失败</h3><p>" + esc(state.previewError) + '</p><button type="button" class="btn btn-soft" data-action="refresh-preview">重新加载</button></div>';
    } else if (!preview || !preview.events.length) {
      body = '<div class="empty-card">' + emptyIllustration("preview") + "<h3>未来 24 小时没有定时动作</h3><p>启用或创建计划后，这里会按时间顺序列出即将执行的每一步。</p>" + (state.tasks.length ? "" : '<button type="button" class="btn btn-primary" data-action="new-task">' + icon("plus") + "新建任务</button>") + "</div>";
    } else {
      let lastDay = "";
      const rows = preview.events.map(function (event) {
        const date = FAS.parseDate(event.at);
        if (!date) return "";
        const dayKey = date.getFullYear() + "-" + date.getMonth() + "-" + date.getDate();
        let dayLabel = "";
        if (dayKey !== lastDay) {
          lastDay = dayKey;
          const diff = FAS.dayDiff(date);
          dayLabel = '<div class="timeline-day"><span>' + (diff === 0 ? "今天" : diff === 1 ? "明天" : FAS.planTimeShort(event.at).slice(0, 5)) + '</span><small>' + date.getFullYear() + "-" + String(date.getMonth() + 1).padStart(2, "0") + "-" + String(date.getDate()).padStart(2, "0") + "</small></div>";
        }
        const conflicts = event.conflicts || [];
        return dayLabel + '<div class="timeline-item">' +
          '<div class="tl-time"><strong>' + FAS.hm(date) + "</strong><span>" + esc(FAS.relative(date)) + "</span></div>" +
          '<div class="tl-card' + (conflicts.length ? " has-conflict" : "") + '">' +
            '<div class="tl-head"><strong>' + esc(event.name) + '</strong><span class="tl-count">' + event.steps.length + " 个动作</span></div>" +
            '<div class="pv-steps">' + (event.steps || []).map(function (step) { return previewStep(step, state); }).join("") + "</div>" +
            (conflicts.length ? '<div class="conflict">' + icon("alert") + "<span>同一分钟对 " + esc(conflicts.map(function (target) { return FAS.targetLabel(state, (event.steps.find(function (s) { return s.target === target; }) || {}).kind || "app", target); }).join("、")) + " 安排了相反动作，请确认先后顺序。</span></div>" : "") +
          "</div></div>";
      }).join("");
      body = '<div class="timeline">' + rows + "</div>" +
        (preview.next ? '<div class="load-more"><button type="button" class="btn btn-soft" data-action="preview-more"' + (state.previewMoreLoading ? " disabled" : "") + ">" + icon("down") + (state.previewMoreLoading ? "加载中…" : "加载更多") + "</button></div>" : '<p class="sync-note center">' + icon("check") + "已显示全部即将执行的动作</p>");
    }
    return '<section class="page preview-page" aria-labelledby="page-title">' +
      '<header class="page-head" data-region="head"><div><div class="eyebrow">NEXT 24 HOURS</div><h1 id="page-title">执行预览</h1><p class="page-sub">按 NAS 本地时间展示未来 24 小时的时间线，提前发现冲突。</p></div>' +
      '<div class="page-actions"><button type="button" class="btn btn-soft" data-action="refresh-preview">' + icon("refresh") + "刷新预览</button></div></header>" +
      (state.previewError && preview ? '<div class="banner warn" data-region="warn-banner">' + icon("alert") + "<span>" + esc(state.previewError) + "</span></div>" : "") +
      '<div data-region="preview-body">' + body + "</div></section>";
  };

  // ---------- Runs ----------
  function runStateTone(state) {
    if (state === "success") return { cls: "ok", icon: "check", label: "成功" };
    if (state === "failure") return { cls: "danger", icon: "alert", label: "失败" };
    if (state === "running") return { cls: "info", icon: "refresh", label: "执行中" };
    if (state === "queued") return { cls: "info", icon: "clock", label: "等待执行" };
    if (state === "skipped") return { cls: "muted", icon: "skip", label: "已跳过" };
    return { cls: "warn", icon: "info", label: "结果未知" };
  }

  function runCard(run, state) {
    const tone = runStateTone(run.state);
    const first = (run.results && run.results[0]) || run;
    const targetLabel = FAS.targetLabel(state, first.kind || run.kind, first.target || run.target);
    const more = (run.results || []).length > 1 ? " 等 " + run.results.length + " 个动作" : "";
    const queued = FAS.planTime(run.queued);
    return '<button type="button" class="run-card" data-action="run-detail" data-id="' + run.id + '">' +
      '<span class="run-state tone-' + tone.cls + '">' + icon(tone.icon) + "</span>" +
      '<span class="run-main"><span class="run-title"><strong>' + esc(run.name) + '</strong><span class="state-pill ' + tone.cls + '"><i></i>' + tone.label + "</span></span>" +
        '<span class="run-sub">' + esc(FAS.actionLabel(first.action || run.action)) + " " + esc(targetLabel) + esc(more) + "</span>" +
        '<span class="run-meta"><span>' + icon("clock") + esc(queued) + "</span><span>" + esc(FAS.runMode(run)) + "</span>" + (run.elapsed_ms != null ? "<span>" + esc(FAS.elapsed(run.elapsed_ms)) + "</span>" : "") + "</span></span>" +
      icon("right", "ic-chevron") + "</button>";
  }

  function filteredRuns(state) {
    return state.runs.filter(function (run) {
      if (state.runFilter === "all") return true;
      if (state.runFilter === "success") return run.state === "success";
      if (state.runFilter === "failure") return run.state === "failure";
      return !["success", "failure"].includes(run.state);
    });
  }

  views.runs = function (state) {
    const filtered = filteredRuns(state);
    const counts = { all: state.runs.length, success: 0, failure: 0, other: 0 };
    state.runs.forEach(function (run) {
      if (run.state === "success") counts.success += 1;
      else if (run.state === "failure") counts.failure += 1;
      else counts.other += 1;
    });
    const filters = [["all", "全部", counts.all], ["success", "成功", counts.success], ["failure", "失败", counts.failure], ["other", "其他", counts.other]].map(function (item) {
      return '<button type="button" class="chip' + (state.runFilter === item[0] ? " active" : "") + '" data-action="run-filter" data-filter="' + item[0] + '">' + item[1] + " <span>" + item[2] + "</span></button>";
    }).join("");
    let body;
    if (!state.runs.length) {
      body = '<div class="empty-card">' + emptyIllustration("runs") + "<h3>还没有执行记录</h3><p>任务按计划执行或点击「立即执行」后，每一步的结果都会保存在这里。</p></div>";
    } else if (!filtered.length) {
      body = '<div class="no-match"><div class="no-match-icon">' + icon("runs") + "</div><h3>没有这类记录</h3><p>切换上方筛选查看其他执行结果。</p></div>";
    } else {
      body = '<div class="run-list">' + filtered.map(function (run) { return runCard(run, state); }).join("") + "</div>";
    }
    return '<section class="page runs-page" aria-labelledby="page-title">' +
      '<header class="page-head" data-region="head"><div><div class="eyebrow">ACTIVITY</div><h1 id="page-title">执行记录</h1><p class="page-sub">最近 100 次执行，点开可查看每一步的输出与耗时。</p></div>' +
      '<div class="page-actions"><button type="button" class="btn btn-soft" data-action="refresh-state">' + icon("refresh") + "刷新</button></div></header>" +
      (state.runs.length ? '<div class="toolbar toolbar-simple" data-region="toolbar"><div class="chips" role="group" aria-label="筛选执行记录">' + filters + "</div></div>" : "") +
      '<div data-region="runs-body">' + body + "</div></section>";
  };

  views.runDetail = function (run, state) {
    const tone = runStateTone(run.state);
    const results = run.results || [];
    let stepsHtml = "";
    if (results.length) {
      stepsHtml = '<div class="detail-section"><h3>执行步骤</h3>' + results.map(function (step, index) {
        const stepTone = runStateTone(step.state);
        const label = FAS.targetLabel(state, step.kind, step.target);
        const message = step.message || "";
        return '<div class="detail-step">' +
          '<div class="detail-step-head"><span class="step-num">' + (index + 1) + '</span><span class="act-badge tone-' + FAS.toneForAction(step.action) + '">' + FAS.actionLabel(step.action) + '</span><strong>' + esc(label) + '</strong><span class="state-pill ' + stepTone.cls + '"><i></i>' + stepTone.label + "</span></div>" +
          '<div class="detail-step-meta"><span>开始 ' + esc(FAS.dateTimeFull(step.started_at)) + "</span><span>耗时 " + esc(FAS.elapsed(step.elapsed_ms)) + "</span></div>" +
          (message ? '<pre class="output" tabindex="0">' + esc(message) + "</pre>" : "") +
          "</div>";
      }).join("") + "</div>";
    } else if (run.message) {
      stepsHtml = '<div class="detail-section"><h3>执行输出</h3><pre class="output" tabindex="0">' + esc(run.message) + "</pre></div>";
    }
    return '<div class="run-detail">' +
      '<div class="detail-hero tone-' + tone.cls + '"><span class="detail-hero-icon">' + icon(tone.icon) + '</span><div><span class="state-pill ' + tone.cls + '"><i></i>' + tone.label + '</span><h3>' + esc(run.name) + "</h3><p>" + esc(FAS.runMode(run)) + " · " + esc(FAS.planTime(run.queued)) + "</p></div></div>" +
      '<div class="detail-grid"><div><small>开始时间</small><strong>' + esc(FAS.dateTimeFull(run.started_at)) + '</strong></div><div><small>结束时间</small><strong>' + esc(FAS.dateTimeFull(run.finished_at)) + '</strong></div><div><small>总耗时</small><strong>' + esc(FAS.elapsed(run.elapsed_ms)) + "</strong></div></div>" +
      (run.message && results.length > 1 ? '<div class="detail-section"><h3>执行摘要</h3><pre class="output" tabindex="0">' + esc(run.message) + "</pre></div>" : "") +
      stepsHtml + "</div>";
  };

  // ---------- Action sheets ----------
  views.more = function (task, state) {
    const paused = Boolean(task.pause_until);
    const skipped = Boolean(task.skip_slot);
    const busy = taskBusy(state, task);
    function item(action, iconName, title, sub, tone) {
      return '<button type="button" class="more-item' + (tone ? " tone-" + tone : "") + '" data-more="' + action + '"><span class="more-icon">' + icon(iconName) + '</span><span class="more-copy"><strong>' + title + "</strong><small>" + sub + "</small></span>" + icon("right", "ic-chevron") + "</button>";
    }
    return '<div class="more-task"><div class="more-head"><span class="task-icon tone-' + FAS.toneForAction(task.action || "start") + '">' + icon("tasks") + '</span><div><strong>' + esc(task.name) + "</strong><small>" + (task.enabled ? "已启用" : "已停用") + (task.blocked ? " · 需要处理" : "") + "</small></div></div>" +
      '<div class="more-list">' +
      item("run", "play", "立即执行", busy ? "此任务已有执行请求" : "现在执行已启用的子任务", "start") +
      item("edit", "edit", "编辑任务", "修改目标、动作与执行时间") +
      item("copy", "copy", "复制计划", "创建一个默认停用的副本") +
      (skipped ? item("undo-skip", "skip", "撤销跳过", "恢复下次定时执行") : item("skip", "skip", "跳过下次", task.next_run ? "跳过 " + FAS.planTime(task.next_run) + " 的定时执行" : "当前没有可跳过的定时执行")) +
      (paused ? item("resume", "play", "恢复计划", "继续按原定时间自动执行", "warn") : item("pause", "pause", "暂停计划", "暂停到指定时间，手动执行不受影响", "warn")) +
      item("delete", "trash", "删除任务", "同时取消尚未执行的定时请求", "danger") +
      "</div></div>";
  };

  views.runOptions = function (task, state) {
    const triggers = task.triggers || [];
    const enabledSteps = (task.steps || []).filter(function (step) { return step.enabled !== false && supportedStep(step); });
    const busy = taskBusy(state, task);
    const rows = [];
    if (triggers.length !== 1) {
      rows.push('<label class="radio-row"><input type="radio" name="run-trigger" value="" checked><span><strong>全部启用的子任务</strong><small>' + enabledSteps.length + " 个动作按顺序执行</small></span></label>");
    }
    triggers.forEach(function (rule) {
      let label;
      if (rule.type === "interval") {
        label = FAS.scheduleText({ type: "interval", minutes: rule.minutes });
      } else {
        const base = rule.type === "weekly"
          ? (rule.days && rule.days.length === 7 ? "每天" : rule.days && rule.days.join(",") === "0,1,2,3,4" ? "工作日" : "周" + (rule.days || []).map(function (d) { return FAS.weekdays[d]; }).join("、"))
          : rule.type === "monthly" ? "每月 " + (rule.days || []).join("、") + " 日" : (rule.date || "仅一次");
        label = base + " " + ((rule.times || []).join("、"));
      }
      const selected = (task.steps || []).filter(function (step) {
        return step.enabled !== false && supportedStep(step) && ((step.trigger_ids || []).length === 0 || step.trigger_ids.includes(rule.id));
      });
      const actions = selected.map(function (step) { return FAS.actionLabel(step.action) + " " + FAS.targetLabel(state, step.kind, step.target); }).join("、");
      rows.push('<label class="radio-row"><input type="radio" name="run-trigger" value="' + esc(rule.id) + '"' + (triggers.length === 1 ? " checked" : "") + '><span><strong>' + esc(label) + "</strong><small>" + esc(actions || "没有启用的子任务") + "</small></span></label>");
    });
    return '<div class="run-options">' +
      (task.blocked ? '<div class="banner warn">' + icon("alert") + "<span>" + esc(task.block_reason) + "</span></div>" : "") +
      '<div class="task-mini"><span class="task-icon tone-' + FAS.toneForAction(enabledSteps[0] ? enabledSteps[0].action : "start") + '">' + icon("play") + '</span><div><strong>' + esc(task.name) + "</strong><small>" + enabledSteps.length + " 个启用的子任务 · 按列表顺序执行</small></div></div>" +
      (rows.length > 1 ? '<div class="field"><span class="mini-label">这次执行</span><div class="radio-list">' + rows.join("") + "</div></div>" : '<div class="inline-note">' + icon("info") + "<span>将按列表顺序立即执行，结果会出现在「执行记录」。</span></div>") +
      (busy ? '<div class="banner warn">' + icon("clock") + "<span>此任务已有执行请求，请等待完成后再试。</span></div>" : "") +
      "</div>";
  };

  views.pause = function (task) {
    if (task.pause_until) {
      return '<div class="pause-body"><div class="banner warn">' + icon("pause") + "<span>计划已暂停至 <strong>" + esc(FAS.planTime(task.pause_until)) + "</strong>，手动执行不受影响。</span></div><p class=\"muted-copy\">恢复后会从下一个定时时刻继续执行，不会补跑暂停期间的时段。</p></div>";
    }
    const defaultTime = new Date(Date.now() + 60 * 60 * 1000);
    defaultTime.setSeconds(0, 0);
    return '<div class="pause-body"><p class="muted-copy">暂停期间不会触发定时动作，也不会取消已经开始的执行。手动执行仍然可用。</p>' +
      '<label class="field"><span class="mini-label">暂停到</span><input class="input input-lg" type="datetime-local" id="pause-until" value="' + FAS.localInputValue(defaultTime) + '" min="' + FAS.localInputValue(new Date(Date.now() + 60000)) + '"></label>' +
      '<div class="quick-times"><button type="button" class="chip" data-pause-quick="1">1 小时后</button><button type="button" class="chip" data-pause-quick="4">4 小时后</button><button type="button" class="chip" data-pause-quick="24">明天此时</button></div></div>';
  };

  // ---------- Settings ----------
  function levelLabel(level) {
    return { active: "活动（立即亮屏）", timeSensitive: "时效性通知", passive: "被动（仅通知中心）" }[level] || level;
  }

  function fnosSettings(state) {
    const status = state.fnos;
    const busy = state.fnosBusy || "";
    if (!state.fnosLoaded && !status) {
      return '<section class="settings-card fnos-card"><div class="setting-title" data-region="title"><span class="setting-icon tone-accent">' + icon("app") + '</span><div><strong>飞牛授权</strong><p>通过飞牛管理员授权后，可控制飞牛应用与 Docker 容器。</p></div></div>' +
        '<div class="skeleton-list" data-region="loading"><div class="skeleton-row"></div><div class="skeleton-row"></div></div></section>';
    }
    const url = state.fnosUrl != null ? state.fnosUrl : ((status && status.url) || "");
    const tlsInsecure = state.fnosTls != null ? state.fnosTls : Boolean(status && status.tls_insecure);
    const authorization = state.fnosAuthorization || "";
    const code = state.fnosCode || "";
    const configured = Boolean(status && status.configured);
    const disabled = busy ? " disabled" : "";
    const tags = configured
      ? '<div class="fnos-tags" data-region="tags"><span class="state-pill ' + (status.app_center ? "ok" : "muted") + '"><i></i>应用中心 ' + (status.app_center ? "已授权" : "未授权") + '</span><span class="state-pill ' + (status.docker ? "ok" : "muted") + '"><i></i>Docker ' + (status.docker ? "已授权" : "未授权") + "</span></div>"
      : '<div class="fnos-tags" data-region="tags"><span class="state-pill muted"><i></i>尚未授权</span></div>';
    const link = authorization
      ? '<div class="fnos-auth" data-region="auth">' +
          '<div class="inline-note">' + icon("info") + "<span>打开飞牛授权页并用管理员账号登录，确认授权后，把页面显示的一次性授权码填到下方。授权码 5 分钟内有效。</span></div>" +
          '<div class="fnos-auth-link"><a class="btn btn-soft" href="' + esc(authorization) + '" target="_blank" rel="noopener noreferrer">' + icon("upload") + "打开飞牛授权页</a></div>" +
          '<label class="field"><span>一次性授权码</span><input class="input" id="fnos-code" type="password" autocomplete="off" spellcheck="false" maxlength="256" placeholder="粘贴飞牛授权页显示的一次性授权码" value="' + esc(code) + '"' + disabled + "></label>" +
          '<div class="fnos-actions"><button type="button" class="btn btn-primary" data-action="fnos-confirm"' + (busy ? " disabled" : "") + ">" + icon(busy === "confirm" ? "refresh" : "check") + (busy === "confirm" ? "授权中…" : "完成授权") + "</button></div>" +
        "</div>"
      : "";
    const feedback = state.fnosError
      ? '<div class="last-status error" data-region="feedback">' + icon("alert") + "<span>" + esc(state.fnosError) + "</span></div>"
      : (state.fnosResult ? '<div class="last-status ok" data-region="feedback">' + icon("check") + "<span>" + esc(state.fnosResult) + "</span></div>" : "");
    return '<section class="settings-card fnos-card">' +
      '<div class="setting-title" data-region="title"><span class="setting-icon tone-accent">' + icon("app") + '</span><div><strong>飞牛授权</strong><p>通过飞牛管理员的一次性授权，启用飞牛应用中心与 Docker 控制。令牌只保存在这台 NAS 的本机目录。</p></div></div>' +
      tags +
      '<div class="form-grid" data-region="form">' +
        '<label class="field span-2"><span>本机飞牛 HTTPS 地址</span><input class="input" id="fnos-url" type="url" autocomplete="off" spellcheck="false" maxlength="140" placeholder="例如 https://192.168.1.10:5667" value="' + esc(url) + '"' + disabled + "></label>" +
      "</div>" +
      '<label class="check-row" data-region="tls"><input type="checkbox" id="fnos-tls"' + (tlsInsecure ? " checked" : "") + disabled + '><span><strong>允许本机自签名证书</strong><small>飞牛默认的自签名 HTTPS 证书需要勾选。</small></span></label>' +
      '<div class="fnos-actions" data-region="actions">' +
        '<button type="button" class="btn btn-primary" data-action="fnos-begin"' + disabled + ">" + icon(busy === "begin" ? "refresh" : "right") + (busy === "begin" ? "生成中…" : (configured ? "重新授权" : "获取授权链接")) + "</button>" +
        (configured
          ? '<button type="button" class="btn btn-soft" data-action="fnos-check"' + disabled + ">" + icon(busy === "check" ? "refresh" : "refresh") + (busy === "check" ? "检测中…" : "测试连接") + "</button>" +
            '<button type="button" class="btn btn-ghost danger-text" data-action="fnos-disconnect"' + disabled + ">" + icon("trash") + (busy === "disconnect" ? "断开中…" : "断开授权") + "</button>"
          : "") +
      "</div>" +
      link +
      feedback +
    "</section>";
  }

  views.settings = function (state) {
    const theme = state.themePref || "system";
    const themeOptions = [["system", "跟随系统", "monitor"], ["light", "浅色", "sun"], ["dark", "深色", "moon"]].map(function (item) {
      return '<button type="button" class="theme-option' + (theme === item[0] ? " active" : "") + '" data-action="set-theme" data-theme="' + item[0] + '" aria-pressed="' + (theme === item[0]) + '">' + icon(item[2]) + "<span>" + item[1] + "</span>" + (theme === item[0] ? '<span class="theme-check">' + icon("check") + "</span>" : "") + "</button>";
    }).join("");
    const bark = state.bark;
    const draft = state.barkDraft || {};
    const busy = state.barkBusy || "";
    let barkBody;
    if (!bark) {
      barkBody = '<div class="skeleton-list"><div class="skeleton-row"></div><div class="skeleton-row"></div><div class="skeleton-row"></div></div>';
    } else {
      const last = bark.last;
      barkBody = '<div class="bark-head"><div class="setting-title"><span class="setting-icon tone-accent">' + icon("bell") + '</span><div><strong>失败时通过 Bark 通知</strong><p>任务执行失败后推送到你的 iPhone，成功执行不会打扰你。</p></div></div>' +
        '<button type="button" class="switch" role="switch" aria-checked="' + Boolean(draft.enabled) + '" aria-label="开启或关闭 Bark 失败通知" data-action="bark-toggle"><span></span></button></div>' +
        '<div class="form-grid">' +
          '<label class="field span-2"><span>Bark 服务器地址</span><input class="input" id="bark-server" type="url" autocomplete="off" spellcheck="false" placeholder="https://api.day.app" value="' + esc(draft.server_url || "") + '"></label>' +
          '<label class="field span-2"><span>设备 Key <em>' + (bark.key_set ? "已保存" : "必填") + '</em></span><input class="input" id="bark-key" type="password" autocomplete="new-password" spellcheck="false" placeholder="' + (bark.key_set ? "已安全保存，留空表示不修改" : "粘贴 Bark App 中的设备 Key") + '" value="' + esc(state.barkDirty ? (draft.device_key || "") : "") + '"></label>' +
          '<label class="field"><span>通知分组 <em>选填</em></span><input class="input" id="bark-group" maxlength="40" autocomplete="off" placeholder="例如 NAS" value="' + esc(draft.group || "") + '"></label>' +
          '<label class="field"><span>通知图标 <em>选填</em></span><input class="input" id="bark-icon" maxlength="300" autocomplete="off" placeholder="图标 URL" value="' + esc(draft.icon || "") + '"></label>' +
          '<label class="field"><span>通知级别</span><select class="select" id="bark-level">' + ["active", "timeSensitive", "passive"].map(function (level) {
            return '<option value="' + level + '"' + ((draft.level || "active") === level ? " selected" : "") + ">" + levelLabel(level) + "</option>";
          }).join("") + "</select></label>" +
          '<label class="field"><span>提示音 <em>选填</em></span><input class="input" id="bark-sound" maxlength="60" autocomplete="off" placeholder="默认使用 Bark 设置" value="' + esc(draft.sound || "") + '"></label>' +
        "</div>" +
        '<div class="bark-actions"><button type="button" class="btn btn-primary" data-action="bark-save"' + (busy ? " disabled" : "") + ">" + icon(busy === "save" ? "refresh" : "check") + (busy === "save" ? "保存中…" : "保存设置") + '</button><button type="button" class="btn btn-soft" data-action="bark-test"' + (busy ? " disabled" : "") + ">" + icon("bell") + (busy === "test" ? "发送中…" : "保存并发送测试") + "</button></div>" +
        (last ? '<div class="last-status ' + (last.ok ? "ok" : "error") + '">' + icon(last.ok ? "check" : "alert") + "<span><strong>" + (last.ok ? "上次发送成功" : "上次发送失败") + "</strong> · " + esc(FAS.planTime(last.at)) + "<br>" + esc(last.message) + "</span></div>" : '<div class="inline-note">' + icon("info") + "<span>设备 Key 不会回显；更换服务器地址时需要重新填写。</span></div>");
    }
    const user = state.user || {};
    const displayUser = user.username || (user.uid ? "UID " + user.uid : "—");
    return '<section class="page settings-page" aria-labelledby="page-title">' +
      '<header class="page-head" data-region="head"><div><div class="eyebrow">PREFERENCES</div><h1 id="page-title">设置</h1><p class="page-sub">外观、飞牛授权、失败通知与计划备份，都只保存在这台 NAS 上。</p></div></header>' +
      '<div class="settings-grid" data-region="settings-grid">' +
        '<section class="settings-card"><div class="setting-title"><span class="setting-icon tone-pull">' + icon("sun") + '</span><div><strong>外观</strong><p>选择适合当前环境的配色，立即生效。</p></div></div><div class="theme-options" role="group" aria-label="外观主题">' + themeOptions + "</div></section>" +
        fnosSettings(state) +
        '<section class="settings-card"><div class="bark-block">' + barkBody + "</div></section>" +
        '<section class="settings-card"><div class="setting-title"><span class="setting-icon tone-start">' + icon("download") + '</span><div><strong>计划备份</strong><p>导出全部计划为 JSON，或从备份文件恢复。导入的计划默认为未启用。</p></div></div>' +
          '<div class="backup-actions"><button type="button" class="btn btn-soft" data-action="export-plans">' + icon("download") + '导出计划</button><button type="button" class="btn btn-soft" data-action="import-plans">' + icon("upload") + '导入计划</button><input type="file" id="import-file" accept=".json,application/json" hidden></div>' +
        "</section>" +
        '<section class="settings-card system-card"><div class="setting-title"><span class="setting-icon">' + icon("info") + '</span><div><strong>系统信息</strong><p>调度服务在 NAS 本地运行，关闭页面后仍会继续执行。</p></div></div>' +
          '<dl class="info-list"><div><dt>应用版本</dt><dd>v' + esc(state.version || FAS.VERSION) + ' <span class="mini-tag soft">Rust</span></dd></div><div><dt>当前账号</dt><dd>' + esc(displayUser) + '</dd></div><div><dt>NAS 时间</dt><dd>' + esc(FAS.dateTimeFull(state.clock || new Date())) + '</dd></div><div><dt>数据存储</dt><dd>SQLite · 仅保存在本机</dd></div></dl>' +
        "</section>" +
      "</div>" +
      '<p class="settings-foot" data-region="foot">定时启停 v' + esc(state.version || FAS.VERSION) + " · 独立 Rust 实现</p>" +
    "</section>";
  };
})();
