"use strict";

(() => {
  const $ = (id) => document.getElementById(id);
  const maxBytes = 20 * 1024 * 1024;
  const acceptedTypes = new Set(["image/png", "image/jpeg", "image/webp", "image/gif"]);
  const copyButtons = [$("copy-average"), $("copy-complement")];
  let generation = 0;
  let worker = null;
  let nextRequestId = 0;
  const pendingRequests = new Map();
  let result = null;
  let currentFile = null;
  let previewUrl = null;
  let downloadUrl = null;
  let downloadTimer = null;
  let processing = false;
  let downloading = false;
  const copyTimers = new Map();
  const historyKey = "cloor.history.v1";
  const historyLimit = 20;
  let history = [];
  let lastStoredHistory = null;
  const compared = new Set();
  const noteLimit = 500;
  let editingNoteId = null;

  function validAnalysis(data) {
    return data && Number.isInteger(data.width) && Number.isInteger(data.height) &&
      data.width >= 1 && data.height >= 1 && data.width * data.height <= 16000000 &&
      validColor(data.average) && validColor(data.complement) &&
      typeof data.gamut_adjusted === "boolean";
  }

  function historyNotice(message) {
    $("history-notice").textContent = message;
  }

  function persistHistory() {
    try {
      const raw = JSON.stringify(history);
      localStorage.setItem(historyKey, raw);
      lastStoredHistory = raw;
      return true;
    } catch {
      historyNotice("浏览器未允许保存历史；本次记录仅在当前页面保留。");
      return false;
    }
  }

  function reconcileHistory() {
    try {
      const raw = localStorage.getItem(historyKey);
      if (raw !== lastStoredHistory) {
        history = readHistory(raw);
        lastStoredHistory = raw;
      }
    } catch {
      // Keep session-only records when storage is unavailable or corrupt.
    }
  }

  function element(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function colorPair(entry) {
    const pair = element("span", "history-pair");
    for (const kind of ["average", "complement"]) {
      const chip = element("span", "history-chip");
      chip.style.backgroundColor = entry.data[kind].hex;
      chip.setAttribute("role", "img");
      chip.setAttribute("aria-label", `${kind === "average" ? "平均色" : "互补色"} ${entry.data[kind].hex}`);
      pair.append(chip);
    }
    return pair;
  }

  function restoreHistory(entry) {
    cancelWork();
    currentFile = null;
    clearResults();
    clearPreview();
    result = entry.data;
    $("empty-state").hidden = true;
    $("preview-fallback").hidden = false;
    $("preview-fallback").textContent = "历史仅保存色值，未保存原图。粘贴新图可继续取色。";
    $("replace-hint").hidden = false;
    $("filename").textContent = entry.name;
    showResults(result);
    updateControls();
    status("已恢复历史配色，可复制 HEX 或下载纯色 PNG；原图未保存。", "success");
  }

  function renderHistory() {
    const focused = document.activeElement;
    const focusedId = focused?.closest(".history-row")?.dataset.historyId;
    const focusedAction = focused?.dataset.historyAction;
    const ids = new Set(history.map((entry) => entry.id));
    for (const id of compared) if (!ids.has(id)) compared.delete(id);
    $("history-list").replaceChildren();
    $("comparison").replaceChildren();
    $("history-empty").hidden = history.length > 0;
    $("clear-history").disabled = history.length === 0;
    for (const entry of history) {
      const row = element("li", "history-row");
      row.dataset.historyId = entry.id;
      const label = element("label", "history-select");
      const checkbox = element("input");
      checkbox.type = "checkbox";
      checkbox.dataset.historyAction = "select";
      checkbox.checked = compared.has(entry.id);
      checkbox.setAttribute("aria-label", `对比 ${entry.name}`);
      checkbox.addEventListener("change", () => {
        if (checkbox.checked && compared.size >= 4) {
          checkbox.checked = false;
          historyNotice("最多同时对比 4 组，请先取消一组。");
          return;
        }
        if (checkbox.checked) compared.add(entry.id);
        else compared.delete(entry.id);
        historyNotice(compared.size ? `已选 ${compared.size} 组配色。` : "");
        renderComparison();
      });
      const name = element("span", "history-name", entry.name);
      name.append(element("span", "history-meta",
        `${entry.data.width} × ${entry.data.height} px · ${new Date(entry.created).toLocaleString("zh-CN")}`));
      label.append(checkbox, colorPair(entry), name);
      const actions = element("div", "history-actions");
      const restore = element("button", "text-button", "恢复配色");
      restore.type = "button";
      restore.dataset.historyAction = "restore";
      restore.addEventListener("click", () => restoreHistory(entry));
      const annotate = element("button", "text-button", entry.note ? "编辑备注" : "添加备注");
      annotate.type = "button";
      annotate.dataset.historyAction = "note";
      annotate.setAttribute("aria-label", `${entry.note ? "编辑" : "添加"} ${entry.name} 的备注`);
      annotate.addEventListener("click", () => {
        editingNoteId = entry.id;
        $("note-name").textContent = entry.name;
        $("note-input").value = entry.note || "";
        $("note-dialog").showModal();
      });
      const remove = element("button", "text-button", "删除");
      remove.type = "button";
      remove.dataset.historyAction = "delete";
      remove.setAttribute("aria-label", `删除 ${entry.name}`);
      remove.addEventListener("click", () => {
        reconcileHistory();
        const index = history.findIndex((item) => item.id === entry.id);
        history = history.filter((item) => item.id !== entry.id);
        persistHistory();
        renderHistory();
        const remaining = $("history-list").querySelectorAll(".history-select input");
        (remaining[Math.min(index, remaining.length - 1)] || $("history-title")).focus();
      });
      actions.append(restore, annotate, remove);
      row.append(label, actions);
      if (entry.note) row.append(element("p", "card-note", entry.note));
      $("history-list").append(row);
    }
    renderComparison();
    if (focusedId) {
      const row = Array.from($("history-list").children)
        .find((item) => item.dataset.historyId === focusedId);
      const control = row && Array.from(row.querySelectorAll("[data-history-action]"))
        .find((item) => item.dataset.historyAction === focusedAction);
      (control || $("history-title")).focus();
    }
  }

  function renderComparison() {
    const panel = $("comparison");
    panel.replaceChildren();
    panel.hidden = compared.size === 0;
    for (const entry of history.filter((item) => compared.has(item.id))) {
      const card = element("article", "comparison-card");
      card.append(element("h3", "", entry.name));
      for (const kind of ["average", "complement"]) {
        const color = entry.data[kind];
        const name = kind === "average" ? "平均色" : "互补色";
        const swatch = element("div", "comparison-swatch");
        swatch.style.backgroundColor = color.hex;
        swatch.setAttribute("role", "img");
        swatch.setAttribute("aria-label", `${name} ${color.hex}`);
        const caption = element("div", "comparison-caption");
        caption.append(element("span", "", name), element("code", "", color.hex.toUpperCase()));
        card.append(swatch, caption);
      }
      if (entry.note) card.append(element("p", "card-note", entry.note));
      panel.append(card);
    }
  }

  function remember(data, file) {
    reconcileHistory();
    const entry = {
      id: crypto.randomUUID(),
      name: (file.name || "粘贴的图片").slice(0, 256),
      created: new Date().toISOString(),
      note: "",
      data,
    };
    history = [entry, ...history].slice(0, historyLimit);
    persistHistory();
    renderHistory();
  }

  function readHistory(raw) {
    const saved = JSON.parse(raw || "[]");
    if (!Array.isArray(saved)) throw new Error("invalid history");
    const ids = new Set();
    return saved.filter((entry) => {
      if (!entry || typeof entry.id !== "string" || ids.has(entry.id) ||
          typeof entry.name !== "string" || entry.name.length > 256 ||
          typeof entry.created !== "string" || !Number.isFinite(Date.parse(entry.created)) ||
          !validAnalysis(entry.data)) return false;
      ids.add(entry.id);
      return true;
    }).slice(0, historyLimit).map((entry) => ({
      ...entry,
      note: typeof entry.note === "string" ? entry.note.slice(0, noteLimit) : "",
    }));
  }
  try {
    const raw = localStorage.getItem(historyKey);
    history = readHistory(raw);
    lastStoredHistory = raw;
  } catch {
    historyNotice("无法读取已保存的历史；当前页面仍可继续取色和对比。");
  }
  window.addEventListener("storage", (event) => {
    if (event.key !== historyKey && event.key !== null) return;
    try {
      const raw = localStorage.getItem(historyKey);
      history = readHistory(raw);
      lastStoredHistory = raw;
      renderHistory();
      historyNotice("配色历史已同步其他标签页的更改。");
    } catch {
      historyNotice("其他标签页的历史数据无法读取，已保留当前页面记录。");
    }
  });
  $("clear-history").addEventListener("click", () => {
    if (!window.confirm("清空此浏览器保存的全部配色历史？此操作不可撤销。")) return;
    history = [];
    compared.clear();
    historyNotice("");
    persistHistory();
    renderHistory();
    $("history-title").focus();
  });
  renderHistory();

  $("note-cancel").addEventListener("click", () => $("note-dialog").close());
  $("note-dialog").addEventListener("close", () => {
    const row = Array.from($("history-list").children)
      .find((item) => item.dataset.historyId === editingNoteId);
    (row?.querySelector('[data-history-action="note"]') || $("history-title")).focus();
    editingNoteId = null;
  });
  $("note-form").addEventListener("submit", (event) => {
    event.preventDefault();
    reconcileHistory();
    const entry = history.find((item) => item.id === editingNoteId);
    if (!entry) {
      historyNotice("这张色卡已被删除或移出历史，无法保存备注。");
    } else {
      entry.note = $("note-input").value.slice(0, noteLimit).trim();
      if (persistHistory()) historyNotice(entry.note ? "色卡备注已保存。" : "色卡备注已清除。");
    }
    renderHistory();
    $("note-dialog").close();
  });

  function status(message, tone = "idle") {
    $("status").textContent = message;
    $("status").dataset.tone = tone;
  }

  function updateControls() {
    $("reset").disabled = !currentFile && !result;
    $("download").disabled = !result || processing || downloading;
    $("download").textContent = downloading ? "正在生成 PNG…" : "下载互补色 PNG ↓";
    $("download").setAttribute("aria-busy", String(downloading));
    copyButtons.forEach((button) => { button.disabled = !result || processing; });
    $("color-panel").setAttribute("aria-busy", String(processing));
  }

  function revokeDownload() {
    clearTimeout(downloadTimer);
    if (downloadUrl) URL.revokeObjectURL(downloadUrl);
    downloadUrl = null;
  }

  function failWorker(message) {
    const error = new Error(message);
    for (const { reject } of pendingRequests.values()) reject(error);
    pendingRequests.clear();
    worker?.terminate();
    worker = null;
  }

  function ensureWorker() {
    if (worker) return worker;
    worker = new Worker("worker.js", { type: "module" });
    worker.onmessage = (event) => {
      const { id, ok, result: value, error } = event.data;
      const entry = pendingRequests.get(id);
      if (!entry) return;
      pendingRequests.delete(id);
      if (ok) entry.resolve(value);
      else entry.reject(new Error(error));
    };
    // Script load/parse failures (e.g. missing WASM assets) land here.
    worker.onerror = () => failWorker("无法加载本地计算模块（WASM）");
    return worker;
  }

  function compute(kind, payload, transfer) {
    const active = ensureWorker();
    const id = ++nextRequestId;
    return new Promise((resolve, reject) => {
      pendingRequests.set(id, { resolve, reject });
      active.postMessage({ id, kind, ...payload }, transfer || []);
    });
  }

  function cancelWork() {
    generation += 1;
    // Unlike AbortSignal, WASM work cannot be interrupted mid-flight;
    // terminating the worker is the cancellation, and the next request rebuilds it.
    if (worker) {
      worker.terminate();
      worker = null;
    }
    const cancelled = new Error("已取消");
    for (const { reject } of pendingRequests.values()) reject(cancelled);
    pendingRequests.clear();
    processing = false;
    downloading = false;
    revokeDownload();
    copyButtons.forEach((button) => {
      clearTimeout(copyTimers.get(button));
      button.textContent = "复制 HEX";
      delete button.dataset.state;
    });
  }

  function clearResults() {
    result = null;
    for (const kind of ["average", "complement"]) {
      const swatch = $(`${kind}-swatch`);
      swatch.style.removeProperty("background-color");
      swatch.setAttribute("aria-label", `${kind === "average" ? "平均色" : "互补色"}色块，等待图像`);
      swatch.firstElementChild.hidden = false;
      $(`${kind}-hex`).textContent = "—";
      $(`${kind}-values`).querySelectorAll("dd").forEach((value) => { value.textContent = "—"; });
    }
    $("gamut-note").hidden = true;
    $("retry").hidden = true;
    $("download-help").textContent = "分析后可下载与原图同尺寸的纯色图，不改变原稿。";
    $("source-size").textContent = "等待图像";
  }

  function clearPreview() {
    $("preview").hidden = true;
    $("preview").removeAttribute("src");
    if (previewUrl) URL.revokeObjectURL(previewUrl);
    previewUrl = null;
    $("preview-fallback").hidden = true;
    $("preview-fallback").textContent = "此浏览器无法预览原稿，仍可分析色彩。";
  }

  function reset() {
    cancelWork();
    currentFile = null;
    clearResults();
    clearPreview();
    $("empty-state").hidden = false;
    $("replace-hint").hidden = true;
    $("filename").textContent = "尚未放入图片";
    $("file-input").value = "";
    delete $("drop-zone").dataset.dragging;
    updateControls();
    status("工作台已清空。粘贴一张新图片，重新开始。");
  }

  function validColor(color) {
    return color && /^#[0-9a-f]{6}$/i.test(color.hex) &&
      Array.isArray(color.rgb) && color.rgb.length === 3 &&
      color.rgb.every((n) => Number.isInteger(n) && n >= 0 && n <= 255) &&
      Number.isFinite(color.lightness) && color.lightness >= 0 && color.lightness <= 1 &&
      Number.isFinite(color.chroma) && color.chroma >= 0 &&
      Number.isFinite(color.hue);
  }

  function showResults(data) {
    for (const kind of ["average", "complement"]) {
      const color = data[kind];
      const name = kind === "average" ? "平均色" : "互补色";
      const swatch = $(`${kind}-swatch`);
      swatch.style.backgroundColor = color.hex;
      swatch.firstElementChild.hidden = true;
      swatch.setAttribute("aria-label", `${name} ${color.hex}，RGB ${color.rgb.join("、")}`);
      $(`${kind}-hex`).textContent = color.hex.toUpperCase();
      const values = $(`${kind}-values`).querySelectorAll("dd");
      values[0].textContent = color.rgb.join(" / ");
      values[1].textContent = `${(color.lightness * 100).toFixed(1)}% / ${color.chroma.toFixed(3)} / ${color.hue.toFixed(1)}°`;
    }
    $("source-size").textContent = `${data.width} × ${data.height} px`;
    $("download-help").textContent = `纯色 PNG · ${data.width} × ${data.height} px · 与原图同尺寸`;
    $("gamut-note").hidden = false;
    $("gamut-note").textContent = data.gamut_adjusted
      ? "本次互补色已降低彩度，以适应 sRGB 色域；明度与目标色相保持不变。"
      : "本次互补色在 sRGB 色域内，无需降低彩度。";
  }

  async function ingest(file) {
    // Invalid input leaves the existing study intact; all valid sources share this path.
    if (!file) return;
    if (file.size > maxBytes) {
      status("图片超过 20 MiB，未开始分析。请换一张较小的图片。", "error");
      return;
    }
    if (!file.size) {
      status("图片文件为空。请重新复制或选择一张图片。", "error");
      return;
    }
    if (file.type && !acceptedTypes.has(file.type)) {
      status("不支持此文件格式。请使用 PNG、JPEG、WebP 或 GIF 图片。", "error");
      return;
    }
    cancelWork();
    const requestGeneration = generation;
    clearResults();
    clearPreview();
    currentFile = file;
    processing = true;
    $("filename").textContent = file.name || "粘贴的图片";
    $("empty-state").hidden = true;
    $("replace-hint").hidden = false;
    previewUrl = URL.createObjectURL(file);
    $("preview").src = previewUrl;
    $("preview").hidden = false;
    $("source-size").textContent = "分析中…";
    updateControls();
    status("正在读取画面、计算平均色与互补色…可粘贴新图替换，或清空取消。");
    try {
      const bytes = await file.arrayBuffer();
      if (generation !== requestGeneration) return;
      const data = await compute("analyze", { bytes }, [bytes]);
      if (generation !== requestGeneration) return;
      if (!validAnalysis(data)) {
        throw new Error("计算模块返回的色彩数据不完整");
      }
      result = data;
      showResults(data);
      remember(data, file);
      status("取色完成。可复制 HEX，或下载与原图同尺寸的互补色纯色图。", "success");
    } catch (error) {
      if (generation !== requestGeneration) return;
      $("source-size").textContent = "分析未完成";
      $("retry").hidden = false;
      status(`分析失败：${error.message}。请重试，或换一张图片。`, "error");
    } finally {
      if (generation === requestGeneration) {
        processing = false;
        updateControls();
      }
    }
  }

  function pickFile(files) {
    const list = Array.from(files || []);
    const file = list.find((item) => acceptedTypes.has(item.type)) || list[0];
    if (file) void ingest(file);
    else status("没有发现图片文件。请复制图片本身，或使用「选择图片」。", "error");
  }

  function selectFile() { $("file-input").click(); }
  $("upload").addEventListener("click", selectFile);
  $("drop-zone").addEventListener("click", selectFile);
  $("drop-zone").addEventListener("keydown", (event) => {
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      selectFile();
    }
  });
  $("file-input").addEventListener("change", (event) => {
    pickFile(event.target.files);
    event.target.value = "";
  });
  document.addEventListener("paste", (event) => {
    const clipboard = event.clipboardData;
    const files = Array.from(clipboard?.files || []);
    if (!files.length) {
      for (const item of Array.from(clipboard?.items || [])) {
        if (item.kind === "file") {
          const file = item.getAsFile();
          if (file) files.push(file);
        }
      }
    }
    if (files.length) {
      event.preventDefault();
      pickFile(files);
    } else {
      status("剪贴板中没有图片。请复制图片本身（不是链接或文字），或选择图片文件。", "error");
    }
  });

  // Prevent the browser from navigating to dropped files, including outside the surface.
  let dragDepth = 0;
  document.addEventListener("dragenter", (event) => {
    if (!Array.from(event.dataTransfer?.types || []).includes("Files")) return;
    event.preventDefault();
    dragDepth += 1;
    $("drop-zone").dataset.dragging = "true";
  });
  document.addEventListener("dragover", (event) => {
    if (!Array.from(event.dataTransfer?.types || []).includes("Files")) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = "copy";
  });
  document.addEventListener("dragleave", () => {
    dragDepth = Math.max(0, dragDepth - 1);
    if (!dragDepth) delete $("drop-zone").dataset.dragging;
  });
  document.addEventListener("drop", (event) => {
    event.preventDefault();
    dragDepth = 0;
    delete $("drop-zone").dataset.dragging;
    pickFile(event.dataTransfer?.files);
  });
  $("preview").addEventListener("error", () => {
    if (!previewUrl) return;
    $("preview").hidden = true;
    $("preview-fallback").hidden = false;
  });
  $("reset").addEventListener("click", reset);
  $("retry").addEventListener("click", () => { if (currentFile) void ingest(currentFile); });

  for (const kind of ["average", "complement"]) {
    const button = $(`copy-${kind}`);
    button.addEventListener("click", async () => {
      if (!result || processing) return;
      const value = result[kind].hex.toUpperCase();
      const copyGeneration = generation;
      try {
        if (!navigator.clipboard?.writeText) throw new Error("clipboard unavailable");
        await navigator.clipboard.writeText(value);
        if (generation !== copyGeneration) return;
        button.textContent = "已复制 ✓";
        button.dataset.state = "copied";
        clearTimeout(copyTimers.get(button));
        copyTimers.set(button, setTimeout(() => {
          button.textContent = "复制 HEX";
          delete button.dataset.state;
        }, 2500));
        status(`${kind === "average" ? "平均色" : "互补色"} ${value} 已复制。`, "success");
      } catch {
        if (generation !== copyGeneration) return;
        const selection = window.getSelection();
        const range = document.createRange();
        range.selectNodeContents($(`${kind}-hex`));
        selection?.removeAllRanges();
        selection?.addRange(range);
        status(`浏览器未允许复制。已选中 ${value}，请按 Ctrl+C / ⌘C 手动复制。`, "error");
      }
    });
  }

  $("download").addEventListener("click", async () => {
    if (!result || processing || downloading) return;
    const downloadGeneration = generation;
    const data = result;
    downloading = true;
    updateControls();
    status("正在生成与原图同尺寸的互补色纯色 PNG…");
    try {
      const png = await compute("render", {
        width: data.width,
        height: data.height,
        color: data.complement.rgb,
      });
      if (generation !== downloadGeneration) return;
      if (!png || !png.byteLength) {
        throw new Error("计算模块未返回 PNG 图片");
      }
      const blob = new Blob([png], { type: "image/png" });
      revokeDownload();
      downloadUrl = URL.createObjectURL(blob);
      const link = document.createElement("a");
      link.href = downloadUrl;
      link.download = `cloor-complement-${data.width}x${data.height}.png`;
      document.body.append(link);
      link.click();
      link.remove();
      // Give the browser time to consume the URL; reset/replacement also revoke it.
      downloadTimer = setTimeout(revokeDownload, 60000);
      status("PNG 已生成，已向浏览器发起下载。", "success");
    } catch (error) {
      if (generation !== downloadGeneration) return;
      status(`下载失败：${error.message}。取色结果已保留，请再次点击下载。`, "error");
    } finally {
      if (generation === downloadGeneration) {
        downloading = false;
        updateControls();
      }
    }
  });
  window.addEventListener("pagehide", (event) => {
    // A back/forward-cache entry keeps this document alive, including its object URLs.
    if (event.persisted) return;
    cancelWork();
    clearPreview();
  });
})();
