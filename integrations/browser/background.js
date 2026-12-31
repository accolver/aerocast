const api = globalThis.browser ?? chrome;
const sources = ["tabs", "bookmarks", "history"];
const MAX_RESULTS = 200;
const RESULT_TTL_MS = 60000;
const MIN_RECONNECT_MS = 1000;
const MAX_RECONNECT_MS = 30000;
const RECONNECT_ALARM = "aerocast-reconnect";
const results = new Map();
let generation = 0;

function invalidateResults() {
  generation++;
  results.clear();
}
let port;
let reconnectDelay = MIN_RECONNECT_MS;
let reconnectScheduled = false;

function pruneResults(now = Date.now()) {
  for (const [id, entry] of results) {
    if (entry.expires <= now) results.delete(id);
  }
  while (results.size > MAX_RESULTS) {
    const oldest = results.keys().next().value;
    results.delete(oldest);
  }
}

async function allowed(source) {
  return sources.includes(source) && api.permissions.contains({ permissions: [source] });
}

function page(item, source) {
  if (source === "tabs" && (item.incognito !== false || !Number.isInteger(item.id) || item.id < 0)) return;
  let url;
  try { url = new URL(item.url); } catch { return; }
  if (!["http:", "https:"].includes(url.protocol) || url.username || url.password) return;
  // Browsers often use the full URL as an untitled page's title.
  const title = (item.title || "").replace(/[\p{Cc}\p{Cf}]/gu, " ").trim();
  const looksLikeUrl = /:\/\/|[?#]\S+=/i.test(title) ||
    title.toLowerCase().includes(`${url.host.toLowerCase()}/`);
  return {
    host: url.hostname,
    title: looksLikeUrl ? "" : Array.from(title).slice(0, 200).join(""),
    url: item.url,
    href: url.href,
    target: item.id,
    pinned: item.pinned,
    muted: item.mutedInfo?.muted,
    source,
  };
}

const copyOps = ["copy_url", "copy_markdown", "copy_title"];

function copyText(entry, op) {
  const label = entry.title || entry.host;
  if (op === "copy_title") return label;
  if (op === "copy_url") return entry.href;
  const escaped = label.replace(/[\\[\]`*_<>~&]/g, "\\$&");
  const href = entry.href.replaceAll("(", "%28").replaceAll(")", "%29");
  return `[${escaped}](${href})`;
}

async function copy(entry, op, validate) {
  const text = copyText(entry, op);
  if (!api.offscreen) {
    await validate();
    await navigator.clipboard.writeText(text);
    return;
  }
  await api.offscreen.createDocument({
    url: "clipboard.html", reasons: ["CLIPBOARD"], justification: "Copy a selected browser result",
  });
  try {
    await validate();
    if (await api.runtime.sendMessage({ target: "clipboard", text }) !== true) throw new Error();
  } finally {
    await api.offscreen.closeDocument();
  }
}

function operations(entry, clipboard, bookmarks) {
  const ops = [entry.source === "tabs" ? "switch" : "open"];
  if (clipboard) ops.push(...copyOps);
  if (bookmarks && entry.source !== "bookmarks") ops.push("bookmark");
  if (entry.source === "tabs") {
    if (api.tabs.reload) ops.push("reload");
    if (typeof entry.pinned === "boolean") ops.push(entry.pinned ? "unpin" : "pin");
    if (typeof entry.muted === "boolean") ops.push(entry.muted ? "unmute" : "mute");
  }
  return ops;
}

async function find(source, query) {
  if (!await allowed(source)) throw new Error();
  if (source === "tabs") {
    const terms = query.toLowerCase().split(/\s+/);
    return (await api.tabs.query({ windowType: "normal" })).filter(tab =>
      tab.incognito === false && terms.every(term =>
        `${tab.title} ${tab.url}`.toLowerCase().includes(term)));
  }
  if (source === "bookmarks") {
    return query ? api.bookmarks.search(query) : api.bookmarks.getRecent(100);
  }
  return api.history.search({ text: query, startTime: 0, maxResults: 100 });
}

async function handle(request) {
  const started = generation;
  if (request.op === "search") {
    const { query, limit } = request;
    if (typeof query !== "string" || query.length > 1024 ||
        !Number.isInteger(limit) || limit < 1 || limit > 50 ||
        !Array.isArray(request.sources)) throw new Error();
    const selected = sources.filter(s => request.sources.includes(s));
    if (selected.length === 0) throw new Error();
    const settled = await Promise.allSettled(selected.map(async source => {
      const items = await find(source, query);
      return items.slice(0, 100).map(item => page(item, source)).filter(Boolean);
    }));
    const groups = settled.filter(r => r.status === "fulfilled").map(r => r.value);
    const [clipboard, bookmarks] = await Promise.all([
      api.permissions.contains({ permissions: ["clipboardWrite"] }),
      allowed("bookmarks"),
    ]);
    if (groups.length === 0 || started !== generation) throw new Error();
    // Interleave sources so a large tab list cannot hide every bookmark.
    const now = Date.now();
    pruneResults(now);
    const expires = now + RESULT_TTL_MS;
    const rows = [];
    for (let i = 0; i < 100 && rows.length < limit; i++) {
      for (const group of groups) {
        const entry = group[i];
        if (!entry || rows.length === limit) continue;
        const id = crypto.randomUUID().replaceAll("-", "");
        entry.expires = expires;
        entry.ops = operations(entry, clipboard, bookmarks);
        results.set(id, entry);
        const { source, host, title } = entry;
        rows.push({ id, source, host, title, ops: [...entry.ops] });
      }
    }
    pruneResults(now);
    setTimeout(() => pruneResults(), RESULT_TTL_MS);
    return { rows };
  }

  const { source, id, op } = request;
  pruneResults();
  const entry = results.get(id);
  if (!entry || entry.source !== source || !entry.ops.includes(op) || !await allowed(source) ||
      (op === "bookmark" && !await allowed("bookmarks")) ||
      (copyOps.includes(op) && !await api.permissions.contains({ permissions: ["clipboardWrite"] })) ||
      !results.delete(id)) throw new Error();
  const check = () => {
    if (started !== generation || entry.expires <= Date.now()) throw new Error();
  };
  const validate = async () => {
    let tab;
    if (source === "tabs") {
      tab = await api.tabs.get(entry.target);
      if (tab.id !== entry.target || tab.incognito !== false || tab.url !== entry.url ||
          (tab.pendingUrl && tab.pendingUrl !== entry.url)) throw new Error();
    }
    check();
    return tab;
  };
  if (copyOps.includes(op)) {
    // Validate after opening the clipboard document, just before the write.
    await copy(entry, op, validate);
    return { ok: true };
  }
  const tab = await validate();
  if (op === "bookmark") {
    await api.bookmarks.create({ title: entry.title || entry.host, url: entry.href });
  } else if (op === "reload") {
    await api.tabs.reload(tab.id);
  } else if (op === "pin" || op === "unpin") {
    await api.tabs.update(tab.id, { pinned: op === "pin" });
  } else if (op === "mute" || op === "unmute") {
    await api.tabs.update(tab.id, { muted: op === "mute" });
  } else if (op === "switch") {
    await api.tabs.update(tab.id, { active: true });
    await api.windows.update(tab.windowId, { focused: true });
  } else if (source !== "tabs" && op === "open") {
    const win = await api.windows.getLastFocused({ windowTypes: ["normal"] });
    check();
    if (!win || win.incognito !== false) throw new Error();
    await api.tabs.create({ windowId: win.id, url: entry.href, active: true });
    await api.windows.update(win.id, { focused: true });
  } else throw new Error();
  return { ok: true };
}

function scheduleReconnect() {
  if (port || reconnectScheduled) return;
  reconnectScheduled = true;
  const delay = reconnectDelay;
  reconnectDelay = Math.min(reconnectDelay * 2, MAX_RECONNECT_MS);
  // A suspended MV3 worker loses short timers. Keep a named wake-up as backup.
  api.alarms?.create(RECONNECT_ALARM, { delayInMinutes: 1 });
  setTimeout(() => {
    reconnectScheduled = false;
    connect();
  }, delay);
}

function connect() {
  if (port || typeof api.runtime?.connectNative !== "function") return;
  let connection;
  try {
    connection = api.runtime.connectNative("local.aerocast.browser");
  } catch {
    scheduleReconnect();
    return;
  }
  if (!connection) {
    scheduleReconnect();
    return;
  }
  port = connection;
  connection.onDisconnect.addListener(() => {
    void api.runtime.lastError;
    if (port !== connection) return;
    invalidateResults();
    port = undefined;
    scheduleReconnect();
  });
  connection.onMessage.addListener(async request => {
    if (connection !== port) return;
    reconnectDelay = MIN_RECONNECT_MS;
    let response;
    try { response = await handle(request); } catch { response = { ok: false }; }
    if (connection === port) connection.postMessage(response);
  });
}

api.alarms?.onAlarm.addListener(({ name }) => {
  if (name !== RECONNECT_ALARM || port) return;
  reconnectScheduled = false;
  connect();
});
api.permissions.onRemoved.addListener(invalidateResults);
api.runtime.onMessage.addListener(message => {
  if (message === "connect") {
    reconnectDelay = MIN_RECONNECT_MS;
    connect();
  }
});
api.runtime.onStartup.addListener(connect);
api.runtime.onInstalled.addListener(connect);
connect();
