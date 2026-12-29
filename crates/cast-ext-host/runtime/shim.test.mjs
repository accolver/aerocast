import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { spawn } from "node:child_process";

import { transformJsx, transformJsxTs } from "./jsx.mjs";
import * as api from "./shim.mjs";

const __dirname = dirname(fileURLToPath(import.meta.url));
const LOADER_PATH = join(__dirname, "loader.mjs");

function flushMicrotasks() {
  return new Promise((r) => queueMicrotask(() => queueMicrotask(r)));
}

test("bare generic arrow and JSX text starting with parentheses coexist", () => {
  const js = transformJsxTs("const id = <T>(x: T): T => x; const node = <Box>(ok)</Box>;");
  assert.match(js, /createElement\(Box, null, "\(ok\)"\)/);
  assert.equal(Function(js.split("\n").slice(1).join("\n").split("const node")[0] + "return id(42)")(), 42);
});

test("JSX rejects mismatched or unterminated closing tags", () => {
  for (const src of ["<List></Grid>", "<><A /></B>", "<List>", "<A></A"]) {
    assert.throws(() => transformJsx(src), SyntaxError);
  }
});

test("JSX ignores comment-only children and preserves expressions ending in line comments", () => {
  const js = transformJsx("<List>{// note\n}{1 // ok\n}</List>");
  const el = Function("__aerocast_react", "List", `return ${js.split("\n").slice(1).join("\n")}`)(api, api.List);
  assert.equal(el.props.children, 1);
});

test("enum lowering respects literals, comment delimiters and member expressions", () => {
  const js = transformJsxTs(`
    const example = "enum Fake { A }";
    enum Flags { A = Math.max(1, 1 << 2), /* , */ B, Both = A | B, Path = "https://x,y}" }
  `, "flags.ts");
  assert.deepEqual(Function(js + "; return [example, Flags.B, Flags[5], Flags.Path]")(),
    ["enum Fake { A }", 5, "Both", "https://x,y}"]);
});

test("capability checks reflect grants and fail closed after re-init", () => {
  const runtime = api.__aerocast_runtime;
  runtime.init({ capabilities: ["clipboard_read"] });
  assert.equal(api.environment.canAccess("clipboard_read"), true);
  assert.equal(api.environment.canAccess(api.Clipboard.readText), true);
  assert.equal(api.environment.canAccess(api.Clipboard.copy), false);
  assert.equal(api.environment.canAccess("DARK_MODE_TOGGLE"), false);
  runtime.init({});
  assert.equal(api.environment.canAccess("clipboard_read"), false);
});

test("OAuth token exchange uses the host's bound loopback URI", async () => {
  const runtime = api.__aerocast_runtime;
  const redirectUri = "http://127.0.0.1:34567/callback";
  runtime.setEmitter(msg => runtime.handleHostResponse(msg.request_id, true,
    msg.op === "oauth.pkce_create" ? { state: "s", codeVerifier: "v", codeChallenge: "c" }
      : { authorizationCode: "ok", redirectUri }));
  const client = new api.OAuth.PKCEClient({});
  const req = await client.authorizationRequest({ endpoint: "https://example.com/" });
  const result = await client.authorize(req);
  assert.equal(result.authorizationCode, "ok");
  assert.equal(req.redirectURI, redirectUri);
  assert.equal(new URL(req.toURL()).searchParams.get("redirect_uri"), redirectUri);
});

test("selection ignores stale sessions, frames and fractional indices", async () => {
  const runtime = api.__aerocast_runtime;
  const selections = [];
  let frame;
  runtime.setEmitter(msg => { frame = msg.frame_id; });
  await runtime.mountCommand(12, () => api.createElement(api.List,
    { onSelectionChange: id => selections.push(id) },
    ...["a", "b"].map(id => api.createElement(api.List.Item, { id, title: id }))), {});
  const intent = { kind: "select_index", index: 1, session_id: 12, frame_id: frame };
  for (const change of [{ session_id: 13 }, { frame_id: frame + 1 }, { index: 0.5 }, {}]) {
    runtime.handleUiIntent({ ...intent, ...change });
  }
  assert.deepEqual(selections, ["b"]);
  runtime.unmountAll();
});

