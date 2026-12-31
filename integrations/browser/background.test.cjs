// Run with node --test background.test.cjs (Node 20+).
const test = require("node:test");
const assert = require("node:assert/strict");
const vm = require("node:vm");
const fs = require("node:fs");

function companion(...grants) {
  const calls = [];
  const event = { addListener() {} };
  const tab = {
    id: 8, windowId: 3, title: "Work", incognito: false,
    pinned: false, mutedInfo: { muted: true },
    url: "https://example.org/notes?value=hidden#fragment",
  };
  const state = {
    lastFocused: { id: 3, incognito: false },
    bookmarkUrl: tab.url,
  };
  const browser = {
    runtime: { onMessage: event, onStartup: event, onInstalled: event },
    permissions: {
      onRemoved: event,
      contains: async ({ permissions: [name] }) => grants.includes(name),
    },
    tabs: {
      query: async () => [
        { ...tab, incognito: true }, { ...tab, url: "file:///private" },
        { ...tab, url: "https://user:pass@example.org/" }, tab,
      ],
      get: async () => tab,
      update: async (id, opts) => calls.push(opts.active ? ["switch", id] : ["update", id, { ...opts }]),
      reload: async id => calls.push(["reload", id]),
      create: async opts => calls.push(["open", opts.url]),
    },
    windows: {
      update: async id => calls.push(["focus", id]),
      getLastFocused: async () => state.lastFocused,
    },
    history: { search: async () => [{ url: tab.url, title: tab.url }] },
    bookmarks: {
      create: async opts => calls.push(["bookmark", opts.title, opts.url]),
      getRecent: async () => [{ url: state.bookmarkUrl, title: "Saved" }],
      search: async () => [{ url: state.bookmarkUrl, title: "Saved" }],
    },
  };
  const script = fs.readFileSync(`${__dirname}/background.js`, "utf8");
  const navigator = { clipboard: { writeText: async text => calls.push(["copy", text]) } };
  const handle = vm.runInNewContext(`${script}\nhandle`, { browser, URL, crypto, navigator, setTimeout() {} });
  const search = (...sources) => handle({ op: "search", query: "", sources, limit: 10 });
  return { handle, search, calls, tab, state, grants, browser };
}

test("copy uses only the selected result and never returns the target to the launcher", async () => {
  const { search, handle, tab, calls } = companion("tabs", "history", "bookmarks", "clipboardWrite");
  tab.title = "Work [draft]";
  tab.url = "https://example.org/(hidden)";
  const { rows } = await search("tabs", "history", "bookmarks");
  assert.doesNotMatch(JSON.stringify(rows), /hidden|notes|fragment/);
  for (const row of rows) {
    const op = { tabs: "copy_markdown", bookmarks: "copy_title", history: "copy_url" }[row.source];
    assert.ok(row.ops.includes(op));
    const request = { ...row, op, url: "https://unrelated.invalid/", title: "forged" };
    assert.equal(JSON.stringify(await handle(request)), '{"ok":true}');
    await assert.rejects(handle(request));
  }
  assert.deepEqual(calls, [
    ["copy", "[Work \\[draft\\]](https://example.org/%28hidden%29)"],
    ["copy", "Saved"], ["copy", tab.url],
  ]);
});

test("Chromium closes the clipboard document even on failure", async () => {
  const { search, handle, browser, calls } = companion("bookmarks", "clipboardWrite");
  browser.offscreen = {
    createDocument: async opts => calls.push(opts.url),
    closeDocument: async () => calls.push("close"),
  };
  browser.runtime.sendMessage = async msg => { calls.push(msg.target); return false; };
  const { rows } = await search("bookmarks");
  await assert.rejects(handle({ ...rows[0], op: "copy_url" }));
  assert.deepEqual(calls, ["clipboard.html", "clipboard", "close"]);
});

