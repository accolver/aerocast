// Out-of-process AeroCast extension host loader.
// Runs under either Bun (native TS/JSX via Bun.plugin) or Node.js v20+ (via module.register).
// Speaks `aerocast-plugin-v1` newline-delimited JSON-RPC over stdin/stdout.

import { existsSync, readFileSync, realpathSync, statSync } from "node:fs";
import { resolve as resolvePath, sep } from "node:path";
import { pathToFileURL } from "node:url";
import { createInterface } from "node:readline";
import * as nodeModule from "node:module";

// Preserve raw stdout strictly for JSON-RPC frames and redirect console.* to stderr
// so user extensions calling console.log(...) never corrupt the wire protocol.
const rawStdoutWrite = process.stdout.write.bind(process.stdout);
const writeStderr = (...args) => {
  try {
    process.stderr.write(
      args
        .map((a) => (typeof a === "string" ? a : JSON.stringify(a)))
        .join(" ") + "\n"
    );
  } catch {
    // ignore stderr formatting failures
  }
};
console.log = writeStderr;
console.info = writeStderr;
console.warn = writeStderr;
console.debug = writeStderr;

function emitRpc(msg) {
  rawStdoutWrite(JSON.stringify(msg) + "\n");
}

import * as shim from "./shim.mjs";

// Register module interception before any extension code is imported.
if (typeof globalThis.Bun !== "undefined" && typeof globalThis.Bun.plugin === "function") {
  const shimExports = { ...shim, default: shim.default ?? shim };
  globalThis.Bun.plugin({
    name: "aerocast-raycast-shim",
    setup(build) {
      for (const spec of [
        "react",
        "react/jsx-runtime",
        "react/jsx-dev-runtime",
        "@raycast/api",
        "@aerocast/api",
      ]) {
        build.module(spec, () => ({
          exports: shimExports,
          loader: "object",
        }));
      }
    },
  });
} else if (typeof nodeModule.register === "function") {
  nodeModule.register(new URL("./jsx.mjs", import.meta.url));
}

const runtime = shim.__aerocast_runtime;
runtime.setEmitter(emitRpc);

const extRoot = process.env.AEROCAST_EXT_ROOT
  ? realpathSync(process.env.AEROCAST_EXT_ROOT)
  : process.cwd();

let commandEntrypoints = {};
try {
  if (process.env.AEROCAST_COMMAND_ENTRYPOINTS) {
    commandEntrypoints = JSON.parse(process.env.AEROCAST_COMMAND_ENTRYPOINTS);
  }
} catch {
  commandEntrypoints = {};
}

let commandModes = {};
try {
  if (process.env.AEROCAST_COMMAND_MODES) {
    commandModes = JSON.parse(process.env.AEROCAST_COMMAND_MODES);
  }
} catch {
  commandModes = {};
}

function isInsideRoot(candidatePath) {
  try {
    const resolved = realpathSync(candidatePath);
    return resolved === extRoot || resolved.startsWith(extRoot + sep);
  } catch {
    return false;
  }
}

// The wire protocol carries string overrides. Use the manifest to distinguish
// checkboxes from literal text such as "false", including command-only defaults.
const manifestPath = resolvePath(extRoot, "package.json");
const manifest = isInsideRoot(manifestPath) && statSync(manifestPath).isFile()
  ? JSON.parse(readFileSync(manifestPath, "utf8")) : {};

function commandPreferences(commandId, overrides) {
  const command = manifest.commands?.find?.(cmd => cmd.name === commandId);
  const values = { ...overrides };
  for (const specs of [manifest.preferences, command?.preferences]) {
    if (!Array.isArray(specs)) continue;
    for (const { name, type, default: fallback } of specs) {
      const value = Object.hasOwn(overrides, name) ? overrides[name] : fallback;
      if (value !== undefined) values[name] = type === "checkbox" ? String(value) === "true" : value;
    }
  }
  return values;
}

let preferences = {};

function resolveCommandEntry(commandId) {
  if (!commandId || commandId.includes("/") || commandId.includes("\\") || commandId.includes("..")) {
    throw new Error(`Invalid command id: ${commandId}`);
  }
  const explicit = commandEntrypoints[commandId];
  if (explicit && existsSync(explicit) && statSync(explicit).isFile() && isInsideRoot(explicit)) {
    return realpathSync(explicit);
  }
  const candidates = [
    `src/${commandId}.tsx`,
    `src/${commandId}.ts`,
    `src/${commandId}.jsx`,
    `src/${commandId}.js`,
    `dist/${commandId}.js`,
    `dist/${commandId}.mjs`,
  ];
  for (const rel of candidates) {
    const full = resolvePath(extRoot, rel);
    if (existsSync(full) && statSync(full).isFile() && isInsideRoot(full)) {
      return realpathSync(full);
    }
  }
  throw new Error(`Entrypoint not found for command '${commandId}'`);
}