test("jsx.mjs transforms JSX elements, fragments, spreads, comments, and TS generics", () => {
  const src = `
    import type { ReactNode } from "react";
    import { List, ActionPanel, Action, useState } from "@raycast/api";

    interface Item { id: string; title: string; }
    enum Status { Open = "open", Closed = "closed" }

    const identity = <T,>(val: T): T => val;

    export default function Command(): ReactNode {
      const [items, setItems] = useState<Item[]>([{ id: "1", title: "Hello" }]);
      const extra = { subtitle: "World" };
      const flag = 1 < 2 && 3 > 1;
      return (
        <>
          {/* ignore comment */}
          <List isLoading={!flag} searchBarPlaceholder="Find &amp; run">
            {items.map((item) => (
              <List.Item
                key={item.id}
                title={identity(item.title)}
                {...extra}
                actions={
                  <ActionPanel>
                    <Action.CopyToClipboard content={Status.Open} />
                  </ActionPanel>
                }
              />
            ))}
          </List>
        </>
      );
    }
  `;

  const js = transformJsxTs(src, "src/index.tsx");
  assert.match(js, /import \* as __aerocast_react from "react"/);
  assert.match(js, /__aerocast_react\.createElement\(__aerocast_react\.Fragment/);
  assert.match(js, /__aerocast_react\.createElement\(List\.Item/);
  assert.match(js, /\.\.\.extra/);
  assert.match(js, /"Find & run"/);
  assert.doesNotMatch(js, /ignore comment/);
  assert.match(js, /1 < 2 && 3 > 1/);
  assert.doesNotMatch(js, /\benum Status/);
  assert.match(js, /["']open["']/);
});

test("shim.mjs reconciles List, built-in search filtering, Detail pane, Dropdown, and CopyToClipboard", async () => {
  const events = [];
  const runtime = api.__aerocast_runtime;
  runtime.setEmitter((msg) => {
    events.push(msg);
    if (msg.method === "host_request" && msg.op === "clipboard.copy") {
      runtime.handleHostResponse(msg.request_id, true, { ok: true }, null);
    }
  });
  runtime.init({
    pluginId: "ext.demo",
    preferences: { token: "abc" },
    capabilities: ["clipboard_write"],
    supportPath: "",
    assetsPath: "",
    appearance: "dark",
  });
  runtime.configureCommand({ sessionId: 7, commandId: "search", commandMode: "view" });

  function DemoList() {
    const [cat, setCat] = api.useState("all");
    const items = [
      { id: "rust", title: "Rust", subtitle: "Systems", cat: "lang", md: "# Rust\nFast" },
      { id: "ts", title: "TypeScript", subtitle: "Typed JS", cat: "lang", md: "# TS\nTyped" },
      { id: "sqlite", title: "SQLite", subtitle: "Database", cat: "db", md: "# SQLite" },
    ].filter((x) => cat === "all" || x.cat === cat);

    return api.createElement(
      api.List,
      {
        isShowingDetail: true,
        searchBarPlaceholder: "Filter tools...",
        searchBarAccessory: api.createElement(
          api.List.Dropdown,
          { tooltip: "Category", value: cat, onChange: setCat },
          api.createElement(api.List.Dropdown.Item, { title: "All", value: "all" }),
          api.createElement(api.List.Dropdown.Item, { title: "Databases", value: "db" })
        ),
      },
      ...items.map((item) =>
        api.createElement(api.List.Item, {
          key: item.id,
          id: item.id,
          title: item.title,
          subtitle: item.subtitle,
          accessories: [{ tag: item.cat }],
          detail: api.createElement(api.List.Item.Detail, {
            markdown: item.md,
            metadata: api.createElement(
              api.List.Item.Detail.Metadata,
              null,
              api.createElement(api.List.Item.Detail.Metadata.Label, {
                title: "Kind",
                text: item.cat,
              })
            ),
          }),
          actions: api.createElement(
            api.ActionPanel,
            null,
            api.createElement(api.Action.CopyToClipboard, {
              title: "Copy Name",
              content: item.title,
            })
          ),
        })
      )
    );
  }

  await runtime.mountCommand(7, DemoList, {});
  const firstRender = events.find((e) => e.method === "render_tree");
  assert.ok(firstRender);
  assert.equal(firstRender.view.kind, "list");
  assert.equal(firstRender.view.sections[0].items.length, 3);
  assert.equal(firstRender.view.detail_pane.markdown, "# Rust\nFast");
  assert.deepEqual(firstRender.view.detail_pane.metadata, [{ label: "Kind", value: "lang" }]);
  assert.deepEqual(firstRender.view.filter.options, [
    { id: "all", label: "All" },
    { id: "db", label: "Databases" },
  ]);

  // Built-in search filtering
  events.length = 0;
  runtime.handleQueryChanged(7, firstRender.frame_id, "type");
  const filtered = events.find((e) => e.method === "render_tree");
  assert.equal(filtered.view.sections[0].items.length, 1);
  assert.equal(filtered.view.sections[0].items[0].title, "TypeScript");
  assert.equal(filtered.view.detail_pane.markdown, "# TS\nTyped");

  // Trigger CopyToClipboard action
  events.length = 0;
  const copyActionId = filtered.view.sections[0].items[0].actions[0].id;
  await runtime.handleExecuteAction(7, firstRender.frame_id, "ts", copyActionId);
  const copyReq = events.find((e) => e.method === "host_request" && e.op === "clipboard.copy");
  assert.equal(copyReq.params.text, "TypeScript");
  assert.ok(events.some((e) => e.method === "show_hud" && e.message === "Copied to Clipboard"));

  // Filter dropdown change
  events.length = 0;
  runtime.handleQueryChanged(7, firstRender.frame_id, "");
  runtime.handleFilterChanged(7, firstRender.frame_id, "db");
  await flushMicrotasks();
  const afterDropdown = events.filter((e) => e.method === "render_tree").at(-1);
  assert.equal(afterDropdown.view.sections[0].items.length, 1);
  assert.equal(afterDropdown.view.sections[0].items[0].id, "sqlite");

  runtime.unmountAll();
});

test("shim.mjs reconciles Grid, Form submission coercion, and useNavigation push/pop", async () => {
  const events = [];
  const runtime = api.__aerocast_runtime;
  runtime.setEmitter((msg) => events.push(msg));
  runtime.init({ pluginId: "ext.nav", preferences: {}, capabilities: [] });
  runtime.configureCommand({ sessionId: 9, commandId: "main", commandMode: "view" });

  let submittedValues = null;
  let cleanedUp = false;

  function ChildForm() {
    const { pop } = api.useNavigation();
    api.useEffect(() => {
      return () => {
        cleanedUp = true;
      };
    }, []);
    return api.createElement(
      api.Form,
      {
        navigationTitle: "Create Note",
        actions: api.createElement(
          api.ActionPanel,
          null,
          api.createElement(api.Action.SubmitForm, {
            title: "Save Note",
            onSubmit(vals) {
              submittedValues = vals;
              pop();
            },
          })
        ),
      },
      api.createElement(api.Form.TextField, { id: "title", title: "Title", defaultValue: "Draft" }),
      api.createElement(api.Form.Checkbox, { id: "pinned", label: "Pinned", defaultValue: false }),
      api.createElement(
        api.Form.TagPicker,
        { id: "tags", title: "Tags" },
        api.createElement(api.Form.TagPicker.Item, { value: "work", title: "Work" }),
        api.createElement(api.Form.TagPicker.Item, { value: "urgent", title: "Urgent" })
      )
    );
  }

  function RootGrid() {
    const { push } = api.useNavigation();
    return api.createElement(
      api.Grid,
      { columns: 4, searchBarPlaceholder: "Search icons" },
      api.createElement(api.Grid.Item, {
        id: "new",
        title: "New Note",
        content: "📝",
        actions: api.createElement(
          api.ActionPanel,
          null,
          api.createElement(api.Action, {
            title: "Open Form",
            onAction: () => push(api.createElement(ChildForm)),
          })
        ),
      })
    );
  }

  await runtime.mountCommand(9, RootGrid, {});
  const rootRender = events.find((e) => e.method === "render_tree");
  assert.equal(rootRender.view.kind, "grid");
  assert.equal(rootRender.view.columns, 4);

  // Push form view
  events.length = 0;
  const openAction = rootRender.view.sections[0].items[0].actions[0].id;
  await runtime.handleExecuteAction(9, rootRender.frame_id, "new", openAction);
  const pushEvt = events.find((e) => e.method === "push_view");
  assert.ok(pushEvt);
  assert.equal(pushEvt.view.kind, "form");
  assert.equal(pushEvt.view.submit_label, "Save Note");
  assert.equal(pushEvt.view.fields.length, 3);
  assert.equal(runtime.getStackDepth(), 2);

  // Submit form and trigger pop()
  events.length = 0;
  await runtime.handleSubmitForm(9, pushEvt.frame_id, {
    title: "Release Notes",
    pinned: "true",
    tags: "work,urgent",
  });
  assert.deepEqual(submittedValues, {
    title: "Release Notes",
    pinned: true,
    tags: ["work", "urgent"],
  });
  assert.equal(cleanedUp, true);
  assert.ok(events.some((e) => e.method === "pop_view"));
  assert.equal(runtime.getStackDepth(), 1);

  runtime.unmountAll();
});

test("shim.mjs Cache persists inside supportPath with capacity eviction and subscribers", () => {
  const dir = mkdtempSync(join(tmpdir(), "aerocast-cache-"));
  try {
    api.__aerocast_runtime.init({
      pluginId: "ext.cachetest",
      supportPath: dir,
      preferences: {},
      capabilities: [],
    });

    const notifications = [];
    const cache = new api.Cache({ namespace: "../escape/ns", capacity: 32 });
    assert.ok(cache.storageDirectory.startsWith(dir));
    const unsub = cache.subscribe((k, v) => notifications.push([k, v]));

    cache.set("a", "1234567890");
    cache.set("b", "abcdefghij");
    assert.equal(cache.get("a"), "1234567890");
    assert.equal(cache.has("b"), true);

    // Trigger LRU eviction ("b" is now older than "a" because we read "a")
    cache.set("c", "zzzzzzzzzzzzzzzz");
    assert.equal(cache.has("b"), false);
    assert.equal(cache.has("c"), true);

    // Reload from disk in fresh Cache instance
    const reloaded = new api.Cache({ namespace: "../escape/ns", capacity: 32 });
    assert.equal(reloaded.get("c"), "zzzzzzzzzzzzzzzz");

    unsub();
    assert.ok(notifications.length >= 3);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

async function runLoaderSubprocess(bin, args, extDir, tsxContent, commandId = "hello", queuedQuery = false) {
  mkdirSync(join(extDir, "src"), { recursive: true });
  const entry = join(extDir, "src", `${commandId}.tsx`);
  writeFileSync(entry, tsxContent, "utf8");

  return new Promise((resolve, reject) => {
    const child = spawn(bin, [...args, LOADER_PATH], {
      env: {
        PATH: process.env.PATH,
        HOME: process.env.HOME,
        TMPDIR: tmpdir(),
        AEROCAST_EXT_ID: "ext.subproc",
        AEROCAST_EXT_ROOT: extDir,
        AEROCAST_SUPPORT_PATH: join(extDir, ".support"),
        AEROCAST_COMMAND_ENTRYPOINTS: JSON.stringify({ [commandId]: entry }),
        AEROCAST_COMMAND_MODES: JSON.stringify({ [commandId]: "view" }),
      },
      stdio: ["pipe", "pipe", "pipe"],
    });

    const received = [];
    let stderr = "";
    let buf = "";
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      reject(new Error(`Timed out waiting for ${bin} loader. stderr:\n${stderr}`));
    }, 10000);

    child.stderr.on("data", (chunk) => {
      stderr += chunk.toString();
    });

    child.stdout.on("data", (chunk) => {
      buf += chunk.toString();
      let nl;
      while ((nl = buf.indexOf("\n")) !== -1) {
        const line = buf.slice(0, nl).trim();
        buf = buf.slice(nl + 1);
        if (!line) continue;
        const msg = JSON.parse(line);
        received.push(msg);
        if (msg.method === "host_request") {
          child.stdin.write(JSON.stringify({ method: "host_response", request_id: msg.request_id, ok: true, result: { text: "ready" } }) + "\n");
        } else if (["render_tree", "command_complete", "error"].includes(msg.method)) {
          child.stdin.write(JSON.stringify({ method: "shutdown" }) + "\n");
        }
      }
    });

    child.on("exit", (code) => {
      clearTimeout(timer);
      resolve({ code, received, stderr });
    });

    child.stdin.write(
      JSON.stringify({
        method: "init",
        plugin_id: "ext.subproc",
        preferences: { greeting: "Ahoy", enabled: "false" },
        capabilities: [],
        support_path: join(extDir, ".support"),
        assets_path: "",
        appearance: "dark",
      }) + "\n"
    );
    child.stdin.write(
      JSON.stringify({
        method: "invoke_command",
        session_id: 1,
        command_id: commandId,
        arguments: {},
        fallback_text: null,
        launch_context: null,
      }) + "\n"
    );
    if (queuedQuery) child.stdin.write(JSON.stringify({ method: "query_changed", session_id: 1, query: "ready" }) + "\n");
  });
}

test("loader awaits async views and orders early queries without blocking host responses", async () => {
  const dir = mkdtempSync(join(tmpdir(), "aerocast-queue-"));
  try {
    const { received } = await runLoaderSubprocess(process.execPath, [], dir, `
      import { List, getSelectedText } from "@raycast/api";
      export default async function Command() {
        const text = await getSelectedText();
        return <List><List.Item title={text}/></List>;
      }
    `, "hello", true);
    assert.deepEqual(received.filter(m => m.method === "render_tree").map(m => m.view.query), ["", "ready"]);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("loader decodes checkbox preferences and applies command defaults", async () => {
  const dir = mkdtempSync(join(tmpdir(), "aerocast-prefs-"));
  try {
    writeFileSync(join(dir, "package.json"), JSON.stringify({
      preferences: [{ name: "enabled", type: "checkbox", default: true }],
      commands: [{ name: "hello", preferences: [{ name: "label", type: "textfield", default: "false" }] }],
    }));
    const { received } = await runLoaderSubprocess(process.execPath, [], dir, `
      import { List, getPreferenceValues } from "@raycast/api";
      export default function Command() {
        const p = getPreferenceValues();
        return <List><List.Item title={JSON.stringify([p.enabled, p.label])}/></List>;
      }
    `);
    assert.equal(received.at(-1).view.sections[0].items[0].title, '[false,"false"]');
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("loader.mjs executes a real .tsx Raycast extension end-to-end under Node", async () => {
  const dir = mkdtempSync(join(tmpdir(), "aerocast-node-ext-"));
  try {
    const tsx = `
      import { List, getPreferenceValues } from "@raycast/api";
      interface Prefs { greeting: string; }
      export default function Command() {
        const prefs = getPreferenceValues<Prefs>();
        console.log("debug log must go to stderr, not stdout");
        return (
          <List searchBarPlaceholder="Greetings">
            <List.Item id="g1" title={prefs.greeting + ", AeroCast!"} subtitle="Running on Node" />
          </List>
        );
      }
    `;
    const { code, received, stderr } = await runLoaderSubprocess(
      process.execPath,
      ["--no-warnings"],
      dir,
      tsx
    );
    assert.equal(code, 0, `stderr was: ${stderr}`);
    const render = received.find((m) => m.method === "render_tree");
    assert.ok(render, `expected render_tree, got: ${JSON.stringify(received)}`);
    assert.equal(render.view.kind, "list");
    assert.equal(render.view.sections[0].items[0].title, "Ahoy, AeroCast!");
    assert.match(stderr, /debug log must go to stderr/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("loader.mjs executes a real .tsx Raycast extension end-to-end under Bun (if installed)", async (t) => {
  const bunCheck = spawn("bun", ["--version"]);
  const hasBun = await new Promise((r) => bunCheck.on("exit", (c) => r(c === 0)));
  if (!hasBun) {
    t.skip("bun not installed");
    return;
  }

  const dir = mkdtempSync(join(tmpdir(), "aerocast-bun-ext-"));
  try {
    const tsx = `
      import { List, getPreferenceValues } from "@raycast/api";
      interface Prefs { greeting: string; }
      export default function Command() {
        const prefs = getPreferenceValues<Prefs>();
        return (
          <List searchBarPlaceholder="Bun Greetings">
            <List.Item id="g1" title={prefs.greeting + ", Bun!"} />
          </List>
        );
      }
    `;
    const { code, received, stderr } = await runLoaderSubprocess(
      "bun",
      ["--no-install"],
      dir,
      tsx
    );
    assert.equal(code, 0, `stderr was: ${stderr}`);
    const render = received.find((m) => m.method === "render_tree");
    assert.ok(render, `expected render_tree, got: ${JSON.stringify(received)}`);
    assert.equal(render.view.sections[0].items[0].title, "Ahoy, Bun!");
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