test("bookmark, clipboard and tab controls enforce source and live grants", async () => {
  const { search, handle, grants, calls, tab } = companion("history", "tabs");
  const { rows } = await search("history");
  for (const op of ["pin", "reload", "bookmark", "copy_url"]) {
    assert.ok(!rows[0].ops.includes(op));
    await assert.rejects(handle({ ...rows[0], op }));
  }
  grants.push("bookmarks", "clipboardWrite");
  const result = (await search("history")).rows[0];
  grants.pop();
  await assert.rejects(handle({ ...result, op: "copy_url" }));
  grants.pop();
  await assert.rejects(handle({ ...result, op: "bookmark" }));
  grants.push("bookmarks");
  await handle({ ...result, op: "bookmark", title: "forged", url: "https://invalid.example/" });
  assert.deepEqual(calls, [["bookmark", "example.org", tab.url]]);
});

test("tab actions are state-specific and reject stale, private or pending navigation", async () => {
  const { search, handle, tab, calls } = companion("tabs", "clipboardWrite", "bookmarks");
  const row = async () => (await search("tabs")).rows[0];
  const initial = await row();
  for (const op of ["unpin", "mute", "close"]) await assert.rejects(handle({ ...initial, op }));
  for (const op of ["reload", "pin", "unmute"]) await handle({ ...await row(), op });
  tab.pinned = true;
  tab.mutedInfo.muted = false;
  for (const op of ["unpin", "mute", "bookmark"]) await handle({ ...await row(), op });
  const pending = await row();
  tab.pendingUrl = "https://example.org/new";
  await assert.rejects(handle({ ...pending, op: "reload" }));
  delete tab.pendingUrl;
  tab.incognito = true;
  await assert.rejects(handle({ ...initial, op: "copy_url" }));
  assert.deepEqual(calls, [
    ["reload", 8], ["update", 8, { pinned: true }], ["update", 8, { muted: false }],
    ["update", 8, { pinned: false }], ["update", 8, { muted: true }],
    ["bookmark", "Work", tab.url],
  ]);
});

test("only granted sources and normal web tabs; no URL in responses", async () => {
  const { search, handle, calls } = companion("tabs");
  await assert.rejects(search("history"));
  const { rows } = await search("tabs");
  assert.equal(rows.length, 1);
  assert.equal(rows[0].host, "example.org");
  assert.doesNotMatch(JSON.stringify(rows), /hidden|fragment|notes/);
  await handle({ ...rows[0], op: "switch" });
  assert.deepEqual(calls, [["switch", 8], ["focus", 3]]);
  await assert.rejects(handle({ ...rows[0], op: "switch" }));
});

test("a handle can only be claimed once even by concurrent requests", async () => {
  const { handle, search, calls } = companion("tabs");
  const { rows } = await search("tabs");
  const request = { ...rows[0], op: "switch" };
  const attempts = await Promise.allSettled([handle(request), handle(request)]);
  assert.equal(attempts.filter(r => r.status === "fulfilled").length, 1);
  assert.equal(calls.length, 2);
});

test("reject stale tab after navigation", async () => {
  const { search, handle, tab, calls } = companion("tabs");
  const { rows } = await search("tabs");
  tab.url = "https://example.org/changed";
  await assert.rejects(handle({ ...rows[0], op: "switch" }));
  assert.deepEqual(calls, []);
});

test("open original history and bookmark URLs only via matching handles", async () => {
  const { search, handle, tab, calls } = companion("bookmarks", "history");
  const { rows } = await search("bookmarks", "history");
  assert.equal(rows.length, 2);
  assert.equal(rows[1].title, "");
  await assert.rejects(handle({ ...rows[0], source: "history", op: "open" }));
  for (const row of rows) {
    await handle({ ...row, op: "open", url: "https://unrelated.invalid/" });
  }
  assert.deepEqual(calls, [["open", tab.url], ["focus", 3], ["open", tab.url], ["focus", 3]]);
});