async function handleRpcMessage(msg) {
  if (!msg || typeof msg !== "object" || typeof msg.method !== "string") {
    return;
  }

  try {
    switch (msg.method) {
      case "init": {
        preferences = msg.preferences || {};
        runtime.init({
          pluginId: msg.plugin_id,
          preferences,
          capabilities: msg.capabilities || [],
          supportPath: msg.support_path || process.env.AEROCAST_SUPPORT_PATH || "",
          assetsPath: msg.assets_path || process.env.AEROCAST_ASSETS_PATH || "",
          appearance: msg.appearance || process.env.AEROCAST_APPEARANCE || "dark",
        });
        break;
      }

      case "invoke_command": {
        const entryPath = resolveCommandEntry(msg.command_id);
        const mode = commandModes[msg.command_id] || "view";
        runtime.configureCommand({
          preferences: commandPreferences(msg.command_id, preferences),
          sessionId: msg.session_id,
          commandId: msg.command_id,
          commandMode: mode,
          launchContext: msg.launch_context ?? null,
        });

        const modUrl = pathToFileURL(entryPath).href;
        const mod = await import(modUrl);
        const entryFn = mod.default;
        if (typeof entryFn !== "function") {
          throw new Error(`Command '${msg.command_id}' has no default function export`);
        }

        const launchProps = {
          arguments: msg.arguments || {},
          fallbackText: msg.fallback_text ?? undefined,
          launchType: shim.LaunchType.UserInitiated,
          launchContext: msg.launch_context ?? undefined,
        };

        if (mode === "no-view") {
          await entryFn(launchProps);
          emitRpc({ method: "command_complete" });
        } else {
          await runtime.mountCommand(msg.session_id, entryFn, launchProps);
        }
        break;
      }

      case "query_changed": {
        runtime.handleQueryChanged(msg.session_id, msg.frame_id, msg.query ?? "");
        break;
      }

      case "filter_changed": {
        runtime.handleFilterChanged(msg.session_id, msg.frame_id, msg.filter_id ?? "");
        break;
      }

      case "execute_action": {
        await runtime.handleExecuteAction(
          msg.session_id,
          msg.frame_id,
          msg.target_item_id ?? null,
          msg.action_id
        );
        break;
      }

      case "submit_form": {
        await runtime.handleSubmitForm(
          msg.session_id,
          msg.frame_id,
          msg.values || {}
        );
        break;
      }

      case "pop_view": {
        runtime.handlePopView(msg.session_id, msg.frame_id);
        break;
      }

      case "ui_intent": {
        runtime.handleUiIntent(msg.intent);
        break;
      }

      case "host_response": {
        runtime.handleHostResponse(
          msg.request_id,
          Boolean(msg.ok),
          msg.result,
          msg.error
        );
        break;
      }

      case "index_refresh": {
        break;
      }

      case "shutdown": {
        runtime.unmountAll();
        process.exit(0);
      }

      default:
        break;
    }
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    emitRpc({ method: "error", message });
  }
}

const rl = createInterface({
  input: process.stdin,
  crlfDelay: Infinity,
});

let pending = Promise.resolve();
rl.on("line", (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  let parsed;
  try {
    parsed = JSON.parse(trimmed);
  } catch (err) {
    emitRpc({
      method: "error",
      message: `Invalid JSON-RPC from host: ${err instanceof Error ? err.message : String(err)}`,
    });
    return;
  }
  // Commands and UI events share one runtime. Responses must bypass that
  // queue because the currently executing command may be awaiting one.
  if (parsed?.method === "host_response" || parsed?.method === "shutdown") {
    void handleRpcMessage(parsed);
  } else {
    pending = pending.then(() => handleRpcMessage(parsed));
  }
});

rl.on("close", () => {
  runtime.unmountAll();
  process.exit(0);
});

process.on("uncaughtException", (err) => {
  emitRpc({
    method: "error",
    message: err instanceof Error ? err.message : String(err),
  });
});

process.on("unhandledRejection", (reason) => {
  emitRpc({
    method: "error",
    message: reason instanceof Error ? reason.message : String(reason),
  });
});
