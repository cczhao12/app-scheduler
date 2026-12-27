(function () {
  "use strict";
  const FAS = window.FAS;
  const esc = FAS.esc;
  const icon = FAS.icon;
  let serial = 0;

  function pad(n) { return String(n).padStart(2, "0"); }
  function dateInputValue(date) {
    return date.getFullYear() + "-" + pad(date.getMonth() + 1) + "-" + pad(date.getDate());
  }
  function localInputValue(date) {
    return dateInputValue(date) + "T" + pad(date.getHours()) + ":" + pad(date.getMinutes());
  }
  FAS.localInputValue = localInputValue;

  function newSchedule() {
    return { type: "weekly", mode: "daily", days: [0, 1, 2, 3, 4, 5, 6], date: "", minutes: 60, unit: "hour", times: [] };
  }

  function newStep(previous) {
    return {
      key: ++serial,
      kind: previous ? previous.kind : "app",
      target: previous ? previous.target : "",
      action: previous && previous.action === "start" ? "stop" : "start",
      enabled: true,
      open: true,
      schedules: [newSchedule()],
    };
  }

  function weeklyMode(days) {
    const sorted = (days || []).slice().sort(function (a, b) { return a - b; });
    if (sorted.length === 7) return "daily";
    if (sorted.join(",") === "0,1,2,3,4") return "workdays";
    return "weekly";
  }

  function schedulesFromRules(triggers, step) {
    const result = [];
    const ids = step.trigger_ids || [];
    function merge(schedule) {
      const key = schedule.type + "|" + (schedule.type === "weekly" ? weeklyMode(schedule.days) + ":" + schedule.days.slice().sort().join(",") : "") +
        "|" + (schedule.date || "") + "|" + (schedule.minutes || "") + "|" + (schedule.type === "interval" ? "" : "");
      const existing = result.find(function (item) { return item._key === key; });
      if (existing) {
        if (schedule.times) {
          schedule.times.forEach(function (time) { if (!existing.times.includes(time)) existing.times.push(time); });
          existing.times.sort();
        }
        return;
      }
      schedule._key = key;
      result.push(schedule);
    }
    (triggers || []).forEach(function (rule) {
      if (rule.type === "interval") {
        if (!ids.length || ids.includes(rule.id)) {
          merge({ type: "interval", minutes: rule.minutes || 60, unit: (rule.minutes || 60) % 60 === 0 ? "hour" : "minute", times: [] });
        }
        return;
      }
      const whole = !ids.length || ids.includes(rule.id);
      const times = (rule.times || []).filter(function (time, index) {
        return whole || (rule.time_ids && ids.includes(rule.time_ids[index]));
      });
      if (!times.length) return;
      if (rule.type === "once") {
        merge({ type: "once", date: rule.date || "", times: times.slice() });
      } else if (rule.type === "monthly") {
        merge({ type: "monthly", days: (rule.days || [1]).slice(), times: times.slice() });
      } else {
        merge({ type: "weekly", mode: weeklyMode(rule.days || []), days: (rule.days || []).slice(), times: times.slice() });
      }
    });
    result.forEach(function (item) { delete item._key; });
    return result;
  }

  FAS.schedulesForStep = schedulesFromRules;

  FAS.scheduleText = function (schedule) {
    if (schedule.type === "interval") {
      const minutes = Number(schedule.minutes) || 0;
      return minutes > 0 && minutes % 60 === 0 ? "每 " + minutes / 60 + " 小时" : "每 " + minutes + " 分钟";
    }
    const times = (schedule.times || []).filter(Boolean);
    const when = times.length ? " " + times.join("、") : "";
    if (schedule.type === "weekly") {
      const mode = schedule.mode || weeklyMode(schedule.days);
      if (mode === "daily") return "每天" + when;
      if (mode === "workdays") return "工作日" + when;
      return "周" + (schedule.days || []).map(function (day) { return FAS.weekdays[day]; }).join("、") + when;
    }
    if (schedule.type === "monthly") return "每月 " + (schedule.days || []).join("、") + " 日" + when;
    if (schedule.type === "once") return (schedule.date || "仅一次") + when;
    return "待设置";
  };

  function stepScheduleSummary(step, automatic) {
    if (!automatic) return "仅手动执行";
    if (!step.schedules.length) return "待设置执行时间";
    return step.schedules.map(FAS.scheduleText).join(" · ");
  }

  function canRecover(steps) {
    const enabled = steps.filter(function (step) { return step.enabled; });
    if (enabled.length !== 2) return false;
    const actions = new Set(enabled.map(function (step) { return step.action; }));
    if (actions.size !== 2 || !actions.has("start") || !actions.has("stop")) return false;
    if (enabled[0].kind !== enabled[1].kind || !enabled[0].target || enabled[0].target !== enabled[1].target) return false;
    const clocks = enabled.map(function (step) {
      if (step.schedules.length !== 1) return "";
      const schedule = step.schedules[0];
      if (schedule.type !== "weekly" || (schedule.days || []).length !== 7 || (schedule.times || []).length !== 1) return "";
      if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(schedule.times[0])) return "";
      return schedule.times[0];
    });
    return Boolean(clocks[0] && clocks[1] && clocks[0] !== clocks[1]);
  }

  function validDate(value) {
    if (!/^\d{4}-\d{2}-\d{2}$/.test(value || "")) return false;
    const date = new Date(value + "T00:00:00");
    if (isNaN(date.getTime())) return false;
    return dateInputValue(date) === value && date.getFullYear() >= 1970 && date.getFullYear() <= 9998;
  }

  function scheduleIssue(schedule) {
    if (schedule.type === "interval") {
      if (!Number.isInteger(schedule.minutes) || schedule.minutes < 1 || schedule.minutes > 10080) return "间隔应为 1 至 10080 分钟";
      return "";
    }
    if (schedule.type === "weekly" && (schedule.mode === "weekly") && !(schedule.days || []).length) return "请选择执行日";
    if (schedule.type === "monthly") {
      if (!(schedule.days || []).length) return "请填写每月执行日期";
      if (schedule.days.some(function (day) { return !Number.isInteger(day) || day < 1 || day > 31; })) return "每月日期应为 1 至 31";
    }
    if (schedule.type === "once" && !validDate(schedule.date)) return "请选择有效的执行日期";
    const times = schedule.times || [];
    if (!times.length) return "请添加至少一个执行时间";
    if (times.length > 12) return "每个周期最多 12 个执行时间";
    if (times.some(function (time) { return !/^([01]\d|2[0-3]):[0-5]\d$/.test(time); })) return "执行时间格式无效";
    if (new Set(times).size !== times.length) return "同一周期的时间不能重复";
    return "";
  }

  function buildSchedule(steps, automatic) {
    if (!automatic) {
      return {
        triggers: [],
        steps: steps.map(function (step) {
          return { kind: step.kind, target: step.target, action: step.action, enabled: step.enabled, trigger_ids: [] };
        }),
      };
    }
    const triggerMap = new Map();
    const triggers = [];
    function getTrigger(key, factory) {
      if (triggerMap.has(key)) return triggerMap.get(key);
      const trigger = factory();
      if (triggers.length >= 12) {
        throw new Error("每条计划最多安排 12 条执行时间规则，请减少时间或拆分任务");
      }
      trigger.id = "t" + (triggers.length + 1);
      triggers.push(trigger);
      triggerMap.set(key, trigger);
      return trigger;
    }
    const outSteps = steps.map(function (step) {
      const ids = [];
      step.schedules.forEach(function (schedule) {
        if (schedule.type === "interval") {
          const minutes = Number(schedule.minutes);
          const trigger = getTrigger("interval|" + minutes, function () {
            return { type: "interval", minutes: minutes };
          });
          ids.push(trigger.id);
          return;
        }
        const times = (schedule.times || []).slice().sort();
        const recurrence = schedule.type === "weekly"
          ? "weekly|" + (schedule.days || []).slice().sort(function (a, b) { return a - b; }).join(",")
          : schedule.type === "monthly"
            ? "monthly|" + (schedule.days || []).slice().sort(function (a, b) { return a - b; }).join(",")
            : "once|" + schedule.date;
        times.forEach(function (time) {
          const trigger = getTrigger(recurrence + "|" + time, function () {
            const base = { type: schedule.type, times: [time] };
            if (schedule.type === "weekly" || schedule.type === "monthly") {
              base.days = (schedule.days || []).slice().sort(function (a, b) { return a - b; });
            } else {
              base.date = schedule.date;
            }
            return base;
          });
          ids.push(trigger.id);
        });
      });
      return {
        kind: step.kind,
        target: step.target,
        action: step.action,
        enabled: step.enabled,
        trigger_ids: Array.from(new Set(ids)),
      };
    });
    return { triggers: triggers, steps: outSteps };
  }

  function validateDraft(draft) {
    if (!draft.steps.length) return { message: "请至少添加一个子任务" };
    for (let i = 0; i < draft.steps.length; i += 1) {
      const step = draft.steps[i];
      if (!step.target) return { step: step.key, message: "第 " + (i + 1) + " 个子任务还没有选择目标" };
      if (!draft.manual) {
        if (!step.schedules.length) return { step: step.key, message: "第 " + (i + 1) + " 个子任务请添加执行时间" };
        for (let j = 0; j < step.schedules.length; j += 1) {
          const issue = scheduleIssue(step.schedules[j]);
          if (issue) return { step: step.key, message: "第 " + (i + 1) + " 个子任务：" + issue };
        }
      }
    }
    return null;
  }

  function setEditorError(message) {
    if (FAS.editor) FAS.editor.error = message || "";
    const el = document.getElementById("editor-error");
    if (el) {
      el.textContent = FAS.editor && FAS.editor.error ? FAS.editor.error : "";
      el.classList.toggle("show", Boolean(FAS.editor && FAS.editor.error));
    }
  }

  function stepTargetButton(step, index) {
    const app = FAS.app && FAS.app.state;
    const label = step.target ? FAS.targetLabel(app, step.kind, step.target) : "";
    const sub = step.target && label !== step.target ? step.target : (step.kind === "app" ? "从已安装应用中选择" : "从 Docker 容器中选择");
    return '<button type="button" class="picker-trigger' + (step.target ? " has-value" : "") + '" data-ed-act="pick-target" data-step="' + index + '">' +
      '<span class="target-tile kind-' + step.kind + '">' + icon(step.kind === "app" ? "app" : "container") + "</span>" +
      '<span class="picker-copy"><strong>' + esc(step.target ? label : (step.kind === "app" ? "选择飞牛应用" : "选择 Docker 容器")) + "</strong><small>" + esc(sub) + "</small></span>" +
      icon("right", "ic-chevron") + "</button>";
  }

  function scheduleCard(schedule, stepIndex, scheduleIndex, count) {
    const typeValue = schedule.type === "weekly" ? "weekly:" + (schedule.mode || weeklyMode(schedule.days)) : schedule.type;
    let detail = "";
    if (schedule.type === "weekly" && (schedule.mode || weeklyMode(schedule.days)) === "weekly") {
      detail += '<div class="field-inline"><span class="mini-label">执行日</span><div class="day-chips">' +
        FAS.weekdays.map(function (label, day) {
          const active = (schedule.days || []).includes(day);
          return '<button type="button" class="day-chip' + (active ? " active" : "") + '" data-ed-act="toggle-day" data-step="' + stepIndex + '" data-schedule="' + scheduleIndex + '" data-day="' + day + '" aria-pressed="' + active + '">' + label + "</button>";
        }).join("") + "</div></div>";
    }
    if (schedule.type === "monthly") {
      detail += '<label class="field"><span>每月日期</span><input class="input" data-ed-field="monthly-days" data-step="' + stepIndex + '" data-schedule="' + scheduleIndex + '" inputmode="numeric" placeholder="例如 1, 15, 28" value="' + esc((schedule.days || []).join(", ")) + '"><small class="hint">多个日期用逗号分隔</small></label>';
    }
    if (schedule.type === "once") {
      detail += '<label class="field"><span>执行日期</span><input class="input" type="date" data-ed-field="date" data-step="' + stepIndex + '" data-schedule="' + scheduleIndex + '" value="' + esc(schedule.date || "") + '" min="' + dateInputValue(new Date()) + '"></label>';
    }
    if (schedule.type === "interval") {
      const unit = schedule.unit || "minute";
      const unitValue = unit === "hour" ? "hour" : "minute";
      const value = unit === "hour" ? Math.max(1, Math.round(schedule.minutes / 60)) : schedule.minutes;
      detail += '<div class="field"><span>执行间隔</span><div class="interval-row"><input class="input" type="number" inputmode="numeric" min="1" max="' + (unit === "hour" ? 168 : 10080) + '" step="1" data-ed-field="interval-value" data-step="' + stepIndex + '" data-schedule="' + scheduleIndex + '" value="' + esc(value) + '">' +
        '<select class="select interval-unit" data-ed-field="interval-unit" data-step="' + stepIndex + '" data-schedule="' + scheduleIndex + '" aria-label="间隔单位"><option value="minute"' + (unitValue === "minute" ? " selected" : "") + '>分钟</option><option value="hour"' + (unitValue === "hour" ? " selected" : "") + '>小时</option></select></div><small class="hint">按 NAS 本地时间对齐，从下一个整点间隔开始</small></div>';
    } else {
      const times = schedule.times || [];
      detail += '<div class="field"><span>执行时间</span><div class="times-editor"><div class="time-chips">' +
        (times.length ? times.map(function (time, timeIndex) {
          return '<span class="time-chip"><span>' + esc(time) + '</span><button type="button" data-ed-act="remove-time" data-step="' + stepIndex + '" data-schedule="' + scheduleIndex + '" data-time="' + timeIndex + '" aria-label="移除 ' + esc(time) + '">' + icon("x") + "</button></span>";
        }).join("") : '<span class="empty-inline">还没有执行时间</span>') +
        '</div><div class="time-add"><input class="input time-input" type="time" data-time-input="' + stepIndex + "-" + scheduleIndex + '" aria-label="添加执行时间"><button type="button" class="btn btn-soft btn-sm" data-ed-act="add-time" data-step="' + stepIndex + '" data-schedule="' + scheduleIndex + '">' + icon("plus") + "添加</button></div></div></div>";
    }
    return '<div class="sched-card">' +
      '<div class="sched-head"><span class="sched-label">执行周期 ' + (scheduleIndex + 1) + "</span>" +
      '<select class="select select-sm" data-ed-field="sched-type" data-step="' + stepIndex + '" data-schedule="' + scheduleIndex + '" aria-label="周期类型">' +
        '<option value="weekly:daily"' + (typeValue === "weekly:daily" ? " selected" : "") + ">每天</option>" +
        '<option value="weekly:workdays"' + (typeValue === "weekly:workdays" ? " selected" : "") + ">工作日</option>" +
        '<option value="weekly:weekly"' + (typeValue === "weekly:weekly" ? " selected" : "") + ">自定义星期</option>" +
        '<option value="monthly"' + (typeValue === "monthly" ? " selected" : "") + ">每月</option>" +
        '<option value="once"' + (typeValue === "once" ? " selected" : "") + ">仅一次</option>" +
        '<option value="interval"' + (typeValue === "interval" ? " selected" : "") + ">固定间隔</option>" +
      "</select>" +
      '<button type="button" class="icon-btn icon-btn-sm danger" data-ed-act="del-schedule" data-step="' + stepIndex + '" data-schedule="' + scheduleIndex + '" aria-label="删除这个执行周期"' + (count <= 1 ? " disabled" : "") + ">" + icon("trash") + "</button></div>" +
      detail + "</div>";
  }

  function stepCard(step, index, draft) {
    const automatic = !draft.manual;
    const label = step.target ? FAS.targetLabel(FAS.app && FAS.app.state, step.kind, step.target) : "选择目标";
    const summary = stepScheduleSummary(step, automatic);
    let body = "";
    if (step.open) {
      const actions = step.kind === "container" ? ["start", "stop", "pull"] : ["start", "stop"];
      body = '<div class="edit-step-body">' +
        '<div class="field"><span class="mini-label">目标类型</span><div class="seg">' +
          '<button type="button" class="' + (step.kind === "app" ? "active" : "") + '" data-ed-act="set-kind" data-step="' + index + '" data-kind="app">' + icon("app") + "飞牛应用</button>" +
          '<button type="button" class="' + (step.kind === "container" ? "active" : "") + '" data-ed-act="set-kind" data-step="' + index + '" data-kind="container">' + icon("container") + "Docker 容器</button>" +
        "</div></div>" +
        '<div class="field"><span class="mini-label">目标</span>' + stepTargetButton(step, index) + "</div>" +
        '<div class="field"><span class="mini-label">动作</span><div class="seg seg-' + actions.length + '">' +
          actions.map(function (action) {
            return '<button type="button" class="' + (step.action === action ? "active tone-" + FAS.toneForAction(action) : "") + '" data-ed-act="set-action" data-step="' + index + '" data-action="' + action + '">' + FAS.actionLabel(action) + "</button>";
          }).join("") +
        "</div></div>";
      if (automatic) {
        body += '<div class="field sched-field"><div class="field-head"><span class="mini-label">执行时间</span><span class="hint">' + esc(summary) + "</span></div>" +
          '<div class="sched-list">' + step.schedules.map(function (schedule, scheduleIndex) {
            return scheduleCard(schedule, index, scheduleIndex, step.schedules.length);
          }).join("") + "</div>" +
          '<button type="button" class="btn btn-ghost btn-sm btn-block add-sched" data-ed-act="add-schedule" data-step="' + index + '">' + icon("plus") + "添加另一个周期</button></div>";
      } else {
        body += '<div class="inline-note">' + icon("info") + "<span>当前任务仅手动执行，切换到「按计划执行」后可设置时间。</span></div>";
      }
      body += '<div class="step-tools">' +
        '<button type="button" class="btn btn-ghost btn-sm" data-ed-act="move-step" data-step="' + index + '" data-dir="-1"' + (index === 0 ? " disabled" : "") + ">" + icon("arrowUp") + "上移</button>" +
        '<button type="button" class="btn btn-ghost btn-sm" data-ed-act="move-step" data-step="' + index + '" data-dir="1"' + (index === draft.steps.length - 1 ? " disabled" : "") + ">" + icon("arrowDown") + "下移</button>" +
        '<button type="button" class="btn btn-ghost btn-sm danger-text" data-ed-act="del-step" data-step="' + index + '"' + (draft.steps.length <= 1 ? " disabled" : "") + ">" + icon("trash") + "删除子任务</button>" +
      "</div></div>";
    }
    return '<article class="edit-step' + (step.open ? " open" : "") + (step.enabled ? "" : " is-disabled") + '">' +
      '<div class="edit-step-head">' +
        '<button type="button" class="step-head-main" data-ed-act="toggle-step" data-step="' + index + '" aria-expanded="' + step.open + '">' +
          '<span class="step-num">' + (index + 1) + "</span>" +
          '<span class="step-head-copy"><strong><span class="act-badge tone-' + FAS.toneForAction(step.action) + '">' + FAS.actionLabel(step.action) + "</span>" + esc(label) + "</strong><small>" + esc(summary) + "</small></span>" +
          icon(step.open ? "up" : "down", "ic-chevron") +
        "</button>" +
        '<button type="button" class="switch switch-sm" role="switch" aria-checked="' + step.enabled + '" aria-label="启用第 ' + (index + 1) + ' 个子任务" data-ed-act="toggle-step-enabled" data-step="' + index + '"><span></span></button>' +
      "</div>" + body + "</article>";
  }

  function renderEditor() {
    const d = FAS.editor;
    if (!d) return;
    const content = document.getElementById("sheet-content");
    if (!content) return;
    const recoverable = canRecover(d.steps);
    const resumeChecked = d.resumeOnBoot && recoverable;
    content.innerHTML =
      '<div class="editor-top">' +
        '<label class="field"><span class="mini-label">任务名称</span><input class="input input-lg" id="ed-name" data-ed-top="name" maxlength="60" autocomplete="off" placeholder="例如：影视每天启停" value="' + esc(d.name) + '"></label>' +
        '<div class="editor-flags">' +
          '<button type="button" class="flag-card' + (d.enabled ? " active" : "") + '" role="switch" aria-checked="' + d.enabled + '" data-ed-act="toggle-enabled"><span class="flag-dot"></span><span><strong>启用计划</strong><small>' + (d.enabled ? "到点自动执行" : "保存后保持停用") + "</small></span></button>" +
          '<button type="button" class="flag-card' + (d.manual ? " active" : "") + '" role="switch" aria-checked="' + d.manual + '" data-ed-act="toggle-manual"><span class="flag-dot"></span><span><strong>仅手动执行</strong><small>' + (d.manual ? "不会自动触发" : "按下方时间自动执行") + "</small></span></button>" +
        "</div>" +
      "</div>" +
      (d.manual ? '<div class="inline-note">' + icon("info") + "<span>手动模式会移除全部执行时间；切回后再重新设置时间即可。</span></div>" : "") +
      '<div class="editor-steps">' + d.steps.map(function (step, index) { return stepCard(step, index, d); }).join("") + "</div>" +
      '<button type="button" class="btn btn-soft btn-block add-step-btn" data-ed-act="add-step"' + (d.steps.length >= 16 ? " disabled" : "") + ">" + icon("plus") + "添加子任务</button>" +
      '<label class="boot-option' + (recoverable ? "" : " disabled") + '"><input type="checkbox" data-ed-top="resume"' + (resumeChecked ? " checked" : "") + (recoverable ? "" : " disabled") + '><span><strong>开机后恢复当前时段</strong><small>' + (recoverable ? "NAS 重启后，按当前时段自动补做一次启动或停止。" : "需要同一目标的每天启动和每天停止各一条。") + "</small></span></label>";
    setEditorError(d.error);
  }

  function stepAt(d, element) {
    return d.steps[Number(element.dataset.step)];
  }

  function clearEditorError() {
    if (FAS.editor && FAS.editor.error) setEditorError("");
  }

  function handleEditorClick(event) {
    const d = FAS.editor;
    if (!d) return;
    const button = event.target.closest("[data-ed-act]");
    if (!button || !event.currentTarget.contains(button)) return;
    const act = button.dataset.edAct;
    const index = Number(button.dataset.step);
    const step = d.steps[index];
    clearEditorError();
    if (act === "toggle-step" && step) {
      step.open = !step.open;
      renderEditor();
    } else if (act === "toggle-enabled") {
      d.enabled = !d.enabled;
      renderEditor();
    } else if (act === "toggle-manual") {
      d.manual = !d.manual;
      if (d.manual) d.resumeOnBoot = false;
      renderEditor();
    } else if (act === "toggle-step-enabled" && step) {
      step.enabled = !step.enabled;
      renderEditor();
    } else if (act === "set-kind" && step) {
      const kind = button.dataset.kind;
      if (step.kind !== kind) {
        step.kind = kind;
        step.target = "";
        step.action = "start";
        renderEditor();
      }
    } else if (act === "set-action" && step) {
      step.action = button.dataset.action;
      renderEditor();
    } else if (act === "pick-target" && step) {
      openTargetPicker(step.kind, step.target, function (item) {
        step.target = item.id;
        if (d.saving) return;
        renderEditor();
      });
    } else if (act === "add-step") {
      if (d.steps.length >= 16) { FAS.toast("最多添加 16 个子任务", "error"); return; }
      d.steps.forEach(function (item) { item.open = false; });
      const added = newStep(d.steps[d.steps.length - 1]);
      d.steps.push(added);
      renderEditor();
      window.setTimeout(function () {
        const cards = document.querySelectorAll(".edit-step");
        if (cards.length) cards[cards.length - 1].scrollIntoView({ block: "nearest", behavior: "smooth" });
      }, 30);
    } else if (act === "del-step" && step) {
      if (d.steps.length <= 1) return;
      d.steps.splice(index, 1);
      renderEditor();
    } else if (act === "move-step" && step) {
      const target = index + Number(button.dataset.dir);
      if (target < 0 || target >= d.steps.length) return;
      const temp = d.steps[target];
      d.steps[target] = d.steps[index];
      d.steps[index] = temp;
      renderEditor();
    } else if (act === "toggle-day" && step) {
      const schedule = step.schedules[Number(button.dataset.schedule)];
      if (!schedule) return;
      const day = Number(button.dataset.day);
      if (schedule.days.includes(day)) schedule.days = schedule.days.filter(function (value) { return value !== day; });
      else schedule.days = schedule.days.concat(day).sort(function (a, b) { return a - b; });
      renderEditor();
    } else if (act === "add-schedule" && step) {
      step.schedules.push(newSchedule());
      renderEditor();
    } else if (act === "del-schedule" && step) {
      if (step.schedules.length <= 1) return;
      step.schedules.splice(Number(button.dataset.schedule), 1);
      renderEditor();
    } else if (act === "remove-time" && step) {
      const schedule = step.schedules[Number(button.dataset.schedule)];
      if (!schedule) return;
      schedule.times.splice(Number(button.dataset.time), 1);
      renderEditor();
    } else if (act === "add-time" && step) {
      const scheduleIndex = Number(button.dataset.schedule);
      const schedule = step.schedules[scheduleIndex];
      const input = document.querySelector('[data-time-input="' + index + "-" + scheduleIndex + '"]');
      addTimeToSchedule(step, schedule, input);
    }
  }

  function addTimeToSchedule(step, schedule, input) {
    if (!schedule || !input) return;
    const value = input.value;
    if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(value)) { FAS.toast("请选择有效的执行时间", "error"); return; }
    if (schedule.times.includes(value)) { FAS.toast("这个时间已经添加过了", "error"); return; }
    if (schedule.times.length >= 12) { FAS.toast("每个周期最多 12 个执行时间", "error"); return; }
    schedule.times.push(value);
    schedule.times.sort();
    renderEditor();
  }

  function parseDays(text) {
    const parts = String(text || "").split(/[,，\s]+/).filter(Boolean);
    const days = [];
    parts.forEach(function (part) {
      const value = Number(part);
      if (Number.isInteger(value)) days.push(value);
    });
    return Array.from(new Set(days)).sort(function (a, b) { return a - b; });
  }

  function handleEditorInput(event) {
    const d = FAS.editor;
    if (!d) return;
    const el = event.target;
    if (el.dataset.edTop === "name") {
      d.name = el.value;
      clearEditorError();
      return;
    }
    if (el.dataset.edField === "interval-value") {
      const step = d.steps[Number(el.dataset.step)];
      const schedule = step && step.schedules[Number(el.dataset.schedule)];
      if (!schedule) return;
      const number = parseInt(el.value, 10);
      const factor = (schedule.unit || "minute") === "hour" ? 60 : 1;
      schedule.minutes = Number.isFinite(number) ? number * factor : 0;
      clearEditorError();
      return;
    }
    if (el.dataset.edField === "monthly-days") {
      const step = d.steps[Number(el.dataset.step)];
      const schedule = step && step.schedules[Number(el.dataset.schedule)];
      if (schedule) schedule.days = parseDays(el.value);
      clearEditorError();
    }
  }

  function handleEditorChange(event) {
    const d = FAS.editor;
    if (!d) return;
    const el = event.target;
    if (el.dataset.edTop === "resume") {
      d.resumeOnBoot = el.checked;
      return;
    }
    const step = d.steps[Number(el.dataset.step)];
    const schedule = step && step.schedules[Number(el.dataset.schedule)];
    if (!schedule) return;
    const field = el.dataset.edField;
    if (field === "sched-type") {
      const value = el.value;
      if (value === "weekly:daily") {
        schedule.type = "weekly"; schedule.mode = "daily"; schedule.days = [0, 1, 2, 3, 4, 5, 6];
      } else if (value === "weekly:workdays") {
        schedule.type = "weekly"; schedule.mode = "workdays"; schedule.days = [0, 1, 2, 3, 4];
      } else if (value === "weekly:weekly") {
        schedule.type = "weekly"; schedule.mode = "weekly";
        if ((schedule.days || []).length === 7 || !(schedule.days || []).length) schedule.days = [0];
      } else if (value === "monthly") {
        schedule.type = "monthly"; schedule.mode = ""; if (!(schedule.days || []).length || schedule.days.length === 7) schedule.days = [1];
      } else if (value === "once") {
        schedule.type = "once"; schedule.mode = "";
        if (!schedule.date) {
          const tomorrow = new Date(); tomorrow.setDate(tomorrow.getDate() + 1);
          schedule.date = dateInputValue(tomorrow);
        }
      } else if (value === "interval") {
        schedule.type = "interval"; schedule.mode = "";
        schedule.minutes = 60; schedule.unit = "hour"; schedule.times = [];
      }
      clearEditorError();
      renderEditor();
    } else if (field === "date") {
      schedule.date = el.value;
      clearEditorError();
    } else if (field === "interval-unit") {
      const numberInput = document.querySelector('[data-ed-field="interval-value"][data-step="' + el.dataset.step + '"][data-schedule="' + el.dataset.schedule + '"]');
      const number = numberInput ? parseInt(numberInput.value, 10) : NaN;
      schedule.unit = el.value;
      const factor = schedule.unit === "hour" ? 60 : 1;
      schedule.minutes = Number.isFinite(number) ? number * factor : 0;
      clearEditorError();
      renderEditor();
    }
  }

  function handleEditorKeydown(event) {
    if (event.key !== "Enter") return;
    const el = event.target;
    if (el.matches && el.matches("[data-time-input]")) {
      event.preventDefault();
      const parts = el.dataset.timeInput.split("-");
      const step = FAS.editor.steps[Number(parts[0])];
      const schedule = step && step.schedules[Number(parts[1])];
      addTimeToSchedule(step, schedule, el);
    }
  }

  async function saveEditor() {
    const d = FAS.editor;
    if (!d || FAS.sheet.busy) return;
    const issue = validateDraft(d);
    if (issue) {
      const failed = d.steps.find(function (step) { return step.key === issue.step; });
      if (failed) failed.open = true;
      setEditorError(issue.message);
      renderEditor();
      setEditorError(issue.message);
      return;
    }
    let schedule;
    try {
      schedule = buildSchedule(d.steps, !d.manual);
    } catch (error) {
      setEditorError(error.message);
      return;
    }
    const first = d.steps[0];
    const app = FAS.app && FAS.app.state;
    const fallbackName = FAS.targetLabel(app, first.kind, first.target) || first.target || "未命名任务";
    const payload = {
      name: (d.name.trim() || fallbackName).slice(0, 60),
      enabled: d.enabled,
      resume_on_boot: Boolean(d.resumeOnBoot && canRecover(d.steps)),
      triggers: schedule.triggers,
      steps: schedule.steps,
    };
    const saveButton = document.querySelector("[data-ed-save]");
    FAS.setSheetBusy(true);
    d.saving = true;
    if (saveButton) { saveButton.disabled = true; saveButton.classList.add("loading"); }
    try {
      if (d.id) await FAS.api("tasks/" + d.id + "/edit", payload);
      else await FAS.api("tasks", payload);
      FAS.setSheetBusy(false);
      FAS.closeSheet(true);
      FAS.toast(d.id ? "计划已更新" : "计划已创建", "success");
      if (FAS.app && FAS.app.refresh) FAS.app.refresh({ silent: true });
    } catch (error) {
      d.saving = false;
      FAS.setSheetBusy(false);
      if (saveButton) { saveButton.disabled = false; saveButton.classList.remove("loading"); }
      setEditorError(error.message || "保存失败");
    }
  }

  FAS.openTaskEditor = function (task, options) {
    options = options || {};
    const copying = Boolean(options.copy);
    let d;
    if (task) {
      let steps = (task.steps || []).filter(function (step) {
        return step.kind === "app" || (step.kind === "container" && ["start", "stop", "pull"].includes(step.action));
      }).map(function (step, index) {
        let schedules = schedulesFromRules(task.triggers || [], step);
        if (!schedules.length && (task.triggers || []).length && step.enabled !== false) schedules = [newSchedule()];
        return {
          key: ++serial, kind: step.kind, target: step.target, action: step.action,
          enabled: step.enabled !== false, open: index === 0, schedules: schedules,
        };
      });
      if (!steps.length) steps = [newStep()];
      let name = task.name + (copying ? " 副本" : "");
      if (name.length > 60) name = name.slice(0, 60);
      d = {
        id: copying ? null : task.id,
        copying: copying,
        name: name,
        enabled: copying ? false : Boolean(task.enabled),
        manual: !(task.triggers || []).length,
        resumeOnBoot: Boolean(task.resume_on_boot) && !copying,
        steps: steps,
        error: "",
        saving: false,
      };
    } else {
      d = {
        id: null, copying: false, name: "", enabled: true, manual: false, resumeOnBoot: false,
        steps: [newStep()], error: "", saving: false,
      };
    }
    FAS.editor = d;
    FAS.openSheet({
      title: copying ? "复制计划" : task ? "编辑任务" : "新建任务",
      subtitle: "同一时间触发的子任务，按列表顺序依次执行。",
      size: "lg",
      content: "",
      footer: '<div class="sheet-error" id="editor-error" role="alert"></div>' +
        '<button type="button" class="btn btn-ghost" data-ed-cancel>取消</button>' +
        '<button type="button" class="btn btn-primary" data-ed-save>' + icon("check") + "保存任务</button>",
      onClose: function () {
        FAS.editor = null;
        if (FAS.app && FAS.app.refresh) FAS.app.refresh({ silent: true });
      },
      onMount: function (root) {
        const content = root.querySelector("#sheet-content");
        content.addEventListener("click", handleEditorClick);
        content.addEventListener("input", handleEditorInput);
        content.addEventListener("change", handleEditorChange);
        content.addEventListener("keydown", handleEditorKeydown);
        root.querySelector("[data-ed-cancel]").addEventListener("click", function () { FAS.closeSheet(); });
        root.querySelector("[data-ed-save]").addEventListener("click", saveEditor);
        renderEditor();
      },
    });
  };

  // ---------- Target picker ----------
  function targetAvatar(item, kind) {
    const label = item.label || item.id || "?";
    const first = Array.from(label)[0] || "?";
    return '<span class="target-avatar kind-' + kind + '">' + esc(first.toUpperCase()) + "</span>";
  }

  function openTargetPicker(kind, selected, onSelect) {
    const title = kind === "app" ? "选择飞牛应用" : "选择 Docker 容器";
    FAS.openPickerLayer(
      '<header class="picker-head"><div><h2>' + title + '</h2><p>点选后立即填入当前子任务</p></div><button type="button" class="icon-btn" data-picker-close aria-label="关闭">' + icon("x") + "</button></header>" +
      '<div class="picker-tools"><div class="search-box">' + icon("search") + '<input id="picker-search" type="search" placeholder="搜索名称或标识" autocomplete="off" aria-label="搜索目标"></div>' +
      '<button type="button" class="icon-btn" data-picker-refresh aria-label="刷新目标列表">' + icon("refresh") + "</button></div>" +
      '<div id="picker-note"></div><div class="picker-list" id="picker-list"></div>'
    );
    const overlay = document.getElementById("overlay-root");
    const listEl = overlay.querySelector("#picker-list");
    const noteEl = overlay.querySelector("#picker-note");
    const searchEl = overlay.querySelector("#picker-search");
    let items = [];
    let loadError = "";

    function draw() {
      const query = searchEl.value.trim().toLowerCase();
      if (loadError && !items.length) {
        noteEl.innerHTML = "";
        listEl.innerHTML = '<div class="picker-message error">' + icon("alert") + "<p>" + esc(loadError) + '</p><button type="button" class="btn btn-soft btn-sm" data-picker-retry>重试</button></div>';
        return;
      }
      const filtered = items.filter(function (item) {
        return !query || String(item.label || "").toLowerCase().includes(query) || String(item.id || "").toLowerCase().includes(query) || String(item.image || "").toLowerCase().includes(query);
      });
      let note = "";
      if (loadError) note = '<div class="picker-banner error">' + icon("alert") + "<span>" + esc(loadError) + "，当前显示上次读取的列表。</span></div>";
      else if (selected && !items.some(function (item) { return item.id === selected; })) note = '<div class="picker-banner warn">' + icon("info") + "<span>当前目标 " + esc(selected) + " 已不在列表中，请重新选择。</span></div>";
      noteEl.innerHTML = note;
      if (!filtered.length) {
        listEl.innerHTML = '<div class="picker-message">' + icon("search") + "<p>" + (items.length ? "没有匹配的目标" : (kind === "app" ? "没有发现已安装的飞牛应用" : "没有发现 Docker 容器")) + "</p></div>";
        return;
      }
      listEl.innerHTML = '<div class="picker-count">共 ' + filtered.length + " 个目标</div>" + filtered.map(function (item) {
        const active = item.id === selected;
        const sub = kind === "app" ? item.id : (item.image || item.id);
        return '<button type="button" class="picker-row' + (active ? " active" : "") + '" data-picker-id="' + esc(item.id) + '" aria-pressed="' + active + '">' +
          targetAvatar(item, kind) +
          '<span class="picker-row-copy"><strong>' + esc(item.label || item.id) + "</strong><small>" + esc(sub) + "</small></span>" +
          (active ? '<span class="picker-check">' + icon("check") + "</span>" : "") + "</button>";
      }).join("");
    }

    async function load(force) {
      loadError = "";
      if (!items.length || force) {
        listEl.innerHTML = '<div class="skeleton-list">' + '<div class="skeleton-row"></div>'.repeat(5) + "</div>";
        noteEl.innerHTML = "";
      }
      try {
        const result = await FAS.api("targets/" + kind + (force ? "" : ""));
        if (result.ok) {
          items = result.items || [];
          const app = FAS.app && FAS.app.state;
          if (app) { app.targets[kind] = items; if (app.targetErrors) app.targetErrors[kind] = ""; }
        } else {
          loadError = result.message || "无法读取目标列表";
          const app = FAS.app && FAS.app.state;
          if (!items.length && app && app.targets[kind]) items = app.targets[kind];
        }
      } catch (error) {
        loadError = error.message || "无法读取目标列表";
      }
      draw();
    }

    overlay.querySelector("[data-picker-close]").addEventListener("click", function () { FAS.closePicker(); });
    overlay.querySelector("[data-picker-refresh]").addEventListener("click", function () { load(true); });
    searchEl.addEventListener("input", draw);
    listEl.addEventListener("click", function (event) {
      const retry = event.target.closest("[data-picker-retry]");
      if (retry) { load(true); return; }
      const row = event.target.closest("[data-picker-id]");
      if (!row) return;
      const item = items.find(function (entry) { return entry.id === row.dataset.pickerId; });
      if (!item) return;
      FAS.closePicker(true);
      onSelect(item);
    });
    load(false);
    window.setTimeout(function () { try { searchEl.focus({ preventScroll: true }); } catch (e) { /* ignore */ } }, 80);
  }

  // ---------- Daily template ----------
  function renderTemplate() {
    const t = FAS.template;
    const content = document.getElementById("sheet-content");
    if (!content) return;
    const app = FAS.app && FAS.app.state;
    const label = t.target ? FAS.targetLabel(app, t.kind, t.target) : "";
    const sub = t.target && label !== t.target ? t.target : (t.kind === "app" ? "从已安装应用中选择" : "从 Docker 容器中选择");
    content.innerHTML =
      '<div class="template-intro"><div class="template-icon">' + icon("clock") + '</div><div><strong>一条计划，两个时间点</strong><p>选择目标并填好启动、停止时间，剩下的事情交给 NAS。</p></div></div>' +
      '<div class="field"><span class="mini-label">目标类型</span><div class="seg"><button type="button" class="' + (t.kind === "app" ? "active" : "") + '" data-tpl="kind" data-kind="app">' + icon("app") + '飞牛应用</button><button type="button" class="' + (t.kind === "container" ? "active" : "") + '" data-tpl="kind" data-kind="container">' + icon("container") + "Docker 容器</button></div></div>" +
      '<div class="field"><span class="mini-label">目标</span><button type="button" class="picker-trigger' + (t.target ? " has-value" : "") + '" data-tpl="pick"><span class="target-tile kind-' + t.kind + '">' + icon(t.kind === "app" ? "app" : "container") + '</span><span class="picker-copy"><strong>' + esc(t.target ? label : (t.kind === "app" ? "选择飞牛应用" : "选择 Docker 容器")) + "</strong><small>" + esc(sub) + '</small></span>' + icon("right", "ic-chevron") + "</button></div>" +
      '<div class="template-times"><label class="field"><span class="mini-label">启动时间</span><input class="input time-big" type="time" data-tpl="start" value="' + esc(t.start) + '"></label>' +
      '<div class="time-arrow">' + icon("right") + '</div><label class="field"><span class="mini-label">停止时间</span><input class="input time-big" type="time" data-tpl="stop" value="' + esc(t.stop) + '"></label></div>' +
      '<label class="field"><span class="mini-label">任务名称 <em>选填</em></span><input class="input" data-tpl="name" maxlength="60" autocomplete="off" placeholder="默认使用目标名称" value="' + esc(t.name) + '"></label>' +
      '<button type="button" class="flag-card' + (t.enabled ? " active" : "") + '" role="switch" aria-checked="' + t.enabled + '" data-tpl="enabled"><span class="flag-dot"></span><span><strong>创建后立即启用</strong><small>' + (t.enabled ? "每天按这两个时间自动执行" : "保存为停用状态") + "</small></span></button>";
  }

  function setTemplateError(message) {
    if (FAS.template) FAS.template.error = message || "";
    const el = document.getElementById("template-error");
    if (el) {
      el.textContent = message || "";
      el.classList.toggle("show", Boolean(message));
    }
  }

  async function saveTemplate() {
    const t = FAS.template;
    if (!t || FAS.sheet.busy) return;
    if (!t.target) { setTemplateError("请先选择要控制的目标"); return; }
    if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(t.start)) { setTemplateError("请填写启动时间"); return; }
    if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(t.stop)) { setTemplateError("请填写停止时间"); return; }
    if (t.start === t.stop) { setTemplateError("启动时间和停止时间应分开设置"); return; }
    const startSchedule = Object.assign(newSchedule(), { times: [t.start] });
    const stopSchedule = Object.assign(newSchedule(), { times: [t.stop] });
    const draft = {
      manual: false,
      steps: [
        { kind: t.kind, target: t.target, action: "start", enabled: true, schedules: [startSchedule] },
        { kind: t.kind, target: t.target, action: "stop", enabled: true, schedules: [stopSchedule] },
      ],
    };
    const schedule = buildSchedule(draft.steps, true);
    const app = FAS.app && FAS.app.state;
    const fallback = (FAS.targetLabel(app, t.kind, t.target) || t.target) + " · 每天启停";
    const payload = {
      name: (t.name.trim() || fallback).slice(0, 60),
      enabled: t.enabled,
      resume_on_boot: false,
      triggers: schedule.triggers,
      steps: schedule.steps,
    };
    const button = document.querySelector("[data-tpl-save]");
    FAS.setSheetBusy(true);
    if (button) { button.disabled = true; button.classList.add("loading"); }
    try {
      await FAS.api("tasks", payload);
      FAS.setSheetBusy(false);
      FAS.closeSheet(true);
      FAS.toast("每天启停计划已创建", "success");
      if (FAS.app && FAS.app.refresh) FAS.app.refresh({ silent: true });
    } catch (error) {
      FAS.setSheetBusy(false);
      if (button) { button.disabled = false; button.classList.remove("loading"); }
      setTemplateError(error.message || "保存失败");
    }
  }

  FAS.openDailyTemplate = function () {
    FAS.template = { kind: "app", target: "", start: "12:00", stop: "22:00", name: "", enabled: true, error: "" };
    FAS.openSheet({
      title: "每天启停",
      subtitle: "最快的方式：到点启动，到点停止。",
      size: "md",
      content: "",
      footer: '<div class="sheet-error" id="template-error" role="alert"></div>' +
        '<button type="button" class="btn btn-ghost" data-tpl-cancel>取消</button>' +
        '<button type="button" class="btn btn-primary" data-tpl-save>' + icon("check") + "创建计划</button>",
      onClose: function () { FAS.template = null; if (FAS.app && FAS.app.refresh) FAS.app.refresh({ silent: true }); },
      onMount: function (root) {
        const content = root.querySelector("#sheet-content");
        content.addEventListener("click", function (event) {
          const t = FAS.template;
          if (!t) return;
          const kindBtn = event.target.closest('[data-tpl="kind"]');
          if (kindBtn) {
            if (t.kind !== kindBtn.dataset.kind) { t.kind = kindBtn.dataset.kind; t.target = ""; setTemplateError(""); renderTemplate(); }
            return;
          }
          if (event.target.closest('[data-tpl="pick"]')) {
            openTargetPicker(t.kind, t.target, function (item) {
              t.target = item.id;
              setTemplateError("");
              renderTemplate();
            });
            return;
          }
          if (event.target.closest('[data-tpl="enabled"]')) {
            t.enabled = !t.enabled;
            renderTemplate();
          }
        });
        content.addEventListener("input", function (event) {
          const t = FAS.template;
          if (!t) return;
          const field = event.target.dataset.tpl;
          if (field === "start" || field === "stop" || field === "name") { t[field] = event.target.value; setTemplateError(""); }
        });
        root.querySelector("[data-tpl-cancel]").addEventListener("click", function () { FAS.closeSheet(); });
        root.querySelector("[data-tpl-save]").addEventListener("click", saveTemplate);
        renderTemplate();
      },
    });
  };

  FAS.openTargetPicker = openTargetPicker;
})();