test("subsequent searches preserve earlier active result IDs within bounded LRU", async () => {
  const { search, handle, calls } = companion("tabs", "bookmarks");
  const first = await search("tabs");
  const second = await search("bookmarks");
  assert.equal(first.rows.length, 1);
  assert.equal(second.rows.length, 1);
  // First search's result ID remains valid after a subsequent search.
  await handle({ ...first.rows[0], op: "switch" });
  assert.deepEqual(calls, [["switch", 8], ["focus", 3]]);
  // Evict beyond MAX_RESULTS (200).
  for (let i = 0; i < 205; i++) {
    await search("bookmarks");
  }
  await assert.rejects(handle({ ...second.rows[0], op: "open" }));
});

test("partial source grants succeed with granted sources and normalize open URLs", async () => {
  const { search, handle, calls, state } = companion("bookmarks");
  state.bookmarkUrl = "https://EXAMPLE.ORG/path";
  // history is ungranted, bookmarks is granted -> succeeds with bookmark row.
  const { rows } = await search("bookmarks", "history");
  assert.equal(rows.length, 1);
  assert.equal(rows[0].source, "bookmarks");
  await handle({ ...rows[0], op: "open" });
  assert.deepEqual(calls, [["open", "https://example.org/path"], ["focus", 3]]);
});

test("guard null or incognito last focused window on open", async () => {
  const { search, handle, calls, state } = companion("bookmarks");
  const { rows } = await search("bookmarks");
  state.lastFocused = null;
  await assert.rejects(handle({ ...rows[0], op: "open" }));
  assert.deepEqual(calls, []);
});

test("connects on startup and reconnects with bounded exponential backoff", async () => {
  const event = { addListener() {} };
  const ports = [];
  const timers = [];
  let alarm, wake;
  const browser = {
    alarms: {
      create(name) { alarm = name; },
      onAlarm: { addListener(fn) { wake = fn; } },
    },
    runtime: {
      onMessage: event,
      onStartup: event,
      onInstalled: event,
      connectNative(name) {
        assert.equal(name, "local.aerocast.browser");
        const disconnectListeners = [];
        const messageListeners = [];
        const p = {
          onDisconnect: { addListener: fn => disconnectListeners.push(fn) },
          onMessage: { addListener: fn => messageListeners.push(fn) },
          postMessage() {},
          triggerDisconnect() { disconnectListeners.forEach(fn => fn()); },
          triggerMessage(msg) { messageListeners.forEach(fn => fn(msg)); },
        };
        ports.push(p);
        return p;
      },
    },
    permissions: { onRemoved: event, contains: async () => false },
    tabs: {},
    windows: {},
    history: {},
    bookmarks: {},
  };
  const script = fs.readFileSync(`${__dirname}/background.js`, "utf8");
  vm.runInNewContext(script, {
    browser,
    URL,
    crypto,
    setTimeout(fn, delay) { timers.push({ fn, delay }); },
  });
  assert.equal(ports.length, 1);
  // Disconnect repeatedly and confirm bounded backoff: 1000, 2000, 4000, 8000, 16000, 30000, 30000
  const expectedDelays = [1000, 2000, 4000, 8000, 16000, 30000, 30000];
  for (const expected of expectedDelays) {
    ports.at(-1).triggerDisconnect();
    const timer = timers.pop();
    assert.equal(timer.delay, expected);
    timer.fn();
  }
  assert.equal(ports.length, 1 + expectedDelays.length);
  // Receiving a message resets backoff to 1000ms.
  ports.at(-1).triggerMessage({ op: "unknown" });
  ports.at(-1).triggerDisconnect();
  assert.equal(timers.pop().delay, 1000);
  assert.ok(alarm);
  wake({ name: alarm });
  assert.equal(ports.length, 2 + expectedDelays.length);
  wake({ name: alarm });
  assert.equal(ports.length, 2 + expectedDelays.length);
});
