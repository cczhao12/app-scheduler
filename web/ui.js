(function () {
  "use strict";
  const FAS = (window.FAS = window.FAS || {});
  const PREFIX_MATCH = /^\/app\/fn-app-scheduler(?=\/|$)/.exec(window.location.pathname || "");
  FAS.API_ROOT = PREFIX_MATCH ? "/app/fn-app-scheduler" : "";
  FAS.VERSION = "0.3.1";

  const ICONS = {
    tasks: '<rect x="3" y="5" width="18" height="16" rx="4"/><path d="M8 3v4M16 3v4M3 10h18"/><path d="m9 15 2 2 4-4"/>',
    preview: '<path d="M4 7h16M4 12h9M4 17h6"/><circle cx="17.5" cy="15.5" r="3.5"/><path d="M17.5 13.8v1.9l1.2.8"/>',
    runs: '<path d="M3.5 12a8.5 8.5 0 1 0 2.8-6.3L3.5 8"/><path d="M3.5 3.5V8h4.5"/><path d="M12 7.5V12l3 1.8"/>',
    settings: '<path d="M4 7h9M18.5 7H20M4 17h1.5M10.5 17H20"/><circle cx="15.5" cy="7" r="2.2"/><circle cx="8" cy="17" r="2.2"/>',
    plus: '<path d="M12 5v14M5 12h14"/>',
    search: '<circle cx="11" cy="11" r="7"/><path d="m20 20-3.6-3.6"/>',
    refresh: '<path d="M20 11a8 8 0 0 0-14.6-3.8L4 9"/><path d="M4 4v5h5"/><path d="M4 13a8 8 0 0 0 14.6 3.8L20 15"/><path d="M20 20v-5h-5"/>',
    edit: '<path d="M4 20h4L18.5 9.5a2.1 2.1 0 0 0-3-3L5 17v3Z"/><path d="m13.5 6.5 3 3"/>',
    play: '<path d="M8 5.5v13l10-6.5-10-6.5Z"/>',
    more: '<circle cx="5" cy="12" r="1.4"/><circle cx="12" cy="12" r="1.4"/><circle cx="19" cy="12" r="1.4"/>',
    pause: '<path d="M8 5v14M16 5v14"/>',
    skip: '<path d="m5 6 7 6-7 6V6ZM13 6l6 6-6 6V6Z"/>',
    copy: '<rect x="8" y="8" width="12" height="12" rx="3"/><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2"/>',
    trash: '<path d="M4 7h16M9 7V5h6v2M7 7l1 13h8l1-13M10 11v5M14 11v5"/>',
    check: '<path d="m5 12.5 4.2 4.2L19 7"/>',
    x: '<path d="M6 6l12 12M18 6 6 18"/>',
    down: '<path d="m6 9 6 6 6-6"/>',
    up: '<path d="m6 15 6-6 6 6"/>',
    right: '<path d="m9 6 6 6-6 6"/>',
    app: '<rect x="4" y="4" width="6.5" height="6.5" rx="2"/><rect x="13.5" y="4" width="6.5" height="6.5" rx="2"/><rect x="4" y="13.5" width="6.5" height="6.5" rx="2"/><rect x="13.5" y="13.5" width="6.5" height="6.5" rx="2"/>',
    container: '<path d="m12 3 8 4.5v9L12 21l-8-4.5v-9L12 3Z"/><path d="m4.3 7.7 7.7 4.4 7.7-4.4M12 12.1V21"/>',
    bell: '<path d="M6 9a6 6 0 1 1 12 0c0 5 2 6 2 6H4s2-1 2-6Z"/><path d="M10 19a2.2 2.2 0 0 0 4 0"/>',
    download: '<path d="M12 4v11M7.5 11.5 12 16l4.5-4.5M4 20h16"/>',
    upload: '<path d="M12 16V5M7.5 9.5 12 5l4.5 4.5M4 20h16"/>',
    sun: '<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M18.7 5.3l-1.4 1.4M6.7 17.3l-1.4 1.4"/>',
    moon: '<path d="M20 14.2A8.2 8.2 0 0 1 9.8 4a8.5 8.5 0 1 0 10.2 10.2Z"/>',
    monitor: '<rect x="3" y="4" width="18" height="13" rx="3"/><path d="M8 21h8M12 17v4"/>',
    clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3.2 2"/>',
    alert: '<path d="M12 4 3.5 19h17L12 4Z"/><path d="M12 9.5v4.2M12 16.6v.2"/>',
    info: '<circle cx="12" cy="12" r="9"/><path d="M12 11v5M12 8v.2"/>',
    calendar: '<rect x="3" y="5" width="18" height="16" rx="4"/><path d="M8 3v4M16 3v4M3 10h18"/>',
    stop: '<rect x="6" y="6" width="12" height="12" rx="2.5"/>',
    bolt: '<path d="m13 3-8 10h6l-1 8 8-10h-6l1-8Z"/>',
    chevron: '<path d="m6 9 6 6 6-6"/>',
    arrowUp: '<path d="M12 19V5M6.5 10.5 12 5l5.5 5.5"/>',
    arrowDown: '<path d="M12 5v14M6.5 13.5 12 19l5.5-5.5"/>',
  };

  FAS.icon = function (name, extraClass) {
    const body = ICONS[name] || ICONS.info;
    return '<svg class="ic ' + (extraClass || "") + '" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">' + body + "</svg>";
  };

  FAS.esc = function (value) {
    return String(value == null ? "" : value)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  };

  FAS.api = async function (path, payload) {
    const options = { cache: "no-store", headers: {} };
    if (payload !== undefined) {
      options.method = "POST";
      options.headers["Content-Type"] = "application/json";
      options.headers["X-Scheduler-Request"] = "1";
      options.body = JSON.stringify(payload);
    }
    let response;
    try {
      response = await fetch(FAS.API_ROOT + "/api/" + path, options);
    } catch (error) {
      throw new Error("连接失败，请检查应用是否正在运行");
    }
    let data = null;
    try {
      data = await response.json();
    } catch (error) {
      data = null;
    }
    if (!response.ok) {
      throw new Error((data && data.error) || "操作失败，请稍后重试");
    }
    if (data == null) {
      throw new Error("服务返回了无法识别的数据");
    }
    return data;
  };

  FAS.actions = { start: "启动", stop: "停止", pull: "拉取镜像" };
  FAS.kinds = { app: "飞牛应用", container: "Docker 容器" };
  FAS.weekdays = ["一", "二", "三", "四", "五", "六", "日"];

  FAS.targetLabel = function (state, kind, target) {
    const list = (state.targets && state.targets[kind]) || [];
    const found = list.find(function (item) { return item.id === target; });
    return found && found.label ? found.label : target;
  };

  FAS.parseDate = function (iso) {
    if (!iso) return null;
    const date = new Date(iso);
    return isNaN(date.getTime()) ? null : date;
  };

  function pad(n) { return String(n).padStart(2, "0"); }

  FAS.startOfDay = function (date) {
    return new Date(date.getFullYear(), date.getMonth(), date.getDate());
  };

  FAS.dayDiff = function (date, base) {
    const a = FAS.startOfDay(date).getTime();
    const b = FAS.startOfDay(base || new Date()).getTime();
    return Math.round((a - b) / 86400000);
  };

  FAS.hm = function (date) {
    return pad(date.getHours()) + ":" + pad(date.getMinutes());
  };

  FAS.dateTimeFull = function (value) {
    const date = value instanceof Date ? value : FAS.parseDate(value);
    if (!date) return "—";
    return date.getFullYear() + "-" + pad(date.getMonth() + 1) + "-" + pad(date.getDate()) + " " + FAS.hm(date) + ":" + pad(date.getSeconds());
  };

  FAS.planTime = function (value) {
    const date = value instanceof Date ? value : FAS.parseDate(value);
    if (!date) return "—";
    const diff = FAS.dayDiff(date);
    const hm = FAS.hm(date);
    if (diff === 0) return "今天 " + hm;
    if (diff === 1) return "明天 " + hm;
    if (diff === -1) return "昨天 " + hm;
    const md = pad(date.getMonth() + 1) + "-" + pad(date.getDate());
    if (date.getFullYear() !== new Date().getFullYear()) return date.getFullYear() + "-" + md + " " + hm;
    return md + " " + hm;
  };

  FAS.planTimeShort = function (value) {
    const date = value instanceof Date ? value : FAS.parseDate(value);
    if (!date) return "—";
    return pad(date.getMonth() + 1) + "-" + pad(date.getDate()) + " " + FAS.hm(date);
  };

  FAS.relative = function (value) {
    const date = value instanceof Date ? value : FAS.parseDate(value);
    if (!date) return "";
    const seconds = Math.round((date.getTime() - Date.now()) / 1000);
    const abs = Math.abs(seconds);
    const future = seconds >= 0;
    if (abs < 60) return future ? "马上" : "刚刚";
    if (abs < 3600) return Math.round(abs / 60) + " 分钟" + (future ? "后" : "前");
    if (abs < 86400) return Math.round(abs / 3600) + " 小时" + (future ? "后" : "前");
    return Math.round(abs / 86400) + " 天" + (future ? "后" : "前");
  };

  FAS.elapsed = function (ms) {
    if (ms == null) return "—";
    if (ms < 1000) return Math.max(0, Math.round(ms)) + " 毫秒";
    if (ms < 60000) return (ms / 1000).toFixed(ms < 10000 ? 1 : 0) + " 秒";
    const minutes = Math.floor(ms / 60000);
    const seconds = Math.floor((ms % 60000) / 1000);
    return minutes + " 分 " + seconds + " 秒";
  };

  FAS.actionLabel = function (action) {
    return FAS.actions[action] || action || "执行";
  };

  FAS.toneForAction = function (action) {
    if (action === "start") return "start";
    if (action === "stop") return "stop";
    if (action === "pull") return "pull";
    return "neutral";
  };

  FAS.runMode = function (run) {
    if (run.slot && String(run.slot).startsWith("boot:")) return "开机恢复";
    if (run.slot) return "定时执行";
    return "手动执行";
  };

  FAS.stateLabel = function (state) {
    return {
      running: "运行中", stopped: "已停止", paused: "已暂停", restarting: "重启中",
      unknown: "状态未知", queued: "等待执行", success: "成功", failure: "失败", skipped: "已跳过",
      exited: "已停止", created: "已停止", dead: "已停止",
    }[state] || state || "未知";
  };

  // ---------- Toasts ----------
  FAS.toast = function (message, type, duration) {
    const root = document.getElementById("toast-root");
    if (!root) return;
    const node = document.createElement("div");
    node.className = "toast toast-" + (type || "info");
    const iconName = type === "success" ? "check" : type === "error" ? "alert" : "info";
    node.innerHTML = FAS.icon(iconName) + "<span>" + FAS.esc(message) + "</span>";
    root.appendChild(node);
    while (root.children.length > 3) root.removeChild(root.firstElementChild);
    requestAnimationFrame(function () { node.classList.add("show"); });
    window.setTimeout(function () {
      node.classList.remove("show");
      window.setTimeout(function () { if (node.parentNode) node.parentNode.removeChild(node); }, 220);
    }, duration || (type === "error" ? 4600 : 2800));
  };

  // ---------- Sheets and overlays ----------
  FAS.sheet = { open: false, busy: false, onClose: null, returnFocus: null };

  function lockScroll(locked) {
    document.documentElement.classList.toggle("sheet-open", locked);
  }

  FAS.openSheet = function (options) {
    FAS.closePicker(true);
    const root = document.getElementById("sheet-root");
    FAS.sheet.returnFocus = document.activeElement;
    FAS.sheet.busy = false;
    FAS.sheet.onClose = options.onClose || null;
    FAS.sheet.open = true;
    root.innerHTML =
      '<div class="sheet-layer" data-sheet-backdrop>' +
        '<section class="sheet sheet-' + (options.size || "md") + '" role="dialog" aria-modal="true" aria-labelledby="sheet-title">' +
          '<div class="sheet-grip" aria-hidden="true"></div>' +
          '<header class="sheet-head">' +
            '<div class="sheet-heading"><h2 id="sheet-title">' + FAS.esc(options.title || "") + "</h2>" +
              (options.subtitle ? "<p>" + FAS.esc(options.subtitle) + "</p>" : "") + "</div>" +
            '<button type="button" class="icon-btn" data-sheet-close aria-label="关闭">' + FAS.icon("x") + "</button>" +
          "</header>" +
          '<div class="sheet-body" id="sheet-content">' + (options.content || "") + "</div>" +
          (options.footer ? '<footer class="sheet-foot" id="sheet-foot">' + options.footer + "</footer>" : "") +
        "</section>" +
      "</div>";
    lockScroll(true);
    document.body.dataset.sheet = "open";
    const backdrop = root.querySelector("[data-sheet-backdrop]");
    backdrop.addEventListener("click", function (event) {
      if (event.target === backdrop) FAS.closeSheet();
    });
    root.querySelector("[data-sheet-close]").addEventListener("click", function () { FAS.closeSheet(); });
    if (typeof options.onMount === "function") options.onMount(root);
    window.setTimeout(function () {
      const layer = root.querySelector(".sheet-layer");
      if (layer) layer.classList.add("show");
      const focusable = root.querySelector("[data-autofocus]") || root.querySelector(".sheet-body input:not([type=hidden]), .sheet-body select, .sheet-body button, .sheet-foot .btn");
      if (focusable) { try { focusable.focus({ preventScroll: true }); } catch (e) { /* ignore */ } }
    }, 20);
  };

  FAS.closeSheet = function (force) {
    if (!FAS.sheet.open) return;
    if (FAS.sheet.busy && !force) return;
    const root = document.getElementById("sheet-root");
    FAS.sheet.open = false;
    FAS.sheet.busy = false;
    const layer = root.querySelector(".sheet-layer");
    if (layer) layer.classList.remove("show");
    document.body.dataset.sheet = "closed";
    if (FAS.sheet.returnFocus && FAS.sheet.returnFocus.focus) {
      try { FAS.sheet.returnFocus.focus({ preventScroll: true }); } catch (e) { /* ignore */ }
    }
    const onClose = FAS.sheet.onClose;
    FAS.sheet.onClose = null;
    window.setTimeout(function () {
      if (!FAS.sheet.open) {
        root.innerHTML = "";
        lockScroll(false);
      }
    }, 190);
    if (typeof onClose === "function") onClose();
  };

  FAS.setSheetBusy = function (busy) {
    FAS.sheet.busy = !!busy;
    document.body.dataset.sheetBusy = busy ? "true" : "false";
  };

  FAS.openPickerLayer = function (html) {
    const root = document.getElementById("overlay-root");
    FAS.pickerState = { returnFocus: document.activeElement };
    root.innerHTML =
      '<div class="sheet-layer picker-layer" data-picker-backdrop>' +
        '<section class="sheet sheet-picker" role="dialog" aria-modal="true" aria-label="选择目标">' +
          '<div class="sheet-grip" aria-hidden="true"></div>' + html +
        "</section>" +
      "</div>";
    lockScroll(true);
    const backdrop = root.querySelector("[data-picker-backdrop]");
    backdrop.addEventListener("click", function (event) {
      if (event.target === backdrop) FAS.closePicker();
    });
    window.setTimeout(function () {
      const layer = root.querySelector(".sheet-layer");
      if (layer) layer.classList.add("show");
    }, 15);
  };

  FAS.closePicker = function (immediate) {
    const root = document.getElementById("overlay-root");
    if (!root || !root.innerHTML) return;
    const layer = root.querySelector(".sheet-layer");
    const state = FAS.pickerState;
    const finish = function () {
      root.innerHTML = "";
      if (!FAS.sheet.open) lockScroll(false);
      if (state && state.returnFocus && state.returnFocus.focus && document.contains(state.returnFocus)) {
        try { state.returnFocus.focus({ preventScroll: true }); } catch (e) { /* ignore */ }
      }
    };
    if (immediate) { finish(); return; }
    if (layer) layer.classList.remove("show");
    window.setTimeout(finish, 180);
  };

  FAS.confirm = function (options) {
    const tone = options.tone === "danger" ? "danger" : "primary";
    FAS.openSheet({
      title: options.title,
      subtitle: options.subtitle || "",
      size: "sm",
      content: '<div class="confirm-body">' + (options.icon ? '<div class="confirm-icon tone-' + tone + '">' + FAS.icon(options.icon) + "</div>" : "") +
        "<p>" + FAS.esc(options.message || "") + "</p>" +
        (options.detail ? '<div class="confirm-detail">' + FAS.esc(options.detail) + "</div>" : "") + "</div>",
      footer: '<button type="button" class="btn btn-ghost" data-confirm-cancel>取消</button>' +
        '<button type="button" class="btn btn-' + tone + '" data-confirm-ok>' + FAS.esc(options.confirmText || "确认") + "</button>",
      onMount: function (root) {
        root.querySelector("[data-confirm-cancel]").addEventListener("click", function () { FAS.closeSheet(); });
        const ok = root.querySelector("[data-confirm-ok]");
        ok.addEventListener("click", async function () {
          if (FAS.sheet.busy) return;
          FAS.setSheetBusy(true);
          ok.classList.add("loading");
          ok.disabled = true;
          try {
            await options.onConfirm();
            FAS.setSheetBusy(false);
            FAS.closeSheet();
          } catch (error) {
            FAS.setSheetBusy(false);
            ok.disabled = false;
            ok.classList.remove("loading");
            FAS.toast(error.message || "操作失败", "error");
          }
        });
      },
    });
  };

  document.addEventListener("keydown", function (event) {
    if (event.key !== "Escape") return;
    const overlay = document.getElementById("overlay-root");
    if (overlay && overlay.innerHTML) { FAS.closePicker(); return; }
    if (FAS.sheet.open) FAS.closeSheet();
  });

  FAS.autoGrow = function (el) {
    el.style.height = "auto";
    el.style.height = Math.min(el.scrollHeight, 320) + "px";
  };
})();
