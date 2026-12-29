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
  if (source === "tabs" && (item.incognito !== false || !Number.isInteger(item.id))) return;
  let url;
  try { url = new URL(item.url); } catch { return; }
  if (!["http:", "https:"].includes(url.protocol) || url.username || url.password) return;
  // Browsers often use the full URL as an untitled page's title.
  const title = (item.title || "").replace(/[\p{Cc}\p{Cf}]/gu, " ").trim();
  return {
    host: url.hostname,
    title: /https?:\/\/|[?#]\S+=/i.test(title) ? "" : Array.from(title).slice(0, 200).join(""),
    url: item.url,
    href: url.href,
    target: item.id,
    source,
  };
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
        results.set(id, entry);
        const { source, host, title } = entry;
        rows.push({ id, source, host, title });
      }
    }
    pruneResults(now);
    setTimeout(() => pruneResults(), RESULT_TTL_MS);
    return { rows };
  }

  const { source, id, op } = request;
  pruneResults();
  const entry = results.get(id);
  if (!entry || entry.source !== source || op !== (source === "tabs" ? "switch" : "open") ||
      !await allowed(source) || entry.expires <= Date.now() || !results.delete(id)) throw new Error();
  if (source === "tabs" && op === "switch") {
    const tab = await api.tabs.get(entry.target);
    if (started !== generation || tab.incognito !== false || tab.url !== entry.url) throw new Error();
    await api.tabs.update(tab.id, { active: true });
    await api.windows.update(tab.windowId, { focused: true });
  } else if (source !== "tabs" && op === "open") {
    const win = await api.windows.getLastFocused({ windowTypes: ["normal"] });
    if (started !== generation || !win || win.incognito !== false) throw new Error();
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
