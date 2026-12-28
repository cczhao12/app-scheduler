(function () {
  "use strict";
  const FAS = window.FAS;
  const icon = FAS.icon;
  const esc = FAS.esc;
  const views = FAS.views;
  const pages = {
    tasks: { label: "定时任务", short: "任务", icon: "tasks" },
    preview: { label: "执行预览", short: "预览", icon: "preview" },
    runs: { label: "执行记录", short: "记录", icon: "runs" },
    settings: { label: "设置", short: "设置", icon: "settings" },
  };

  function storedTheme() {
    try {
      const value = window.localStorage.getItem("fas-theme");
      return ["system", "light", "dark"].includes(value) ? value : "system";
    } catch (error) {
      return "system";
    }
  }

  const state = {
    tasks: [], runs: [], clock: "", version: FAS.VERSION, user: null,
    page: "tasks", filter: "all", search: "", runFilter: "all",
    renderedPage: "",
    expandedTasks: new Set(),
    targets: { app: null, container: null }, targetErrors: {}, targetStates: {},
    preview: null, previewLoading: false, previewError: "", previewMoreLoading: false,
    bark: null, barkDraft: null, barkBusy: "", barkDirty: false, barkLoaded: false, barkLoading: false,
    fnos: null, fnosLoaded: false, fnosLoading: false, fnosBusy: "", fnosError: "", fnosResult: "",
    fnosAuthorization: "", fnosCode: "", fnosUrl: null, fnosTls: null,
    themePref: storedTheme(),
    error: "", loading: true, lastLoaded: 0, refreshInFlight: false,
  };

  function pageFromHash() {
    const name = String(window.location.hash || "").replace(/^#/, "");
    return pages[name] ? name : "tasks";
  }

  function applyTheme() {
    const dark = state.themePref === "dark" || (state.themePref === "system" && window.matchMedia("(prefers-color-scheme: dark)").matches);
    const theme = dark ? "dark" : "light";
    document.documentElement.dataset.theme = theme;
    document.documentElement.style.colorScheme = theme;
    const meta = document.querySelector('meta[name="theme-color"]');
    if (meta) meta.setAttribute("content", dark ? "#0e1715" : "#f3f5f2");
  }

  function navHtml(mobile) {
    return Object.keys(pages).map(function (key) {
      const page = pages[key];
      return '<button type="button" class="' + (mobile ? "bottom-nav-item" : "nav-item") + '" data-nav="' + key + '">' + icon(page.icon) + "<span>" + (mobile ? page.short : page.label) + "</span></button>";
    }).join("");
  }

  function renderShell() {
    document.getElementById("app").innerHTML =
      '<div class="app">' +
        '<aside class="sidebar">' +
          '<button type="button" class="brand" data-nav="tasks"><img src="assets/icon.png" alt="" width="42" height="42"><span class="brand-copy"><strong>定时启停</strong><small>fnOS Scheduler</small></span></button>' +
          '<nav class="side-nav" aria-label="主导航">' + navHtml(false) + "</nav>" +
          '<div class="side-tip">' + icon("info") + "<span>计划保存在本机，关闭页面后仍会按时执行。</span></div>" +
          '<div class="sidebar-foot"><div class="user-card"><span class="user-avatar" id="side-user-avatar">N</span><span class="user-copy"><strong id="side-user-name">加载中</strong><small id="side-user-sub">飞牛网关</small></span></div><span class="version-pill">v' + esc(state.version) + " · Rust</span></div>" +
        "</aside>" +
        '<div class="main-wrap">' +
          '<header class="mobile-bar"><div class="mobile-brand"><img src="assets/icon.png" alt="" width="34" height="34"><div><strong>定时启停</strong><small>fnOS Scheduler</small></div></div>' +
            '<div class="mobile-bar-actions"><button type="button" class="mobile-new" data-action="fab" aria-label="新建任务">' + icon("plus") + '<span>新建</span></button><button type="button" class="icon-btn icon-btn-outline" data-action="refresh-current" aria-label="刷新当前页面">' + icon("refresh") + "</button></div></header>" +
          '<main id="main" class="main" tabindex="-1"></main>' +
          '<nav class="bottom-nav" aria-label="底部导航">' + navHtml(true) + "</nav>" +
        "</div>" +
      "</div>";
  }

  function updateChrome() {
    document.body.dataset.page = state.page;
    document.querySelectorAll("[data-nav]").forEach(function (button) {
      const active = button.dataset.nav === state.page;
      button.classList.toggle("active", active);
      if (active) button.setAttribute("aria-current", "page"); else button.removeAttribute("aria-current");
    });
    const user = state.user || {};
    const name = user.username || (user.uid ? "UID " + user.uid : (state.loading ? "加载中" : "管理员"));
    const nameEl = document.getElementById("side-user-name");
    const subEl = document.getElementById("side-user-sub");
    const avatarEl = document.getElementById("side-user-avatar");
    if (nameEl) nameEl.textContent = name;
    if (subEl) subEl.textContent = user.uid === "local" ? "本机调试" : "飞牛网关管理员";
    if (avatarEl) avatarEl.textContent = (Array.from(name)[0] || "N").toUpperCase();
  }

  function rememberFocus() {
    const active = document.activeElement;
    if (!active || !document.getElementById("main").contains(active) || !active.id) return null;
    return { id: active.id, start: active.selectionStart, end: active.selectionEnd };
  }

  function restoreFocus(info) {
    if (!info) return;
    const el = document.getElementById(info.id);
    if (!el) return;
    try {
      el.focus({ preventScroll: true });
      if (info.start != null && el.setSelectionRange) el.setSelectionRange(info.start, info.end);
    } catch (error) { /* ignore */ }
  }

  // ---------- In-place DOM updates ----------
  // Data refreshes run every few seconds. Replacing #main's HTML each time
  // recreated the whole page, which replayed the page-in animation and made the
  // page visibly jump while the user was wheel-scrolling the task list. The
  // helpers below patch the existing DOM in place instead: unchanged nodes are
  // never recreated, and only a real page switch renders a fresh page.
  const ATOMIC_TAGS = { SVG: true, INPUT: true, TEXTAREA: true, SELECT: true, IMG: true, BR: true, HR: true };

  function syncAttributes(current, next) {
    let changed = false;
    for (const attr of Array.from(current.attributes)) {
      if (!next.hasAttribute(attr.name)) { current.removeAttribute(attr.name); changed = true; }
    }
    for (const attr of Array.from(next.attributes)) {
      if (current.getAttribute(attr.name) !== attr.value) { current.setAttribute(attr.name, attr.value); changed = true; }
    }
    return changed;
  }

  function morphNode(current, next) {
    if (current.nodeType !== next.nodeType) return next.cloneNode(true);
    if (current.nodeType === 3) {
      if (current.nodeValue !== next.nodeValue) current.nodeValue = next.nodeValue;
      return current;
    }
    if (current.nodeType !== 1) return current;
    if (current.tagName !== next.tagName) return next.cloneNode(true);
    syncAttributes(current, next);
    if (ATOMIC_TAGS[current.tagName]) return current;
    morphChildren(current, next);
    return current;
  }

  function regionOf(node) {
    return node && node.nodeType === 1 ? node.getAttribute("data-region") : null;
  }

  function morphPositional(current, nextNodes) {
    const currentNodes = Array.from(current.childNodes);
    const max = Math.max(currentNodes.length, nextNodes.length);
    for (let i = 0; i < max; i++) {
      const existing = currentNodes[i];
      const incoming = nextNodes[i];
      if (!existing) { current.appendChild(incoming.cloneNode(true)); continue; }
      if (!incoming) { existing.remove(); continue; }
      const result = morphNode(existing, incoming);
      if (result !== existing) current.replaceChild(result, existing);
    }
  }

  function morphChildren(current, next) {
    if (current.id === "task-list") { syncTaskList(current, next); return; }
    const nextNodes = Array.from(next.childNodes);
    // Sections that carry data-region are matched by name, so optional blocks
    // (banners, toolbars) can appear or disappear without shifting their siblings.
    const useRegions = nextNodes.length > 0 && nextNodes.every(function (node) { return node.nodeType === 1 && regionOf(node); });
    if (!useRegions) { morphPositional(current, nextNodes); return; }
    const existing = new Map();
    Array.from(current.children).forEach(function (el) { const region = regionOf(el); if (region) existing.set(region, el); });
    const wanted = new Set(nextNodes.map(regionOf));
    Array.from(current.children).forEach(function (el) {
      const region = regionOf(el);
      if (!region || !wanted.has(region)) el.remove();
    });
    nextNodes.forEach(function (node, index) {
      const region = regionOf(node);
      let el = existing.get(region);
      if (el) morphNode(el, node); else el = node.cloneNode(true);
      const at = current.children[index] || null;
      if (el !== at) current.insertBefore(el, at);
    });
  }

  function isTaskCard(node) {
    return node.nodeType === 1 && node.tagName === "ARTICLE" && node.classList.contains("task-card");
  }

  // Keyed by task id so cards keep their DOM identity while their content,
  // order or expanded state changes.
  function syncTaskList(current, next) {
    const nextCards = Array.from(next.children);
    if (!nextCards.length || !nextCards.every(isTaskCard)) {
      // Empty state, skeleton or "no match" block.
      if (current.innerHTML !== next.innerHTML) current.innerHTML = next.innerHTML;
      return;
    }
    const wanted = new Map();
    nextCards.forEach(function (card) { wanted.set(card.getAttribute("data-task-id"), card); });
    Array.from(current.children).forEach(function (child) {
      if (!isTaskCard(child) || !wanted.has(child.getAttribute("data-task-id"))) child.remove();
    });
    nextCards.forEach(function (card, index) {
      const id = card.getAttribute("data-task-id");
      let existing = null;
      for (const child of Array.from(current.children)) {
        if (isTaskCard(child) && child.getAttribute("data-task-id") === id) { existing = child; break; }
      }
      if (existing) {
        morphNode(existing, card);
      } else {
        existing = card.cloneNode(true);
      }
      const at = current.children[index] || null;
      if (existing !== at) current.insertBefore(existing, at);
    });
  }

  function patchPage(main, html) {
    const template = document.createElement("template");
    template.innerHTML = html;
    const next = template.content.firstElementChild;
    if (!next) return;
    const current = main.firstElementChild;
    if (!current || current.tagName !== next.tagName) {
      main.replaceChildren(next);
      return;
    }
    morphNode(current, next);
  }

  function render() {
    const main = document.getElementById("main");
    if (!main) return;
    updateChrome();
    if (FAS.sheet.open) return;
    const focus = rememberFocus();
    const page = state.page;
    let html;
    if (page === "preview") html = views.preview(state);
    else if (page === "runs") html = views.runs(state);
    else if (page === "settings") html = views.settings(state);
    else html = views.tasks(state);
    if (state.renderedPage !== page || !main.firstElementChild) {
      // A real page switch: mount the page once so its entrance animation plays.
      state.renderedPage = page;
      main.innerHTML = html;
    } else {
      patchPage(main, html);
    }
    restoreFocus(focus);
  }

  function renderTaskList() {
    const el = document.getElementById("task-list");
    if (!el || state.page !== "tasks" || FAS.sheet.open) return;
    const template = document.createElement("template");
    template.innerHTML = views.taskList(state);
    syncTaskList(el, template.content);
  }

  function toggleExpand(id) {
    if (state.expandedTasks.has(id)) state.expandedTasks.delete(id);
    else state.expandedTasks.add(id);
    renderTaskList();
  }

  function resetBarkDraft() {
    const bark = state.bark;
    if (!bark) { state.barkDraft = null; return; }
    state.barkDraft = {
      enabled: Boolean(bark.enabled), server_url: bark.server_url || "https://api.day.app",
      group: bark.group || "", icon: bark.icon || "", level: bark.level || "active",
      sound: bark.sound || "", device_key: "",
    };
    state.barkDirty = false;
  }

  function syncBarkDraft() {
    if (!state.barkDraft) return;
    const server = document.getElementById("bark-server");
    if (!server) return;
    state.barkDraft.server_url = server.value.trim();
    state.barkDraft.device_key = (document.getElementById("bark-key").value || "").trim();
    state.barkDraft.group = document.getElementById("bark-group").value.trim();
    state.barkDraft.icon = document.getElementById("bark-icon").value.trim();
    state.barkDraft.level = document.getElementById("bark-level").value;
    state.barkDraft.sound = document.getElementById("bark-sound").value.trim();
  }

  async function ensureDirectory(kinds) {
    const jobs = [];
    kinds.forEach(function (kind) {
      if (state.targets[kind] !== null) return;
      jobs.push(FAS.api("targets/" + kind).then(function (result) {
        state.targetErrors[kind] = result.ok ? "" : (result.message || "无法读取目标列表");
        state.targets[kind] = result.items || [];
      }).catch(function (error) {
        state.targetErrors[kind] = error.message || "无法读取目标列表";
        state.targets[kind] = state.targets[kind] || [];
      }));
    });
    await Promise.all(jobs);
  }

  async function loadTargetStates() {
    const needed = { app: new Set(), container: new Set() };
    state.tasks.forEach(function (task) {
      (task.steps || []).forEach(function (step) {
        if ((step.kind === "app" || step.kind === "container") && step.action !== "pull" && step.enabled !== false) needed[step.kind].add(step.target);
      });
    });
    const jobs = [];
    ["app", "container"].forEach(function (kind) {
      if (!needed[kind].size) return;
      jobs.push((async function () {
        try {
          const result = await FAS.api("target-states/" + kind);
          (result.items || []).forEach(function (item) {
            if (needed[kind].has(item.id)) state.targetStates[kind + ":" + item.id] = item.state || "unknown";
          });
          // Targets that disappeared from the result are reported as unknown.
          needed[kind].forEach(function (id) {
            if (!(kind + ":" + id in state.targetStates)) state.targetStates[kind + ":" + id] = "unknown";
          });
        } catch (error) {
          needed[kind].forEach(function (id) {
            if (!(kind + ":" + id in state.targetStates)) state.targetStates[kind + ":" + id] = "unknown";
          });
        }
      })());
    });
    await Promise.all(jobs);
  }

  async function loadState(options) {
    options = options || {};
    if (state.refreshInFlight) return;
    state.refreshInFlight = true;
    try {
      const snapshot = await FAS.api("state");
      state.tasks = snapshot.tasks || [];
      state.runs = snapshot.runs || [];
      state.clock = snapshot.clock || "";
      state.version = snapshot.version || FAS.VERSION;
      state.user = snapshot.user || null;
      if (snapshot.fnos) state.fnos = snapshot.fnos;
      state.error = "";
      state.lastLoaded = Date.now();
      state.loading = false;
      const alive = new Set(state.tasks.map(function (task) { return task.id; }));
      Array.from(state.expandedTasks).forEach(function (id) { if (!alive.has(id)) state.expandedTasks.delete(id); });
      const kinds = new Set();
      state.tasks.forEach(function (task) {
        (task.steps || []).forEach(function (step) { if (step.kind === "app" || step.kind === "container") kinds.add(step.kind); });
      });
      await ensureDirectory(Array.from(kinds));
      await loadTargetStates();
      if (!(state.page === "settings" && state.barkDirty) && !FAS.sheet.open) render();
      else updateChrome();
    } catch (error) {
      state.error = error.message || "无法读取任务数据";
      state.loading = false;
      if (!state.tasks.length && !FAS.sheet.open) render();
      if (!options.silent) {
        // Errors are already visible on the tasks page; keep other pages quiet unless manual.
        const pageError = document.querySelector(".page .banner.error");
        if (!pageError) FAS.toast(state.error, "error");
      }
    } finally {
      state.refreshInFlight = false;
    }
  }

  async function loadBark(force) {
    if (state.barkLoading) return;
    if (state.barkLoaded && !force) return;
    state.barkLoading = true;
    if (state.page === "settings" && !FAS.sheet.open) render();
    try {
      const bark = await FAS.api("bark");
      state.bark = bark;
      state.barkLoaded = true;
      resetBarkDraft();
    } catch (error) {
      state.barkLoaded = false;
      if (state.page === "settings") FAS.toast(error.message || "无法读取 Bark 设置", "error");
    } finally {
      state.barkLoading = false;
      if (state.page === "settings" && !FAS.sheet.open) render();
    }
  }

  function isIpHost(hostname) {
    return /^\d{1,3}(\.\d{1,3}){3}$/.test(hostname) || (hostname.indexOf(":") !== -1 && hostname.indexOf("[") === 0);
  }

  function applyFnos(status) {
    state.fnos = status;
    state.fnosLoaded = true;
    if (status.url) {
      state.fnosUrl = status.url;
      state.fnosTls = Boolean(status.tls_insecure);
    } else if (state.fnosUrl == null) {
      // Ask the NAS itself by default when the page is opened through its HTTPS address.
      const local = window.location.protocol === "https:" && isIpHost(window.location.hostname || "");
      state.fnosUrl = local ? window.location.origin : "";
      if (state.fnosTls == null) state.fnosTls = local;
    }
  }

  async function loadFnos(force) {
    if (state.fnosLoading) return;
    if (state.fnosLoaded && !force) return;
    state.fnosLoading = true;
    try {
      applyFnos(await FAS.api("fnos"));
    } catch (error) {
      if (!state.fnos) state.fnosError = error.message || "无法读取飞牛授权状态";
    } finally {
      state.fnosLoading = false;
      if (state.page === "settings" && !FAS.sheet.open) render();
    }
  }

  function fnosMessage(message) {
    state.fnosError = "";
    state.fnosResult = "";
    if (message) state.fnosError = message;
  }

  async function handleFnos(action) {
    if (state.fnosBusy) return;
    if (action === "begin") {
      const url = (state.fnosUrl || "").trim();
      state.fnosUrl = url;
      if (!url) { fnosMessage("请输入这台 NAS 的本机 HTTPS 地址，例如 https://192.168.1.10:5667"); render(); return; }
    } else if (action === "confirm") {
      const code = (state.fnosCode || "").trim();
      state.fnosCode = code;
      if (!code) { fnosMessage("请填写飞牛授权页显示的一次性授权码"); render(); return; }
    }
    state.fnosBusy = action;
    state.fnosError = "";
    state.fnosResult = "";
    render();
    try {
      if (action === "begin") {
        const result = await FAS.api("fnos/begin", { url: state.fnosUrl, tls_insecure: Boolean(state.fnosTls) });
        state.fnosAuthorization = result.authorization_url || "";
        state.fnosCode = "";
        state.fnosResult = "";
      } else if (action === "confirm") {
        const result = await FAS.api("fnos/confirm", { code: state.fnosCode });
        state.fnosAuthorization = "";
        state.fnosCode = "";
        applyFnos(result);
        state.fnosResult = "飞牛授权成功" + (typeof result.count === "number" ? "，已读取 " + result.count + " 个容器" : "");
        FAS.toast("飞牛授权成功", "success");
        loadState({ silent: true });
      } else if (action === "check") {
        const result = await FAS.api("fnos/check", {});
        applyFnos(result);
        state.fnosResult = typeof result.count === "number"
          ? "连接正常：已读取 " + result.count + " 个容器"
          : (result.app_center ? "应用中心连接正常" : "连接正常");
        FAS.toast("飞牛连接正常", "success");
      } else if (action === "disconnect") {
        const result = await FAS.api("fnos/disconnect", {});
        state.fnosAuthorization = "";
        state.fnosCode = "";
        applyFnos(result);
        state.fnosResult = "已断开飞牛授权";
        FAS.toast("已断开飞牛授权", "success");
        loadState({ silent: true });
      }
      state.fnosBusy = "";
      render();
      if (action === "begin") {
        // Move straight to the code field so the admin can paste it right away.
        const codeInput = document.getElementById("fnos-code");
        if (codeInput) { try { codeInput.focus({ preventScroll: true }); } catch (error) { /* ignore */ } }
      }
    } catch (error) {
      state.fnosBusy = "";
      state.fnosError = error.message || "飞牛授权操作失败";
      render();
    }
  }

  async function loadPreview(more, manual) {
    if (more) {
      if (!state.preview || !state.preview.next || state.previewMoreLoading) return;
      state.previewMoreLoading = true;
      render();
      try {
        const page = await FAS.api("preview?after=" + encodeURIComponent(state.preview.next));
        state.preview.events = (state.preview.events || []).concat(page.events || []);
        state.preview.next = page.next || null;
        state.previewError = "";
      } catch (error) {
        state.previewError = error.message || "加载更多失败";
      } finally {
        state.previewMoreLoading = false;
        if (state.page === "preview" && !FAS.sheet.open) render();
      }
      return;
    }
    state.previewLoading = true;
    if (!state.preview) { state.previewError = ""; if (state.page === "preview" && !FAS.sheet.open) render(); }
    try {
      const preview = await FAS.api("preview");
      state.preview = preview;
      state.previewError = "";
    } catch (error) {
      state.previewError = error.message || "无法读取执行预览";
      if (manual && !state.preview) state.preview = null;
    } finally {
      state.previewLoading = false;
      if (state.page === "preview" && !FAS.sheet.open) render();
    }
  }

  async function refreshAll() {
    await loadState({ silent: true });
    if (state.page === "preview") await loadPreview(false);
    if (state.page === "settings" && !state.barkDirty) await loadBark(false);
  }

  function navigate(page) {
    if (!pages[page]) page = "tasks";
    const changed = state.page !== page;
    state.page = page;
    try { window.history.replaceState(null, "", "#" + page); } catch (error) { /* ignore */ }
    if (page === "settings") {
      if (state.barkLoaded && !state.barkDirty) resetBarkDraft();
      if (!state.barkLoaded && !state.barkLoading) loadBark(false);
      if (!state.fnosBusy) loadFnos(true);
    }
    if (page === "preview" && !state.preview) state.previewLoading = true;
    render();
    if (page === "preview") loadPreview(false);
    if (page === "settings") updateChrome();
    if (changed) window.scrollTo({ top: 0, behavior: "auto" });
  }

  // ---------- Task actions ----------
  function findTask(id) {
    return state.tasks.find(function (task) { return task.id === id; });
  }

  async function toggleTask(task) {
    try {
      await FAS.api("tasks/" + task.id + "/enabled", { enabled: !task.enabled });
      FAS.toast(task.enabled ? "计划已停用" : "计划已启用", "success");
      await loadState({ silent: true });
    } catch (error) {
      FAS.toast(error.message || "操作失败", "error");
    }
  }

  function openRunSheet(task) {
    const busy = state.runs.some(function (run) { return run.task_id === task.id && (run.state === "queued" || run.state === "running"); });
    FAS.openSheet({
      title: "立即执行",
      subtitle: "手动执行不影响原有定时计划。",
      size: "sm",
      content: views.runOptions(task, state),
      footer: '<button type="button" class="btn btn-ghost" data-sheet-cancel>取消</button><button type="button" class="btn btn-primary" data-run-confirm' + (busy || task.blocked ? " disabled" : "") + ">" + icon("play") + "确认执行</button>",
      onMount: function (root) {
        root.querySelector("[data-sheet-cancel]").addEventListener("click", function () { FAS.closeSheet(); });
        const button = root.querySelector("[data-run-confirm]");
        button.addEventListener("click", async function () {
          if (FAS.sheet.busy) return;
          const selected = root.querySelector('input[name="run-trigger"]:checked');
          const triggerId = selected ? selected.value : "";
          FAS.setSheetBusy(true);
          button.disabled = true;
          button.classList.add("loading");
          try {
            await FAS.api("tasks/" + task.id + "/run", { trigger_id: triggerId || null });
            FAS.setSheetBusy(false);
            FAS.closeSheet(true);
            FAS.toast("已加入执行队列", "success");
            navigate("runs");
            await loadState({ silent: true });
          } catch (error) {
            FAS.setSheetBusy(false);
            button.disabled = false;
            button.classList.remove("loading");
            FAS.toast(error.message || "无法执行此任务", "error");
          }
        });
      },
    });
  }

  function openMoreSheet(task) {
    FAS.openSheet({
      title: "更多操作",
      size: "sm",
      content: views.more(task, state),
      onMount: function (root) {
        root.querySelector("#sheet-content").addEventListener("click", function (event) {
          const item = event.target.closest("[data-more]");
          if (!item) return;
          const action = item.dataset.more;
          FAS.closeSheet(true);
          if (action === "run") openRunSheet(task);
          else if (action === "edit") FAS.openTaskEditor(task);
          else if (action === "copy") FAS.openTaskEditor(task, { copy: true });
          else if (action === "skip") {
            FAS.confirm({
              title: "跳过下次执行？", icon: "skip", confirmText: "跳过",
              message: "将跳过一次定时动作，手动执行仍然可用。",
              detail: task.next_run ? "下次执行：" + FAS.planTime(task.next_run) : "",
              onConfirm: async function () {
                await FAS.api("tasks/" + task.id + "/timing", { action: "skip" });
                FAS.toast("已跳过下次执行", "success");
                await loadState({ silent: true });
              },
            });
          } else if (action === "undo-skip") {
            (async function () {
              try {
                await FAS.api("tasks/" + task.id + "/timing", { action: "undo" });
                FAS.toast("已撤销跳过", "success");
                await loadState({ silent: true });
              } catch (error) { FAS.toast(error.message || "操作失败", "error"); }
            })();
          } else if (action === "pause") openPauseSheet(task);
          else if (action === "resume") {
            (async function () {
              try {
                await FAS.api("tasks/" + task.id + "/timing", { action: "resume" });
                FAS.toast("计划已恢复", "success");
                await loadState({ silent: true });
              } catch (error) { FAS.toast(error.message || "操作失败", "error"); }
            })();
          } else if (action === "delete") {
            FAS.confirm({
              title: "删除这个任务？", icon: "trash", tone: "danger", confirmText: "删除任务",
              message: "「" + task.name + "」将被永久删除，尚未执行的定时请求也会取消。",
              onConfirm: async function () {
                await FAS.api("tasks/" + task.id + "/delete", {});
                FAS.toast("任务已删除", "success");
                await loadState({ silent: true });
              },
            });
          }
        });
      },
    });
  }

  function openPauseSheet(task) {
    const paused = Boolean(task.pause_until);
    FAS.openSheet({
      title: paused ? "计划已暂停" : "暂停计划",
      subtitle: task.name,
      size: "sm",
      content: views.pause(task),
      footer: paused
        ? '<button type="button" class="btn btn-ghost" data-sheet-cancel>关闭</button><button type="button" class="btn btn-primary" data-pause-resume>' + icon("play") + "恢复计划</button>"
        : '<button type="button" class="btn btn-ghost" data-sheet-cancel>取消</button><button type="button" class="btn btn-primary" data-pause-confirm>' + icon("pause") + "暂停计划</button>",
      onMount: function (root) {
        const content = root.querySelector("#sheet-content");
        root.querySelector("[data-sheet-cancel]").addEventListener("click", function () { FAS.closeSheet(); });
        content.querySelectorAll("[data-pause-quick]").forEach(function (chip) {
          chip.addEventListener("click", function () {
            const date = new Date(Date.now() + Number(chip.dataset.pauseQuick) * 3600 * 1000);
            date.setSeconds(0, 0);
            const input = document.getElementById("pause-until");
            if (input) { input.value = FAS.localInputValue(date); chip.parentNode.querySelectorAll(".chip").forEach(function (c) { c.classList.toggle("active", c === chip); }); }
          });
        });
        const resume = root.querySelector("[data-pause-resume]");
        if (resume) {
          resume.addEventListener("click", async function () {
            if (FAS.sheet.busy) return;
            FAS.setSheetBusy(true); resume.disabled = true;
            try {
              await FAS.api("tasks/" + task.id + "/timing", { action: "resume" });
              FAS.setSheetBusy(false); FAS.closeSheet(true);
              FAS.toast("计划已恢复", "success");
              await loadState({ silent: true });
            } catch (error) {
              FAS.setSheetBusy(false); resume.disabled = false; FAS.toast(error.message || "操作失败", "error");
            }
          });
          return;
        }
        const confirm = root.querySelector("[data-pause-confirm]");
        confirm.addEventListener("click", async function () {
          if (FAS.sheet.busy) return;
          const input = document.getElementById("pause-until");
          if (!input || !input.value) { FAS.toast("请选择恢复时间", "error"); return; }
          FAS.setSheetBusy(true); confirm.disabled = true; confirm.classList.add("loading");
          try {
            await FAS.api("tasks/" + task.id + "/timing", { action: "pause", until: input.value });
            FAS.setSheetBusy(false); FAS.closeSheet(true);
            FAS.toast("计划已暂停至 " + FAS.planTime(input.value), "success");
            await loadState({ silent: true });
          } catch (error) {
            FAS.setSheetBusy(false); confirm.disabled = false; confirm.classList.remove("loading");
            FAS.toast(error.message || "无法暂停计划", "error");
          }
        });
      },
    });
  }

  function openRunDetail(run) {
    FAS.openSheet({
      title: "执行详情",
      subtitle: "#" + run.id + " · " + run.name,
      size: "md",
      content: views.runDetail(run, state),
    });
  }

  function openFabSheet() {
    FAS.openSheet({
      title: "创建计划",
      subtitle: "选择一种开始方式。",
      size: "sm",
      content: '<div class="more-list fab-list">' +
        '<button type="button" class="more-item" data-fab-open="new"><span class="more-icon tone-start">' + icon("plus") + '</span><span class="more-copy"><strong>新建任务</strong><small>自由组合目标、动作和执行周期</small></span>' + icon("right", "ic-chevron") + "</button>" +
        '<button type="button" class="more-item" data-fab-open="template"><span class="more-icon tone-pull">' + icon("clock") + '</span><span class="more-copy"><strong>每天启停模板</strong><small>填一次启动时间和停止时间</small></span>' + icon("right", "ic-chevron") + "</button>" +
        "</div>",
      onMount: function (root) {
        root.querySelector("#sheet-content").addEventListener("click", function (event) {
          const button = event.target.closest("[data-fab-open]");
          if (!button) return;
          FAS.closeSheet(true);
          if (button.dataset.fabOpen === "template") FAS.openDailyTemplate();
          else FAS.openTaskEditor(null);
        });
      },
    });
  }

  // ---------- Bark actions ----------
  async function saveBarkForm() {
    syncBarkDraft();
    const draft = state.barkDraft;
    if (!draft) return null;
    const payload = {
      enabled: Boolean(draft.enabled), server_url: draft.server_url, device_key: draft.device_key || "",
      group: draft.group || "", icon: draft.icon || "", level: draft.level || "active", sound: draft.sound || "",
    };
    const bark = await FAS.api("bark", payload);
    state.bark = bark;
    state.barkLoaded = true;
    resetBarkDraft();
    return bark;
  }

  async function handleBarkSave() {
    if (state.barkBusy) return;
    syncBarkDraft();
    state.barkBusy = "save";
    render();
    try {
      await saveBarkForm();
      state.barkBusy = "";
      render();
      FAS.toast("Bark 设置已保存", "success");
    } catch (error) {
      state.barkBusy = "";
      render();
      FAS.toast(error.message || "保存失败", "error");
    }
  }

  async function handleBarkTest() {
    if (state.barkBusy) return;
    syncBarkDraft();
    state.barkBusy = "test";
    render();
    try {
      await saveBarkForm();
      state.barkBusy = "test";
      // saveBarkForm reset the draft; keep the busy state visible while testing.
      render();
      const result = await FAS.api("bark/test", {});
      state.bark = result;
      resetBarkDraft();
      state.barkBusy = "";
      render();
      const last = result.last;
      if (last && last.ok) FAS.toast("测试通知已发送，请查看 Bark", "success");
      else FAS.toast((last && last.message) || "测试通知发送失败", "error");
    } catch (error) {
      state.barkBusy = "";
      render();
      FAS.toast(error.message || "发送测试失败", "error");
    }
  }

  // ---------- Backup actions ----------
  async function exportPlans() {
    try {
      const data = await FAS.api("plans/export");
      const blob = new Blob([JSON.stringify(data, null, 2)], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const now = new Date();
      const stamp = now.getFullYear() + String(now.getMonth() + 1).padStart(2, "0") + String(now.getDate()).padStart(2, "0");
      const anchor = document.createElement("a");
      anchor.href = url;
      anchor.download = "fn-app-scheduler-backup-" + stamp + ".json";
      document.body.appendChild(anchor);
      anchor.click();
      anchor.remove();
      window.setTimeout(function () { URL.revokeObjectURL(url); }, 2000);
      FAS.toast("已导出 " + (data.plans || []).length + " 条计划", "success");
    } catch (error) {
      FAS.toast(error.message || "导出失败", "error");
    }
  }

  async function importFile(file) {
    if (!file) return;
    if (file.size > 8 * 1024 * 1024) { FAS.toast("备份文件不能超过 8 MB", "error"); return; }
    let data;
    try {
      data = JSON.parse(await file.text());
    } catch (error) {
      FAS.toast("无法解析备份文件，请选择导出的 JSON 文件", "error");
      return;
    }
    const plans = data && Array.isArray(data.plans) ? data.plans : null;
    if (!plans) { FAS.toast("备份文件中没有计划列表", "error"); return; }
    FAS.confirm({
      title: "导入计划", icon: "upload", confirmText: "导入 " + plans.length + " 条",
      message: "将导入 " + plans.length + " 条计划，导入后全部为未启用状态，确认无误后再逐条开启。",
      detail: "导入不会覆盖现有计划，总数上限为 200 条。",
      onConfirm: async function () {
        const result = await FAS.api("plans/import", data);
        FAS.toast("已导入 " + result.count + " 条计划", "success");
        await loadState({ silent: true });
      },
    });
  }

  // ---------- Event wiring ----------
  function handleMainClick(event) {
    const nav = event.target.closest("[data-nav]");
    if (nav) { navigate(nav.dataset.nav); return; }
    const button = event.target.closest("[data-action]");
    if (!button || !event.currentTarget.contains(button)) return;
    const action = button.dataset.action;
    const id = Number(button.dataset.id);
    const task = findTask(id);
    if (action === "new-task") FAS.openTaskEditor(null);
    else if (action === "daily-template") FAS.openDailyTemplate();
    else if (action === "task-filter") { state.filter = button.dataset.filter; state.page = "tasks"; render(); }
    else if (action === "clear-filters") { state.filter = "all"; state.search = ""; render(); }
    else if (action === "run-filter") { state.runFilter = button.dataset.filter; render(); }
    else if (action === "toggle-task" && task) toggleTask(task);
    else if (action === "toggle-expand" && task) toggleExpand(task.id);
    else if (action === "fnos-begin" || action === "fnos-confirm" || action === "fnos-check") handleFnos(action.slice(5));
    else if (action === "fnos-disconnect") {
      FAS.confirm({
        title: "断开飞牛授权？", icon: "alert", tone: "danger", confirmText: "断开授权",
        message: "断开后将清除本机保存的飞牛授权令牌，飞牛应用与 Docker 容器的定时启停会因缺少授权而失败。",
        onConfirm: async function () {
          await handleFnos("disconnect");
          window.setTimeout(function () { if (!FAS.sheet.open && state.page === "settings") render(); }, 230);
        },
      });
    }
    else if (action === "run-task" && task) openRunSheet(task);
    else if (action === "edit-task" && task) FAS.openTaskEditor(task);
    else if (action === "more-task" && task) openMoreSheet(task);
    else if (action === "run-detail") {
      const run = state.runs.find(function (item) { return item.id === id; });
      if (run) openRunDetail(run);
    } else if (action === "refresh-state" || action === "refresh-current") {
      if (button.classList.contains("spinning")) return;
      button.classList.add("spinning");
      refreshAll().finally(function () { button.classList.remove("spinning"); });
    } else if (action === "refresh-preview") {
      loadPreview(false, true);
    } else if (action === "preview-more") {
      loadPreview(true);
    } else if (action === "set-theme") {
      state.themePref = button.dataset.theme;
      try { window.localStorage.setItem("fas-theme", state.themePref); } catch (error) { /* ignore */ }
      applyTheme();
      render();
    } else if (action === "bark-toggle") {
      syncBarkDraft();
      if (state.barkDraft) state.barkDraft.enabled = !state.barkDraft.enabled;
      state.barkDirty = true;
      render();
    } else if (action === "bark-save") {
      handleBarkSave();
    } else if (action === "bark-test") {
      handleBarkTest();
    } else if (action === "export-plans") {
      exportPlans();
    } else if (action === "import-plans") {
      const input = document.getElementById("import-file");
      if (input) { input.value = ""; input.click(); }
    } else if (action === "fab") {
      openFabSheet();
    }
  }

  function handleMainInput(event) {
    const el = event.target;
    if (el.id === "task-search") {
      state.search = el.value;
      renderTaskList();
    } else if (el.id === "fnos-url") {
      state.fnosUrl = el.value;
    } else if (el.id === "fnos-code") {
      state.fnosCode = el.value;
    } else if (el.id && el.id.indexOf("bark-") === 0) {
      state.barkDirty = true;
    }
  }

  function handleMainKeydown(event) {
    if (event.key !== "Enter") return;
    const el = event.target;
    if (el.id === "fnos-url") {
      event.preventDefault();
      handleFnos("begin");
    } else if (el.id === "fnos-code") {
      event.preventDefault();
      handleFnos("confirm");
    }
  }

  function handleMainChange(event) {
    const el = event.target;
    if (el.id === "import-file") {
      const file = el.files && el.files[0];
      el.value = "";
      importFile(file);
    } else if (el.id === "fnos-tls") {
      state.fnosTls = Boolean(el.checked);
    } else if (el.id && el.id.indexOf("bark-") === 0) {
      state.barkDirty = true;
      if (el.id === "bark-level") syncBarkDraft();
    }
  }

  function init() {
    state.page = pageFromHash();
    if (state.page === "preview") state.previewLoading = true;
    applyTheme();
    renderShell();
    const main = document.getElementById("main");
    main.addEventListener("click", handleMainClick);
    main.addEventListener("input", handleMainInput);
    main.addEventListener("change", handleMainChange);
    main.addEventListener("keydown", handleMainKeydown);
    document.addEventListener("click", function (event) {
      const nav = event.target.closest("[data-nav]");
      if (nav && !main.contains(nav)) { navigate(nav.dataset.nav); return; }
      const mobileNew = event.target.closest('.mobile-bar [data-action="fab"]');
      if (mobileNew) { openFabSheet(); return; }
      const refresh = event.target.closest('.mobile-bar [data-action="refresh-current"]');
      if (refresh) {
        if (refresh.classList.contains("spinning")) return;
        refresh.classList.add("spinning");
        refreshAll().finally(function () { refresh.classList.remove("spinning"); });
      }
    });
    window.addEventListener("hashchange", function () {
      const page = pageFromHash();
      if (page !== state.page) navigate(page);
    });
    const media = window.matchMedia("(prefers-color-scheme: dark)");
    if (media.addEventListener) media.addEventListener("change", function () { if (state.themePref === "system") { applyTheme(); if (!FAS.sheet.open) render(); } });
    document.addEventListener("visibilitychange", function () {
      if (document.visibilityState === "visible" && !FAS.sheet.open && !state.barkDirty) refreshAll();
    });
    window.setInterval(function () {
      if (document.visibilityState !== "visible" || FAS.sheet.open) return;
      if (state.page === "settings" && (state.barkDirty || state.barkBusy)) return;
      refreshAll();
    }, 30000);
    // While a run is queued or in progress, poll quickly so the records page
    // reflects each step without waiting for the 30 second refresh.
    window.setInterval(function () {
      if (document.visibilityState !== "visible" || FAS.sheet.open) return;
      if (state.page === "settings" && (state.barkDirty || state.barkBusy)) return;
      if (state.runs.some(function (run) { return run.state === "queued" || run.state === "running"; })) refreshAll();
    }, 1200);
    render();
    loadState({ silent: true }).then(function () {
      if (state.page === "preview") loadPreview(false);
      if (state.page === "settings") { loadBark(false); if (!state.fnosBusy) loadFnos(true); }
    });
  }

  FAS.app = { state: state, refresh: refreshAll, loadState: loadState, navigate: navigate, render: render };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init);
  else init();
})();
