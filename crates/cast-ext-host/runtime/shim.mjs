// Lightweight React Hooks + Virtual Tree Reconciler + Complete @raycast/api & @aerocast/api Shim
// Emits `cast_protocol::PluginRpcToHost` JSON-RPC frames verbatim.

import {
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve as resolvePath, sep } from "node:path";

// ============================================================================
// 1. React Primitives & Hooks
// ============================================================================

const ELEMENT_TYPE = Symbol.for("aerocast.react.element");
export const Fragment = Symbol.for("react.fragment");
const CONTEXT_PROVIDER = Symbol.for("aerocast.react.provider");
const MEMO_TYPE = Symbol.for("aerocast.react.memo");
const FORWARD_REF_TYPE = Symbol.for("aerocast.react.forward_ref");

export function createElement(type, rawProps, ...children) {
  const props = rawProps ? { ...rawProps } : {};
  const key = props.key !== undefined ? props.key : null;
  if ("key" in props) delete props.key;

  if (children.length === 1) {
    props.children = children[0];
  } else if (children.length > 1) {
    props.children = children;
  }

  return {
    $$typeof: ELEMENT_TYPE,
    type,
    key,
    props,
  };
}

export function jsx(type, rawProps, key) {
  const props = rawProps ? { ...rawProps } : {};
  const resolvedKey = key !== undefined ? key : props.key !== undefined ? props.key : null;
  if ("key" in props) delete props.key;
  return {
    $$typeof: ELEMENT_TYPE,
    type,
    key: resolvedKey,
    props,
  };
}

export const jsxs = jsx;
export const jsxDEV = jsx;

export function isValidElement(obj) {
  return Boolean(obj && typeof obj === "object" && obj.$$typeof === ELEMENT_TYPE);
}

export function cloneElement(element, extraProps, ...children) {
  if (!isValidElement(element)) return element;
  const props = { ...element.props, ...(extraProps || {}) };
  if (children.length === 1) {
    props.children = children[0];
  } else if (children.length > 1) {
    props.children = children;
  }
  const key =
    extraProps && extraProps.key !== undefined ? extraProps.key : element.key;
  if ("key" in props) delete props.key;
  return {
    $$typeof: ELEMENT_TYPE,
    type: element.type,
    key,
    props,
  };
}

function flattenChildren(input, out = []) {
  if (input === null || input === undefined || typeof input === "boolean") {
    return out;
  }
  if (Array.isArray(input)) {
    for (const child of input) {
      flattenChildren(child, out);
    }
    return out;
  }
  out.push(input);
  return out;
}

export const Children = {
  toArray(children) {
    return flattenChildren(children, []);
  },
  map(children, fn) {
    return flattenChildren(children, []).map(fn);
  },
  forEach(children, fn) {
    flattenChildren(children, []).forEach(fn);
  },
  count(children) {
    return flattenChildren(children, []).length;
  },
  only(children) {
    const arr = flattenChildren(children, []);
    if (arr.length !== 1) throw new Error("React.Children.only expected a single child");
    return arr[0];
  },
};

export function createContext(defaultValue) {
  const ctx = {
    _defaultValue: defaultValue,
    _stack: [],
    Provider: null,
    Consumer: null,
  };
  ctx.Provider = function ContextProvider(props) {
    return props.children ?? null;
  };
  ctx.Provider.$$typeof = CONTEXT_PROVIDER;
  ctx.Provider._context = ctx;
  ctx.Consumer = function ContextConsumer(props) {
    const val = useContext(ctx);
    return typeof props.children === "function" ? props.children(val) : null;
  };
  return ctx;
}

export function memo(component, compare) {
  return {
    $$typeof: MEMO_TYPE,
    type: component,
    compare: compare || null,
  };
}

export function forwardRef(render) {
  return {
    $$typeof: FORWARD_REF_TYPE,
    render,
  };
}

export function Suspense(props) {
  return props.children ?? null;
}

export function StrictMode(props) {
  return props.children ?? null;
}

export class Component {
  constructor(props) {
    this.props = props || {};
    this.state = {};
  }
  setState(partial) {
    const next =
      typeof partial === "function" ? partial(this.state, this.props) : partial;
    this.state = { ...this.state, ...next };
    scheduleActiveRender();
  }
  render() {
    return null;
  }
}

// Active hook render cursor
let activeHookCursor = null;

function getNextHookSlot(initFn) {
  if (!activeHookCursor) {
    throw new Error("Hooks can only be called inside a component render");
  }
  const { record, view } = activeHookCursor;
  const idx = activeHookCursor.index++;
  if (idx >= record.hooks.length) {
    record.hooks.push(initFn(view));
  }
  return { slot: record.hooks[idx], view };
}

function depsChanged(prev, next) {
  if (!prev || !next) return true;
  if (prev.length !== next.length) return true;
  for (let i = 0; i < prev.length; i++) {
    if (!Object.is(prev[i], next[i])) return true;
  }
  return false;
}

export function useState(initialState) {
  const { slot } = getNextHookSlot((view) => {
    const initial =
      typeof initialState === "function" ? initialState() : initialState;
    const stateObj = { value: initial, setter: null };
    stateObj.setter = (action) => {
      const next =
        typeof action === "function" ? action(stateObj.value) : action;
      if (!Object.is(next, stateObj.value)) {
        stateObj.value = next;
        scheduleViewRender(view);
      }
    };
    return stateObj;
  });
  return [slot.value, slot.setter];
}

export function useReducer(reducer, initialArg, init) {
  const { slot } = getNextHookSlot((view) => {
    const initial =
      typeof init === "function" ? init(initialArg) : initialArg;
    const stateObj = { value: initial, reducer, dispatch: null };
    stateObj.dispatch = (action) => {
      const next = stateObj.reducer(stateObj.value, action);
      if (!Object.is(next, stateObj.value)) {
        stateObj.value = next;
        scheduleViewRender(view);
      }
    };
    return stateObj;
  });
  slot.reducer = reducer;
  return [slot.value, slot.dispatch];
}

export function useRef(initialValue) {
  const { slot } = getNextHookSlot(() => ({ current: initialValue }));
  return slot;
}

export function useMemo(factory, deps) {
  const { slot } = getNextHookSlot(() => ({
    initialized: false,
    deps: undefined,
    value: undefined,
  }));
  if (!slot.initialized || depsChanged(slot.deps, deps)) {
    slot.value = factory();
    slot.deps = deps;
    slot.initialized = true;
  }
  return slot.value;
}

export function useCallback(callback, deps) {
  return useMemo(() => callback, deps);
}

export function useEffect(effect, deps) {
  const { slot, view } = getNextHookSlot(() => ({
    initialized: false,
    deps: undefined,
    cleanup: null,
  }));
  if (!slot.initialized || depsChanged(slot.deps, deps)) {
    slot.deps = deps;
    slot.initialized = true;
    view.pendingEffects.push({ slot, effect });
  }
}

export const useLayoutEffect = useEffect;

export function useContext(context) {
  if (!context || !Array.isArray(context._stack)) return undefined;
  return context._stack.length > 0
    ? context._stack[context._stack.length - 1]
    : context._defaultValue;
}

// ============================================================================
// 2. Host RPC Transport & Runtime State
// ============================================================================

let rpcEmitter = () => {};
let nextRequestId = 1;
const pendingHostRequests = new Map();

let currentPluginId = "ext.unknown";
let currentCommandId = "index";
let currentSessionId = 1;
let currentPreferences = {};
let currentCapabilities = new Set();

export const LaunchType = Object.freeze({
  UserInitiated: "userInitiated",
  Background: "background",
});

export const PopToRootType = Object.freeze({
  Default: "default",
  Immediate: "immediate",
  Suspended: "suspended",
});

export const environment = {
  extensionName: "unknown",
  commandName: "index",
  commandMode: "view",
  supportPath: "",
  assetsPath: "",
  isDevelopment: false,
  appearance: "dark",
  launchType: LaunchType.UserInitiated,
  launchContext: undefined,
  raycastVersion: "1.80.0",
  textSize: "medium",
  canAccess(feature) {
    if (typeof feature === "string") return currentCapabilities.has(feature.toLowerCase());
    if (feature === Clipboard.read || feature === Clipboard.readText || feature === getSelectedText) {
      return currentCapabilities.has("clipboard_read");
    }
    if (feature === Clipboard.copy || feature === Clipboard.clear) return currentCapabilities.has("clipboard_write");
    if (feature === Clipboard.paste) return currentCapabilities.has("clipboard_paste");
    if (feature === Clipboard) return ["clipboard_read", "clipboard_write", "clipboard_paste"].some(c => currentCapabilities.has(c));
    if (feature === getSelectedFinderItems) return currentCapabilities.has("filesystem_read");
    if (feature === OAuth || feature === OAuth.PKCEClient) return currentCapabilities.has("oauth");
    if (feature === launchCommand) return currentCapabilities.has("cross_plugin");
    return feature === LocalStorage || feature === getPreferenceValues;
  },
};

function sendToHost(msg) {
  rpcEmitter(msg);
}

function hostRequest(op, params = {}) {
  const requestId = nextRequestId++;
  return new Promise((resolve, reject) => {
    pendingHostRequests.set(requestId, { resolve, reject });
    sendToHost({
      method: "host_request",
      request_id: requestId,
      op,
      params,
    });
  });
}

// ============================================================================
// 3. @raycast/api Constants (Color, Icon, Image, Keyboard, Alert, Toast)
// ============================================================================

export const Color = Object.freeze({
  Blue: "#0A84FF",
  Green: "#30D158",
  Magenta: "#FF375F",
  Orange: "#FF9F0A",
  Purple: "#BF5AF2",
  Red: "#FF453A",
  Yellow: "#FFD60A",
  PrimaryText: "#FFFFFF",
  SecondaryText: "#8E8E93",
});

export const Icon = Object.freeze({
  AddPerson: "person.badge.plus",
  Airplane: "airplane",
  Alarm: "alarm",
  AppWindow: "macwindow",
  AppWindowGrid2x2: "square.grid.2x2",
  AppWindowGrid3x3: "square.grid.3x3",
  AppWindowList: "list.bullet.rectangle",
  ArrowClockwise: "arrow.clockwise",
  ArrowCounterClockwise: "arrow.counterclockwise",
  ArrowDown: "arrow.down",
  ArrowLeft: "arrow.left",
  ArrowNe: "arrow.up.right",
  ArrowRight: "arrow.right",
  ArrowUp: "arrow.up",
  AtSymbol: "at",
  BandAid: "bandage",
  BankNote: "banknote",
  BarChart: "chart.bar",
  Battery: "battery.100",
  Bell: "bell",
  BellDisabled: "bell.slash",
  Binoculars: "binoculars",
  Bird: "bird",
  BlankDocument: "doc",
  Bolt: "bolt",
  Book: "book",
  Bookmark: "bookmark",
  Box: "shippingbox",
  Brush: "paintbrush",
  Bubble: "bubble.left",
  Bug: "ladybug",
  Building: "building.2",
  BulletPoints: "list.bullet",
  Calculator: "plus.forwardslash.minus",
  Calendar: "calendar",
  Camera: "camera",
  Car: "car",
  Cart: "cart",
  Check: "checkmark",
  CheckCircle: "checkmark.circle",
  Checkmark: "checkmark",
  ChevronDown: "chevron.down",
  ChevronLeft: "chevron.left",
  ChevronRight: "chevron.right",
  ChevronUp: "chevron.up",
  Circle: "circle",
  CircleProgress: "circle.dashed",
  Clipboard: "doc.on.clipboard",
  Clock: "clock",
  Cloud: "cloud",
  Code: "chevron.left.forwardslash.chevron.right",
  CodeBlock: "curlybraces",
  Cog: "gearshape",
  Coins: "centsign.circle",
  Compass: "safari",
  ComputerChip: "cpu",
  CopyClipboard: "doc.on.doc",
  CreditCard: "creditcard",
  Crown: "crown",
  Desktop: "desktopcomputer",
  Document: "doc.text",
  Dot: "circle.fill",
  Download: "arrow.down.circle",
  EditShape: "pencil",
  Eject: "eject",
  Ellipsis: "ellipsis",
  Envelope: "envelope",
  Eraser: "eraser",
  ExclamationMark: "exclamationmark.triangle",
  Eye: "eye",
  EyeDisabled: "eye.slash",
  Filter: "line.3.horizontal.decrease.circle",
  Finder: "folder",
  Fingerprint: "touchid",
  Flag: "flag",
  Folder: "folder",
  Forward: "forward",
  GameController: "gamecontroller",
  Gauge: "gauge",
  Gear: "gear",
  Geopin: "mappin",
  Gift: "gift",
  Globe: "globe",
  Hammer: "hammer",
  HardDrive: "internaldrive",
  Hashtag: "number",
  Headphones: "headphones",
  Heart: "heart",
  HeartDisabled: "heart.slash",
  Highlight: "highlighter",
  House: "house",
  Image: "photo",
  Important: "exclamationmark.circle",
  Info: "info.circle",
  Key: "key",
  Keyboard: "keyboard",
  Layers: "square.3.layers.3d",
  Leaf: "leaf",
  LightBulb: "lightbulb",
  Link: "link",
  List: "list.bullet",
  Livestream: "dot.radiowaves.left.and.right",
  Lock: "lock",
  LockDisabled: "lock.slash",
  LockUnlocked: "lock.open",
  Logout: "rectangle.portrait.and.arrow.right",
  Loom: "video",
  Lowercase: "textformat.abc",
  MagnifyingGlass: "magnifyingglass",
  Mail: "envelope",
  Map: "map",
  Megaphone: "megaphone",
  MemoryChip: "memorychip",
  Message: "message",
  Microphone: "mic",
  Minus: "minus",
  MinusCircle: "minus.circle",
  Mobile: "iphone",
  Monitor: "display",
  Moon: "moon",
  Music: "music.note",
  Network: "network",
  NewDocument: "doc.badge.plus",
  NewFolder: "folder.badge.plus",
  Paperclip: "paperclip",
  Paragraph: "paragraphsign",
  Patch: "bandage",
  Pause: "pause",
  Pencil: "pencil",
  Person: "person",
  PersonCircle: "person.circle",
  PersonLines: "person.text.rectangle",
  Phone: "phone",
  PieChart: "chart.pie",
  Pin: "pin",
  PinDisabled: "pin.slash",
  Play: "play",
  Plug: "powerplug",
  Plus: "plus",
  PlusCircle: "plus.circle",
  PlusSquare: "plus.square",
  Power: "power",
  Print: "printer",
  QuestionMark: "questionmark",
  QuestionMarkCircle: "questionmark.circle",
  QuotationMarks: "quote.bubble",
  Raindrop: "drop",
  RaycastLogoNeg: "sparkles",
  RaycastLogoPos: "sparkles",
  Receipt: "doc.plaintext",
  Redo: "arrow.uturn.forward",
  Repeat: "repeat",
  Reply: "arrowshape.turn.up.left",
  Rewind: "backward",
  Rocket: "rocket",
  Ruler: "ruler",
  SaveDocument: "square.and.arrow.down",
  Shield: "shield",
  Shuffle: "shuffle",
  Sidebar: "sidebar.left",
  Signal1: "wifi",
  Signal2: "wifi",
  Signal3: "wifi",
  Snippets: "text.badge.plus",
  Snowflake: "snowflake",
  Speaker: "speaker.wave.2",
  SpeakerOff: "speaker.slash",
  SpeechBubble: "bubble.left",
  Star: "star",
  StarCircle: "star.circle",
  StarDisabled: "star.slash",
  Stars: "sparkles",
  Stop: "stop",
  Stopwatch: "stopwatch",
  Store: "bag",
  Sun: "sun.max",
  Sunrise: "sunrise",
  Swatch: "swatchpalette",
  Switch: "switch.2",
  Syringe: "syringe",
  Tag: "tag",
  Terminal: "terminal",
  Text: "text.alignleft",
  TextCursor: "cursorarrow.ibeam",
  TextDocument: "doc.text",
  TextInput: "textbox",
  ThumbsDown: "hand.thumbsdown",
  ThumbsUp: "hand.thumbsup",
  Ticket: "ticket",
  Torch: "flashlight.on.fill",
  Train: "tram",
  Trash: "trash",
  Tray: "tray",
  Tree: "tree",
  Trophy: "trophy",
  TwoPeople: "person.2",
  Umbrella: "umbrella",
  Undo: "arrow.uturn.backward",
  Upload: "arrow.up.circle",
  Video: "video",
  Wallet: "creditcard",
  Wand: "wand.and.stars",
  Warning: "exclamationmark.triangle",
  Waveform: "waveform",
  Weights: "dumbbell",
  Wifi: "wifi",
  WifiDisabled: "wifi.slash",
  Window: "macwindow",
  WrenchScrewdriver: "wrench.and.screwdriver",
  WristWatch: "applewatch",
  XMarkCircle: "xmark.circle",
  Xmark: "xmark",
});

export const Image = Object.freeze({
  Mask: Object.freeze({
    Circle: "circle",
    RoundedRectangle: "roundedRectangle",
  }),
});

export const Keyboard = Object.freeze({
  Shortcut: Object.freeze({
    Common: Object.freeze({
      Copy: { modifiers: ["cmd", "shift"], key: "c" },
      CopyName: { modifiers: ["cmd", "shift"], key: "." },
      CopyPath: { modifiers: ["cmd", "shift"], key: "," },
      CopyDeeplink: { modifiers: ["cmd", "shift"], key: "d" },
      Edit: { modifiers: ["cmd"], key: "e" },
      Duplicate: { modifiers: ["cmd"], key: "d" },
      New: { modifiers: ["cmd"], key: "n" },
      Open: { modifiers: ["cmd"], key: "o" },
      OpenWith: { modifiers: ["cmd", "shift"], key: "o" },
      Pin: { modifiers: ["cmd", "shift"], key: "p" },
      Refresh: { modifiers: ["cmd"], key: "r" },
      Remove: { modifiers: ["ctrl"], key: "x" },
      RemoveAll: { modifiers: ["ctrl", "shift"], key: "x" },
      MoveUp: { modifiers: ["cmd", "opt"], key: "arrowUp" },
      MoveDown: { modifiers: ["cmd", "opt"], key: "arrowDown" },
      ToggleQuickLook: { modifiers: ["cmd"], key: "y" },
    }),
  }),
});

export const Alert = Object.freeze({
  ActionStyle: Object.freeze({
    Default: "default",
    Destructive: "destructive",
    Cancel: "cancel",
  }),
});

// ============================================================================
// 4. Imperative @raycast/api Implementations
// ============================================================================

export class Toast {
  static Style = Object.freeze({
    Success: "success",
    Failure: "failure",
    Animated: "animated",
  });

  constructor(options = {}) {
    this.style = options.style || Toast.Style.Success;
    this.title = String(options.title ?? "");
    this.message = options.message !== undefined ? String(options.message) : undefined;
    this.primaryAction = options.primaryAction;
    this.secondaryAction = options.secondaryAction;
  }

  async show() {
    sendToHost({
      method: "show_toast",
      style: normalizeToastStyle(this.style),
      title: this.title,
      message: this.message ?? null,
    });
  }

  async hide() {
    // Host auto-dismisses toasts; no-op for compatibility.
  }
}

function normalizeToastStyle(style) {
  switch (String(style || "").toLowerCase()) {
    case "failure":
    case "error":
      return "failure";
    case "animated":
    case "loading":
      return "animated";
    case "warning":
      return "warning";
    case "info":
      return "info";
    case "success":
    default:
      return "success";
  }
}

export async function showToast(styleOrOptions, title, message) {
  let opts;
  if (typeof styleOrOptions === "object" && styleOrOptions !== null) {
    opts = styleOrOptions;
  } else {
    opts = { style: styleOrOptions, title: title ?? "", message };
  }
  const toast = new Toast(opts);
  await toast.show();
  return toast;
}

export async function showHUD(title, options = {}) {
  sendToHost({
    method: "show_hud",
    message: String(title ?? ""),
    icon: null,
  });
  if (options && options.clearRootSearch) {
    sendToHost({
      method: "close_main_window",
      session_id: currentSessionId,
      clear_root_search: true,
    });
  }
}

export async function confirmAlert(options = {}) {
  const res = await hostRequest("system.confirm_alert", {
    title: String(options.title ?? "Confirm"),
    message: options.message !== undefined ? String(options.message) : null,
    primaryAction: options.primaryAction?.title ?? "Confirm",
    dismissAction: options.dismissAction?.title ?? "Cancel",
    destructive: options.primaryAction?.style === Alert.ActionStyle.Destructive,
  });
  const confirmed = Boolean(res && res.confirmed);
  if (confirmed && typeof options.primaryAction?.onAction === "function") {
    await options.primaryAction.onAction();
  } else if (!confirmed && typeof options.dismissAction?.onAction === "function") {
    await options.dismissAction.onAction();
  }
  return confirmed;
}

function extractClipboardText(content) {
  if (typeof content === "string" || typeof content === "number") {
    return String(content);
  }
  if (content && typeof content === "object") {
    if (content.text !== undefined) return String(content.text);
    if (content.html !== undefined) return String(content.html);
    if (content.file !== undefined) return String(content.file);
  }
  return "";
}

export const Clipboard = Object.freeze({
  async copy(content, options = {}) {
    await hostRequest("clipboard.copy", {
      text: extractClipboardText(content),
      concealed: Boolean(options && options.concealed),
    });
  },
  async paste(content) {
    await hostRequest("clipboard.paste", {
      text: extractClipboardText(content),
    });
  },
  async read(_options = {}) {
    const res = await hostRequest("clipboard.read", {});
    return {
      text: res?.text ?? "",
      file: res?.file ?? undefined,
    };
  },
  async readText(_options = {}) {
    const res = await hostRequest("clipboard.read_text", {});
    return res?.text ?? undefined;
  },
  async clear() {
    await hostRequest("clipboard.clear", {});
  },
});

export const LocalStorage = Object.freeze({
  async getItem(key) {
    const res = await hostRequest("storage.get", { key: String(key) });
    if (!res || res.value === null || res.value === undefined) return undefined;
    try {
      const parsed = JSON.parse(res.value);
      if (parsed && typeof parsed === "object" && "__aerocast_ls_v1" in parsed) {
        return parsed.v;
      }
    } catch {
      // raw string value
    }
    return res.value;
  },
  async setItem(key, value) {
    const encoded =
      typeof value === "string"
        ? value
        : JSON.stringify({ __aerocast_ls_v1: true, v: value });
    await hostRequest("storage.set", {
      key: String(key),
      value: encoded,
      is_secret: false,
    });
  },
  async removeItem(key) {
    await hostRequest("storage.remove", { key: String(key) });
  },
  async allItems() {
    const res = await hostRequest("storage.all", {});
    const raw = (res && res.items) || {};
    const out = {};
    for (const [k, v] of Object.entries(raw)) {
      if (k.startsWith("__oauth__:")) continue;
      try {
        const parsed = JSON.parse(v);
        if (parsed && typeof parsed === "object" && "__aerocast_ls_v1" in parsed) {
          out[k] = parsed.v;
          continue;
        }
      } catch {
        // raw string
      }
      out[k] = v;
    }
    return out;
  },
  async clear() {
    await hostRequest("storage.clear", {});
  },
});

// Bounded synchronous Cache persisted in extension's isolated supportPath
export class Cache {
  static DEFAULT_CAPACITY = 10 * 1024 * 1024; // 10 MiB

  constructor(options = {}) {
    const rawNamespace = String(options.namespace || "default");
    const safeNamespace = rawNamespace.replace(/[^A-Za-z0-9._-]/g, "_").slice(0, 64) || "default";
    this.namespace = safeNamespace;
    this.capacity =
      typeof options.capacity === "number" && options.capacity > 0
        ? Math.min(options.capacity, 50 * 1024 * 1024)
        : Cache.DEFAULT_CAPACITY;
    this._subscribers = new Set();
    this._entries = new Map(); // key -> { value, size, ts }
    this._totalBytes = 0;
    this._filePath = this._resolveFilePath(safeNamespace);
    this._load();
  }

  get storageDirectory() {
    return this._filePath ? dirname(this._filePath) : "";
  }

  get isEmpty() {
    return this._entries.size === 0;
  }

  _resolveFilePath(safeNamespace) {
    const base = environment.supportPath;
    if (!base) return null;
    const cacheDir = resolvePath(base, "cache");
    const baseResolved = resolvePath(base);
    if (cacheDir !== baseResolved && !cacheDir.startsWith(baseResolved + sep)) {
      return null;
    }
    const target = resolvePath(cacheDir, `${safeNamespace}.json`);
    if (!target.startsWith(cacheDir + sep)) {
      return null;
    }
    return target;
  }

  _load() {
    if (!this._filePath || !existsSync(this._filePath)) return;
    try {
      const raw = readFileSync(this._filePath, "utf8");
      const parsed = JSON.parse(raw);
      if (parsed && typeof parsed === "object" && Array.isArray(parsed.entries)) {
        for (const [k, v] of parsed.entries) {
          if (typeof k === "string" && typeof v === "string") {
            const size = Buffer.byteLength(k, "utf8") + Buffer.byteLength(v, "utf8");
            this._entries.set(k, { value: v, size, ts: Date.now() });
            this._totalBytes += size;
          }
        }
        this._evictIfNeeded();
      }
    } catch {
      // ignore corrupted cache file
    }
  }

  _persist() {
    if (!this._filePath) return;
    try {
      const dir = dirname(this._filePath);
      mkdirSync(dir, { recursive: true, mode: 0o700 });
      const payload = JSON.stringify({
        v: 1,
        entries: Array.from(this._entries.entries()).map(([k, e]) => [k, e.value]),
      });
      const tmp = `${this._filePath}.tmp.${process.pid}`;
      writeFileSync(tmp, payload, { encoding: "utf8", mode: 0o600 });
      renameSync(tmp, this._filePath);
    } catch {
      // best effort persistence
    }
  }

  _evictIfNeeded() {
    while (this._totalBytes > this.capacity && this._entries.size > 0) {
      const oldestKey = this._entries.keys().next().value;
      const oldest = this._entries.get(oldestKey);
      this._entries.delete(oldestKey);
      if (oldest) this._totalBytes -= oldest.size;
    }
  }

  _notify(key, data) {
    for (const sub of this._subscribers) {
      try {
        sub(key, data);
      } catch {
        // isolate subscriber errors
      }
    }
  }

  get(key) {
    const k = String(key);
    const entry = this._entries.get(k);
    if (!entry) return undefined;
    // Touch LRU order
    this._entries.delete(k);
    entry.ts = Date.now();
    this._entries.set(k, entry);
    return entry.value;
  }

  has(key) {
    return this._entries.has(String(key));
  }

  set(key, data) {
    const k = String(key);
    const val = String(data);
    const size = Buffer.byteLength(k, "utf8") + Buffer.byteLength(val, "utf8");
    const existing = this._entries.get(k);
    if (existing) {
      this._totalBytes -= existing.size;
      this._entries.delete(k);
    }
    this._entries.set(k, { value: val, size, ts: Date.now() });
    this._totalBytes += size;
    this._evictIfNeeded();
    this._persist();
    this._notify(k, val);
  }

  remove(key) {
    const k = String(key);
    const existing = this._entries.get(k);
    if (!existing) return false;
    this._entries.delete(k);
    this._totalBytes -= existing.size;
    this._persist();
    this._notify(k, undefined);
    return true;
  }

  clear(options = {}) {
    this._entries.clear();
    this._totalBytes = 0;
    this._persist();
    if (!options || options.notifySubscribers !== false) {
      this._notify(undefined, undefined);
    }
  }

  subscribe(subscriber) {
    if (typeof subscriber !== "function") return () => {};
    this._subscribers.add(subscriber);
    return () => {
      this._subscribers.delete(subscriber);
    };
  }
}

export async function open(target, application) {
  // The daemon resolves a name or ID against installed apps. Never pass an
  // application object's executable path, or silently drop a bad selection.
  const appName = application && typeof application === "object"
    ? application.bundleId || application.name
    : application;
  if (application != null && (typeof appName !== "string" || !appName.trim())) {
    throw new TypeError("Expected an application name or bundle ID");
  }
  await hostRequest("system.open", {
    target: String(target),
    application: appName ?? null,
  });
}

export async function showInFinder(path) {
  await hostRequest("system.show_in_finder", { path: String(path) });
}

export async function trash(pathOrPaths) {
  const paths = Array.isArray(pathOrPaths)
    ? pathOrPaths.map(String)
    : [String(pathOrPaths)];
  await hostRequest("system.trash", { paths });
}

export function getPreferenceValues() {
  return { ...currentPreferences };
}

export async function openExtensionPreferences() {
  await hostRequest("system.open_preferences", { scope: "extension" });
}

export async function openCommandPreferences() {
  await hostRequest("system.open_preferences", { scope: "command" });
}

export async function popToRoot(options = {}) {
  unmountAllViews();
  sendToHost({
    method: "pop_to_root",
    session_id: currentSessionId,
    clear_search_bar: Boolean(options && options.clearSearchBar),
  });
}

export async function closeMainWindow(options = {}) {
  sendToHost({
    method: "close_main_window",
    session_id: currentSessionId,
    clear_root_search: Boolean(options && options.clearRootSearch),
  });
  if (options && options.popToRootType === PopToRootType.Immediate) {
    unmountAllViews();
  }
}

export async function launchCommand(options = {}) {
  await hostRequest("system.launch_command", {
    name: String(options.name ?? ""),
    ownerOrAuthorName: options.ownerOrAuthorName ?? null,
    extensionName: options.extensionName ?? null,
    type: options.type ?? LaunchType.UserInitiated,
    arguments: options.arguments || {},
    context: options.context ?? null,
    fallbackText: options.fallbackText ?? null,
  });
}

export async function getSelectedText() {
  const res = await hostRequest("system.selected_text", {});
  return String(res?.text ?? "");
}

export async function getSelectedFinderItems() {
  const res = await hostRequest("system.selected_finder_items", {});
  return Array.isArray(res?.items) ? res.items : [];
}

export async function getFrontmostApplication() {
  const res = await hostRequest("system.frontmost_app", {});
  if (!res || !res.name) {
    throw new Error("No frontmost application available");
  }
  return res;
}

export async function getApplications(path) {
  const res = await hostRequest("system.applications", { path: path ?? null });
  return Array.isArray(res?.applications) ? res.applications : [];
}

export async function getDefaultApplication(path) {
  const res = await hostRequest("system.default_application", {
    path: String(path),
  });
  if (!res || !res.application) {
    throw new Error(`No default application found for ${path}`);
  }
  return res.application;
}

export function captureException(err) {
  const message = err instanceof Error ? err.message : String(err);
  sendToHost({ method: "error", message });
}

// ============================================================================
// 5. OAuth PKCE Client (delegates loopback & encrypted token store to Rust host)
// ============================================================================

const OAuthRedirectMethod = Object.freeze({
  Web: "web",
  App: "app",
  AppURI: "appURI",
});

class OAuthPKCEClient {
  constructor(options = {}) {
    this.redirectMethod = options.redirectMethod || OAuthRedirectMethod.Web;
    this.providerName = String(options.providerName || "OAuth");
    this.providerIcon = options.providerIcon;
    this.providerId = String(options.providerId || this.providerName.toLowerCase().replace(/[^a-z0-9_-]/g, "_"));
    this.description = options.description || "";
  }

  async authorizationRequest(options = {}) {
    const pkce = await hostRequest("oauth.pkce_create", {});
    const codeVerifier = String(pkce.codeVerifier);
    const codeChallenge = String(pkce.codeChallenge);
    const state = String(pkce.state);
    const redirectURI = pkce.redirectUri || pkce.redirectURI || "aerocast://oauth/callback";

    const req = {
      endpoint: String(options.endpoint || ""),
      clientId: String(options.clientId || ""),
      scope: String(options.scope || ""),
      extraParameters: options.extraParameters || {},
      codeVerifier,
      codeChallenge,
      state,
      redirectURI,
      toURL() {
        const u = new URL(this.endpoint);
        u.searchParams.set("response_type", "code");
        u.searchParams.set("client_id", this.clientId);
        u.searchParams.set("redirect_uri", this.redirectURI);
        if (this.scope) u.searchParams.set("scope", this.scope);
        u.searchParams.set("state", this.state);
        u.searchParams.set("code_challenge", this.codeChallenge);
        u.searchParams.set("code_challenge_method", "S256");
        for (const [k, v] of Object.entries(this.extraParameters || {})) {
          u.searchParams.set(k, String(v));
        }
        return u.toString();
      },
    };
    return req;
  }

  async authorize(request) {
    const url = typeof request === "string" ? request : request.toURL();
    const state = typeof request === "object" && request ? request.state : "";
    const res = await hostRequest("oauth.authorize", {
      url,
      state,
      redirectMethod: this.redirectMethod,
    });
    if (typeof res.redirectUri !== "string" || !res.redirectUri) {
      throw new Error("OAuth host did not return the callback URI");
    }
    if (typeof request === "object") request.redirectURI = res.redirectUri;
    return {
      authorizationCode: String(res.authorizationCode || ""),
      redirectURI: res.redirectUri,
    };
  }

  async setTokens(options = {}) {
    const tokens = {
      accessToken: options.accessToken,
      refreshToken: options.refreshToken,
      idToken: options.idToken,
      scope: options.scope,
      expiresIn: options.expiresIn,
      updatedAt: new Date().toISOString(),
    };
    await hostRequest("oauth.set_tokens", {
      providerId: this.providerId,
      tokens,
    });
  }

  async getTokens() {
    const res = await hostRequest("oauth.get_tokens", {
      providerId: this.providerId,
    });
    if (!res || !res.tokens) return undefined;
    const t = res.tokens;
    const updatedAt = t.updatedAt ? new Date(t.updatedAt) : new Date();
    return {
      ...t,
      updatedAt,
      isExpired() {
        if (!t.expiresIn) return false;
        return Date.now() >= updatedAt.getTime() + Number(t.expiresIn) * 1000;
      },
    };
  }

  async removeTokens() {
    await hostRequest("oauth.remove_tokens", {
      providerId: this.providerId,
    });
  }
}

export const OAuth = Object.freeze({
  RedirectMethod: OAuthRedirectMethod,
  PKCEClient: OAuthPKCEClient,
});

// ============================================================================
// 6. Declarative @raycast/api Components (Intrinsic Markers)
// ============================================================================

function makeIntrinsic(tagName) {
  const fn = function Intrinsic(props) {
    return createElement(tagName, props);
  };
  fn.__aerocastTag = tagName;
  fn.displayName = tagName;
  return fn;
}

// List
export const List = makeIntrinsic("List");
List.Section = makeIntrinsic("List.Section");
List.Item = makeIntrinsic("List.Item");
List.EmptyView = makeIntrinsic("List.EmptyView");
List.Dropdown = makeIntrinsic("List.Dropdown");
List.Dropdown.Item = makeIntrinsic("List.Dropdown.Item");
List.Dropdown.Section = makeIntrinsic("List.Dropdown.Section");
List.Item.Detail = makeIntrinsic("List.Item.Detail");
List.Item.Detail.Metadata = makeIntrinsic("List.Item.Detail.Metadata");
List.Item.Detail.Metadata.Label = makeIntrinsic("Metadata.Label");
List.Item.Detail.Metadata.Link = makeIntrinsic("Metadata.Link");
List.Item.Detail.Metadata.TagList = makeIntrinsic("Metadata.TagList");
List.Item.Detail.Metadata.TagList.Item = makeIntrinsic("Metadata.TagList.Item");
List.Item.Detail.Metadata.Separator = makeIntrinsic("Metadata.Separator");

// Grid
export const Grid = makeIntrinsic("Grid");
Grid.Section = makeIntrinsic("Grid.Section");
Grid.Item = makeIntrinsic("Grid.Item");
Grid.EmptyView = makeIntrinsic("Grid.EmptyView");
Grid.Dropdown = makeIntrinsic("Grid.Dropdown");
Grid.Dropdown.Item = makeIntrinsic("Grid.Dropdown.Item");
Grid.Dropdown.Section = makeIntrinsic("Grid.Dropdown.Section");
Grid.Inset = Object.freeze({
  Small: "small",
  Medium: "medium",
  Large: "large",
});
Grid.Fit = Object.freeze({
  Contain: "contain",
  Fill: "fill",
});
Grid.AspectRatio = Object.freeze({
  "1": "1",
  "3/2": "3/2",
  "2/3": "2/3",
  "4/3": "4/3",
  "3/4": "3/4",
  "16/9": "16/9",
  "9/16": "9/16",
});

// Detail
export const Detail = makeIntrinsic("Detail");
Detail.Metadata = makeIntrinsic("Detail.Metadata");
Detail.Metadata.Label = makeIntrinsic("Metadata.Label");
Detail.Metadata.Link = makeIntrinsic("Metadata.Link");
Detail.Metadata.TagList = makeIntrinsic("Metadata.TagList");
Detail.Metadata.TagList.Item = makeIntrinsic("Metadata.TagList.Item");
Detail.Metadata.Separator = makeIntrinsic("Metadata.Separator");

// Form
export const Form = makeIntrinsic("Form");
Form.TextField = makeIntrinsic("Form.TextField");
Form.PasswordField = makeIntrinsic("Form.PasswordField");
Form.TextArea = makeIntrinsic("Form.TextArea");
Form.Checkbox = makeIntrinsic("Form.Checkbox");
Form.Dropdown = makeIntrinsic("Form.Dropdown");
Form.Dropdown.Item = makeIntrinsic("Form.Dropdown.Item");
Form.Dropdown.Section = makeIntrinsic("Form.Dropdown.Section");
Form.DatePicker = makeIntrinsic("Form.DatePicker");
Form.DatePicker.Type = Object.freeze({ Date: "date", DateTime: "dateTime" });
Form.TagPicker = makeIntrinsic("Form.TagPicker");
Form.TagPicker.Item = makeIntrinsic("Form.TagPicker.Item");
Form.Description = makeIntrinsic("Form.Description");
Form.Separator = makeIntrinsic("Form.Separator");

// ActionPanel & Action
export const ActionPanel = makeIntrinsic("ActionPanel");
ActionPanel.Section = makeIntrinsic("ActionPanel.Section");
ActionPanel.Submenu = makeIntrinsic("ActionPanel.Submenu");

export const Action = makeIntrinsic("Action");
Action.CopyToClipboard = makeIntrinsic("Action.CopyToClipboard");
Action.Paste = makeIntrinsic("Action.Paste");
Action.OpenInBrowser = makeIntrinsic("Action.OpenInBrowser");
Action.Open = makeIntrinsic("Action.Open");
Action.OpenWith = makeIntrinsic("Action.OpenWith");
Action.Push = makeIntrinsic("Action.Push");
Action.SubmitForm = makeIntrinsic("Action.SubmitForm");
Action.ShowInFinder = makeIntrinsic("Action.ShowInFinder");
Action.Trash = makeIntrinsic("Action.Trash");
Action.CreateQuicklink = makeIntrinsic("Action.CreateQuicklink");
Action.Style = Object.freeze({
  Regular: "regular",
  Destructive: "destructive",
});

// MenuBarExtra (graceful unsupported stub)
export function MenuBarExtra() {
  return null;
}
MenuBarExtra.Item = () => null;
MenuBarExtra.Section = () => null;
MenuBarExtra.Submenu = () => null;
MenuBarExtra.Separator = () => null;

// ============================================================================
// 7. Virtual Tree Reconciler & Navigation Stack
// ============================================================================

let nextFrameId = 1;
const viewStack = [];

function createViewInstance(element) {
  return {
    frameId: nextFrameId++,
    viewGen: 0,
    rootElement: element,
    hookRecords: new Map(), // componentPath -> { hooks: [] }
    pendingEffects: [],
    dirty: false,
    renderScheduled: false,
    query: "",
    selectedFilter: null,
    selectedIndex: 0,
    formValues: {},
    formFieldKinds: {}, // fieldId -> kind string
    formSubmitHandlers: [],
    actionMap: new Map(), // actionId -> async () => void
    onSearchTextChange: null,
    onDropdownChange: null,
    onSelectionChange: null,
    itemIds: [],
    itemDetails: new Map(), // itemId -> DetailPane
  };
}

function activeView() {
  return viewStack.length > 0 ? viewStack[viewStack.length - 1] : null;
}

function unmountView(view) {
  for (const record of view.hookRecords.values()) {
    for (const hook of record.hooks) {
      if (hook && typeof hook.cleanup === "function") {
        try {
          hook.cleanup();
        } catch {
          // ignore cleanup errors on unmount
        }
        hook.cleanup = null;
      }
    }
  }
  view.hookRecords.clear();
  view.actionMap.clear();
  view.formSubmitHandlers = [];
}

function unmountAllViews() {
  while (viewStack.length > 0) {
    unmountView(viewStack.pop());
  }
}

function scheduleActiveRender() {
  const v = activeView();
  if (v) scheduleViewRender(v);
}

function scheduleViewRender(view) {
  if (!viewStack.includes(view)) return;
  view.dirty = true;
  if (view.renderScheduled) return;
  view.renderScheduled = true;
  queueMicrotask(() => {
    view.renderScheduled = false;
    if (!view.dirty || !viewStack.includes(view)) return;
    view.dirty = false;
    if (view === activeView()) {
      renderAndEmitView(view, "render_tree");
    }
  });
}

export function useNavigation() {
  return {
    push(element) {
      const nextView = createViewInstance(element);
      viewStack.push(nextView);
      renderAndEmitView(nextView, "push_view");
    },
    pop() {
      if (viewStack.length > 1) {
        const popped = viewStack.pop();
        unmountView(popped);
        sendToHost({
          method: "pop_view",
          session_id: currentSessionId,
        });
        const prev = activeView();
        if (prev) {
          renderAndEmitView(prev, "render_tree");
        }
      } else {
        unmountAllViews();
        sendToHost({
          method: "pop_view",
          session_id: currentSessionId,
        });
      }
    },
  };
}

function resolveTree(node, view, path, visitedPaths) {
  if (node === null || node === undefined || typeof node === "boolean") {
    return null;
  }
  if (typeof node === "string" || typeof node === "number") {
    return String(node);
  }
  if (Array.isArray(node)) {
    const out = [];
    for (let i = 0; i < node.length; i++) {
      const child = node[i];
      const key = isValidElement(child) && child.key !== null ? `k:${child.key}` : `i:${i}`;
      const resolved = resolveTree(child, view, `${path}/${key}`, visitedPaths);
      if (resolved !== null) {
        if (Array.isArray(resolved)) out.push(...resolved);
        else out.push(resolved);
      }
    }
    return out;
  }
  if (!isValidElement(node)) {
    return null;
  }

  const { type, props, key } = node;
  const nodeKey = key !== null && key !== undefined ? `k:${key}` : "";

  if (type === Fragment) {
    return resolveTree(props.children, view, `${path}/F${nodeKey}`, visitedPaths);
  }

  // Context Provider
  if (type && type.$$typeof === CONTEXT_PROVIDER) {
    const ctx = type._context;
    ctx._stack.push(props.value);
    try {
      return resolveTree(props.children, view, `${path}/P${nodeKey}`, visitedPaths);
    } finally {
      ctx._stack.pop();
    }
  }

  // Memo wrapper
  if (type && type.$$typeof === MEMO_TYPE) {
    return resolveTree(
      { $$typeof: ELEMENT_TYPE, type: type.type, key, props },
      view,
      path,
      visitedPaths
    );
  }

  // ForwardRef wrapper
  if (type && type.$$typeof === FORWARD_REF_TYPE) {
    const compPath = `${path}/FR${nodeKey}`;
    visitedPaths.add(compPath);
    let record = view.hookRecords.get(compPath);
    if (!record) {
      record = { hooks: [] };
      view.hookRecords.set(compPath, record);
    }
    const prevCursor = activeHookCursor;
    activeHookCursor = { record, view, index: 0 };
    let rendered;
    try {
      rendered = type.render(props, props.ref ?? null);
    } finally {
      activeHookCursor = prevCursor;
    }
    return resolveTree(rendered, view, `${compPath}/R`, visitedPaths);
  }

  // Intrinsic AeroCast/Raycast marker
  if (typeof type === "function" && type.__aerocastTag) {
    const tag = type.__aerocastTag;
    const resolvedProps = { ...props };
    // Recursively resolve JSX-bearing props (`actions`, `detail`, `metadata`, `searchBarAccessory`)
    for (const propName of ["actions", "detail", "metadata", "searchBarAccessory"]) {
      if (isValidElement(resolvedProps[propName])) {
        resolvedProps[propName] = resolveTree(
          resolvedProps[propName],
          view,
          `${path}/${tag}${nodeKey}@${propName}`,
          visitedPaths
        );
      }
    }
    const resolvedChildren =
      props.children !== undefined
        ? resolveTree(props.children, view, `${path}/${tag}${nodeKey}`, visitedPaths)
        : [];
    return {
      tag,
      key,
      props: resolvedProps,
      children: Array.isArray(resolvedChildren)
        ? resolvedChildren
        : resolvedChildren !== null
          ? [resolvedChildren]
          : [],
    };
  }

  // String tag (e.g. HTML fallback or intrinsic string)
  if (typeof type === "string") {
    const resolvedChildren =
      props.children !== undefined
        ? resolveTree(props.children, view, `${path}/${type}${nodeKey}`, visitedPaths)
        : [];
    return {
      tag: type,
      key,
      props,
      children: Array.isArray(resolvedChildren)
        ? resolvedChildren
        : resolvedChildren !== null
          ? [resolvedChildren]
          : [],
    };
  }

  // User function or class component
  if (typeof type === "function") {
    const name = type.displayName || type.name || "Anon";
    const compPath = `${path}/${name}${nodeKey}`;
    visitedPaths.add(compPath);
    let record = view.hookRecords.get(compPath);
    if (!record) {
      record = { hooks: [] };
      view.hookRecords.set(compPath, record);
    }
    const prevCursor = activeHookCursor;
    activeHookCursor = { record, view, index: 0 };
    let rendered;
    try {
      if (type.prototype && typeof type.prototype.render === "function") {
        if (!record.instance) {
          record.instance = new type(props);
        } else {
          record.instance.props = props;
        }
        rendered = record.instance.render();
      } else {
        rendered = type(props);
      }
    } finally {
      activeHookCursor = prevCursor;
    }
    return resolveTree(rendered, view, `${compPath}/R`, visitedPaths);
  }

  return null;
}

function flushEffectsAndPrune(view, visitedPaths) {
  // Prune unmounted component hook records
  for (const [compPath, record] of Array.from(view.hookRecords.entries())) {
    if (!visitedPaths.has(compPath)) {
      for (const hook of record.hooks) {
        if (hook && typeof hook.cleanup === "function") {
          try {
            hook.cleanup();
          } catch {
            // ignore cleanup errors
          }
          hook.cleanup = null;
        }
      }
      view.hookRecords.delete(compPath);
    }
  }

  // Flush pending effects
  const effects = view.pendingEffects.splice(0);
  for (const { slot, effect } of effects) {
    if (typeof slot.cleanup === "function") {
      try {
        slot.cleanup();
      } catch {
        // ignore cleanup errors
      }
      slot.cleanup = null;
    }
    try {
      const cleanup = effect();
      if (typeof cleanup === "function") {
        slot.cleanup = cleanup;
      }
    } catch (err) {
      sendToHost({
        method: "error",
        message: err instanceof Error ? err.message : String(err),
      });
    }
  }
}

// ============================================================================
// 8. ViewNode Extractors (Exact `cast_protocol::ViewNode` JSON Schema)
// ============================================================================

function formatShortcut(shortcut) {
  if (!shortcut) return null;
  if (typeof shortcut === "string") return shortcut;
  if (typeof shortcut === "object" && shortcut.key) {
    const mods = Array.isArray(shortcut.modifiers)
      ? shortcut.modifiers.map((m) => {
          const low = String(m).toLowerCase();
          if (low === "cmd" || low === "command") return "Cmd";
          if (low === "ctrl" || low === "control") return "Ctrl";
          if (low === "opt" || low === "alt" || low === "option") return "Alt";
          if (low === "shift") return "Shift";
          return String(m);
        })
      : [];
    const key = String(shortcut.key).length === 1
      ? String(shortcut.key).toUpperCase()
      : String(shortcut.key);
    return [...mods, key].join("+");
  }
  return null;
}

function normalizeIcon(icon) {
  if (!icon) {
    return { kind: "badge", text: "•", accent: "default" };
  }
  if (typeof icon === "string") {
    if (icon.startsWith("/") || icon.startsWith("./") || icon.startsWith("../")) {
      return { kind: "file_path", path: icon, is_dir: false };
    }
    return { kind: "badge", text: icon, accent: "default" };
  }
  if (typeof icon === "object") {
    if (icon.fileIcon) {
      return { kind: "file_path", path: String(icon.fileIcon), is_dir: false };
    }
    const src = icon.source;
    const accent = icon.tintColor ? String(icon.tintColor) : "default";
    if (typeof src === "string") {
      if (src.startsWith("/") || src.startsWith("./") || src.startsWith("../")) {
        return { kind: "file_path", path: src, is_dir: false };
      }
      return { kind: "badge", text: src, accent };
    }
    if (src && typeof src === "object") {
      const picked =
        environment.appearance === "light"
          ? src.light || src.dark || "•"
          : src.dark || src.light || "•";
      return normalizeIcon(picked);
    }
  }
  return { kind: "badge", text: "•", accent: "default" };
}

function normalizeAccessories(accessories) {
  if (!Array.isArray(accessories)) return [];
  const out = [];
  for (const acc of accessories) {
    if (!acc || typeof acc !== "object") continue;
    if (acc.tag !== undefined && acc.tag !== null) {
      const text =
        typeof acc.tag === "object"
          ? String(acc.tag.value ?? "")
          : String(acc.tag);
      if (text) out.push({ text, tag: true });
    } else if (acc.text !== undefined && acc.text !== null) {
      const text =
        typeof acc.text === "object"
          ? String(acc.text.value ?? "")
          : String(acc.text);
      if (text) out.push({ text, tag: false });
    } else if (acc.date instanceof Date) {
      out.push({ text: acc.date.toISOString().slice(0, 10), tag: false });
    }
  }
  return out;
}

function extractMetadataEntries(metaNode) {
  if (!metaNode || typeof metaNode !== "object") return [];
  const out = [];
  const visit = (nodes) => {
    for (const node of nodes || []) {
      if (!node || typeof node !== "object") continue;
      if (node.tag === "Metadata.Label") {
        out.push({
          label: String(node.props.title ?? ""),
          value: String(node.props.text ?? ""),
        });
      } else if (node.tag === "Metadata.Link") {
        out.push({
          label: String(node.props.title ?? ""),
          value: String(node.props.text || node.props.target || ""),
        });
      } else if (node.tag === "Metadata.TagList") {
        const tags = (node.children || [])
          .filter((c) => c && c.tag === "Metadata.TagList.Item")
          .map((c) => String(c.props.text ?? ""))
          .filter(Boolean);
        out.push({
          label: String(node.props.title ?? ""),
          value: tags.join(", "),
        });
      } else if (node.tag === "Metadata.Separator") {
        out.push({ label: "---", value: "" });
      } else if (Array.isArray(node.children)) {
        visit(node.children);
      }
    }
  };
  visit(metaNode.children || []);
  return out;
}

function extractDetailPane(detailNode) {
  if (!detailNode || typeof detailNode !== "object") return null;
  const markdown = String(detailNode.props.markdown ?? "");
  const metadata = detailNode.props.metadata
    ? extractMetadataEntries(detailNode.props.metadata)
    : [];
  return { markdown, metadata };
}

function extractActions(actionPanelNode, scopeId, view) {
  if (!actionPanelNode || typeof actionPanelNode !== "object") return [];
  const actions = [];
  let actionIdx = 0;

  const register = (node, sectionTitle) => {
    const id = `${scopeId}::act_${actionIdx++}`;
    const p = node.props || {};
    let title = p.title ? String(p.title) : "";
    let destructive = p.style === Action.Style.Destructive;
    let handler = null;

    switch (node.tag) {
      case "Action": {
        title = title || "Action";
        handler = async () => {
          if (typeof p.onAction === "function") await p.onAction();
        };
        break;
      }
      case "Action.CopyToClipboard": {
        title = title || "Copy to Clipboard";
        handler = async () => {
          const content = p.content !== undefined ? p.content : "";
          await Clipboard.copy(content, { concealed: Boolean(p.concealed) });
          if (typeof p.onCopy === "function") await p.onCopy(content);
          await showHUD("Copied to Clipboard");
        };
        break;
      }
      case "Action.Paste": {
        title = title || "Paste";
        handler = async () => {
          const content = p.content !== undefined ? p.content : "";
          await Clipboard.paste(content);
          if (typeof p.onPaste === "function") await p.onPaste(content);
        };
        break;
      }
      case "Action.OpenInBrowser": {
        title = title || "Open in Browser";
        handler = async () => {
          const url = String(p.url ?? "");
          await open(url);
          if (typeof p.onOpen === "function") await p.onOpen(url);
        };
        break;
      }
      case "Action.Open": {
        title = title || "Open";
        handler = async () => {
          const target = String(p.target ?? "");
          await open(target, p.application);
          if (typeof p.onOpen === "function") await p.onOpen(target);
        };
        break;
      }
      case "Action.OpenWith": {
        title = title || "Open With";
        handler = async () => {
          const path = String(p.path ?? "");
          await open(path);
        };
        break;
      }
      case "Action.Push": {
        title = title || "Open";
        handler = async () => {
          if (p.target) {
            useNavigation().push(p.target);
          }
          if (typeof p.onPush === "function") await p.onPush();
        };
        break;
      }
      case "Action.SubmitForm": {
        title = title || "Submit";
        const submitFn = async (overrideValues) => {
          if (typeof p.onSubmit === "function") {
            const values = overrideValues ?? coerceFormValues(view.formValues, view.formFieldKinds);
            await p.onSubmit(values);
          }
        };
        view.formSubmitHandlers.push({ title, fn: submitFn });
        handler = async () => submitFn(null);
        break;
      }
      case "Action.ShowInFinder": {
        title = title || "Show in Finder";
        handler = async () => {
          const path = String(p.path ?? "");
          await showInFinder(path);
          if (typeof p.onShow === "function") await p.onShow(path);
        };
        break;
      }
      case "Action.Trash": {
        title = title || "Move to Trash";
        destructive = true;
        handler = async () => {
          await trash(p.paths);
          if (typeof p.onTrash === "function") await p.onTrash(p.paths);
        };
        break;
      }
      case "Action.CreateQuicklink": {
        title = title || "Create Quicklink";
        handler = async () => {
          const link = p.quicklink?.link || "";
          if (link) {
            await Clipboard.copy(String(link));
            await showHUD("Copied Quicklink");
          }
        };
        break;
      }
      default:
        return;
    }

    view.actionMap.set(id, handler);
    actions.push({
      id,
      title,
      shortcut: formatShortcut(p.shortcut),
      destructive,
      section: sectionTitle,
    });
  };

  const walk = (node, sectionTitle) => {
    if (!node || typeof node !== "object") return;
    if (node.tag === "ActionPanel") {
      for (const c of node.children || []) walk(c, sectionTitle);
    } else if (node.tag === "ActionPanel.Section") {
      const nextSec = node.props.title ? String(node.props.title) : sectionTitle;
      for (const c of node.children || []) walk(c, nextSec);
    } else if (node.tag === "ActionPanel.Submenu") {
      const nextSec = node.props.title ? String(node.props.title) : sectionTitle;
      for (const c of node.children || []) walk(c, nextSec);
    } else if (typeof node.tag === "string" && node.tag.startsWith("Action")) {
      register(node, sectionTitle);
    }
  };

  walk(actionPanelNode, null);
  return actions;
}

function extractDropdownFilter(accessoryNode, view) {
  if (!accessoryNode || typeof accessoryNode !== "object") return null;
  if (accessoryNode.tag !== "List.Dropdown" && accessoryNode.tag !== "Grid.Dropdown") {
    return null;
  }
  const options = [];
  const walk = (nodes) => {
    for (const c of nodes || []) {
      if (!c || typeof c !== "object") continue;
      if (c.tag === "List.Dropdown.Item" || c.tag === "Grid.Dropdown.Item") {
        options.push({
          id: String(c.props.value ?? c.props.title ?? ""),
          label: String(c.props.title ?? c.props.value ?? ""),
        });
      } else if (c.tag === "List.Dropdown.Section" || c.tag === "Grid.Dropdown.Section") {
        walk(c.children);
      }
    }
  };
  walk(accessoryNode.children);

  if (typeof accessoryNode.props.onChange === "function") {
    view.onDropdownChange = accessoryNode.props.onChange;
  }

  let selected =
    accessoryNode.props.value !== undefined
      ? String(accessoryNode.props.value)
      : view.selectedFilter !== null
        ? view.selectedFilter
        : accessoryNode.props.defaultValue !== undefined
          ? String(accessoryNode.props.defaultValue)
          : options.length > 0
            ? options[0].id
            : "";

  view.selectedFilter = selected;
  return { options, selected };
}

function matchesFilterQuery(query, title, subtitle, keywords) {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  const haystacks = [title, subtitle || "", ...(Array.isArray(keywords) ? keywords : [])]
    .map((s) => String(s).toLowerCase())
    .filter(Boolean);

  // Substring match first
  for (const h of haystacks) {
    if (h.includes(q)) return true;
  }
  // Fuzzy ordered subsequence match against combined string
  const combined = haystacks.join(" ");
  let qi = 0;
  for (let i = 0; i < combined.length && qi < q.length; i++) {
    if (combined[i] === q[qi]) qi++;
  }
  return qi === q.length;
}

function extractListOrGridView(node, view, isGrid) {
  const p = node.props || {};
  const query =
    typeof p.searchText === "string" ? p.searchText : view.query;
  view.query = query;
  view.onSearchTextChange =
    typeof p.onSearchTextChange === "function" ? p.onSearchTextChange : null;
  view.onSelectionChange =
    typeof p.onSelectionChange === "function" ? p.onSelectionChange : null;

  const filter = extractDropdownFilter(p.searchBarAccessory, view);
  const shouldBuiltInFilter =
    p.filtering !== false && !view.onSearchTextChange && query.trim().length > 0;

  const itemTag = isGrid ? "Grid.Item" : "List.Item";
  const sectionTag = isGrid ? "Grid.Section" : "List.Section";
  const emptyTag = isGrid ? "Grid.EmptyView" : "List.EmptyView";

  let emptyState = null;
  const rawSections = [];
  let defaultItems = [];
  let itemCounter = 0;
  view.itemIds = [];
  view.itemDetails.clear();

  const buildItem = (itemNode) => {
    const ip = itemNode.props || {};
    const title = String(ip.title ?? "");
    const subtitle = ip.subtitle !== undefined && ip.subtitle !== null ? String(ip.subtitle) : null;
    const keywords = Array.isArray(ip.keywords) ? ip.keywords : [];

    if (shouldBuiltInFilter && !matchesFilterQuery(query, title, subtitle, keywords)) {
      return null;
    }

    const id =
      ip.id !== undefined && ip.id !== null
        ? String(ip.id)
        : itemNode.key !== null && itemNode.key !== undefined
          ? String(itemNode.key)
          : `item-${itemCounter}`;
    itemCounter++;

    const iconSource = isGrid ? (ip.content ?? ip.icon) : ip.icon;
    const actions = extractActions(ip.actions || p.actions, id, view);
    if (!isGrid && ip.detail) {
      const pane = extractDetailPane(ip.detail);
      if (pane) view.itemDetails.set(id, pane);
    }

    view.itemIds.push(id);
    return {
      id,
      stable_key: `${currentPluginId}:${currentCommandId}:${id}`,
      title,
      subtitle,
      icon: normalizeIcon(iconSource),
      accessories: normalizeAccessories(ip.accessories),
      actions,
    };
  };

  for (const child of node.children || []) {
    if (!child || typeof child !== "object") continue;
    if (child.tag === emptyTag) {
      emptyState = {
        title: String(child.props.title ?? "No Results"),
        description: String(child.props.description ?? ""),
      };
    } else if (child.tag === sectionTag) {
      if (defaultItems.length > 0) {
        rawSections.push({ title: null, items: defaultItems });
        defaultItems = [];
      }
      const secItems = [];
      for (const sc of child.children || []) {
        if (sc && sc.tag === itemTag) {
          const built = buildItem(sc);
          if (built) secItems.push(built);
        }
      }
      if (secItems.length > 0 || !shouldBuiltInFilter) {
        rawSections.push({
          title: child.props.title !== undefined ? String(child.props.title) : null,
          items: secItems,
        });
      }
    } else if (child.tag === itemTag) {
      const built = buildItem(child);
      if (built) defaultItems.push(built);
    }
  }

  if (defaultItems.length > 0) {
    rawSections.push({ title: null, items: defaultItems });
  }

  const totalItems = view.itemIds.length;
  let selectedIndex = null;
  if (totalItems > 0) {
    if (p.selectedItemId !== undefined) {
      const found = view.itemIds.indexOf(String(p.selectedItemId));
      selectedIndex = found >= 0 ? found : 0;
    } else {
      selectedIndex = Math.min(view.selectedIndex, totalItems - 1);
    }
    view.selectedIndex = selectedIndex;
  } else {
    view.selectedIndex = 0;
  }

  if (isGrid) {
    const rawCols = Number(p.columns ?? 5);
    const columns = Number.isFinite(rawCols)
      ? Math.max(1, Math.min(8, Math.round(rawCols)))
      : 5;
    return {
      kind: "grid",
      frame_id: view.frameId,
      view_gen: view.viewGen,
      search_placeholder: String(p.searchBarPlaceholder ?? "Search..."),
      query,
      columns,
      is_loading: Boolean(p.isLoading),
      sections: rawSections,
      selected_index: selectedIndex,
      empty_state: emptyState,
      filter,
    };
  }

  let detailPane = null;
  if (selectedIndex !== null) {
    const selectedId = view.itemIds[selectedIndex];
    if (p.isShowingDetail || view.itemDetails.has(selectedId)) {
      detailPane = view.itemDetails.get(selectedId) || null;
    }
  }

  return {
    kind: "list",
    frame_id: view.frameId,
    view_gen: view.viewGen,
    search_placeholder: String(p.searchBarPlaceholder ?? "Search..."),
    query,
    is_loading: Boolean(p.isLoading),
    sections: rawSections,
    selected_index: selectedIndex,
    detail_pane: detailPane,
    empty_state: emptyState,
    filter,
  };
}

function extractDetailView(node, view) {
  const p = node.props || {};
  const actions = extractActions(p.actions, `detail-${view.frameId}`, view);
  const metadata = p.metadata ? extractMetadataEntries(p.metadata) : [];
  return {
    kind: "detail",
    frame_id: view.frameId,
    view_gen: view.viewGen,
    title: String(p.navigationTitle ?? environment.commandName),
    markdown: String(p.markdown ?? ""),
    metadata,
    is_loading: Boolean(p.isLoading),
    actions,
  };
}

function extractFormOptions(children, itemTag, sectionTag) {
  const options = [];
  const walk = (nodes) => {
    for (const c of nodes || []) {
      if (!c || typeof c !== "object") continue;
      if (c.tag === itemTag) {
        options.push([
          String(c.props.value ?? ""),
          String(c.props.title ?? c.props.value ?? ""),
        ]);
      } else if (sectionTag && c.tag === sectionTag) {
        walk(c.children);
      }
    }
  };
  walk(children);
  return options;
}

function coerceFormValues(rawValues, fieldKinds) {
  const out = {};
  for (const [id, raw] of Object.entries(rawValues)) {
    const kind = fieldKinds[id] || "text";
    if (kind === "checkbox") {
      out[id] = raw === "true" || raw === true;
    } else if (kind === "tag_picker") {
      if (Array.isArray(raw)) {
        out[id] = raw.map(String);
      } else {
        const s = String(raw || "").trim();
        out[id] = s ? s.split(",").map((x) => x.trim()).filter(Boolean) : [];
      }
    } else if (kind === "date_picker") {
      if (!raw) {
        out[id] = null;
      } else {
        const d = new Date(String(raw));
        out[id] = Number.isNaN(d.getTime()) ? String(raw) : d;
      }
    } else {
      out[id] = String(raw ?? "");
    }
  }
  return out;
}

function extractFormView(node, view) {
  const p = node.props || {};
  extractActions(p.actions, `form-${view.frameId}`, view);

  const fields = [];
  const validationErrors = {};
  view.formFieldKinds = {};

  for (const child of node.children || []) {
    if (!child || typeof child !== "object") continue;
    const cp = child.props || {};
    const id = cp.id !== undefined ? String(cp.id) : "";

    let kind = null;
    let kindName = "text";
    let defaultStr = "";

    switch (child.tag) {
      case "Form.TextField":
        kind = { kind: "text" };
        kindName = "text";
        defaultStr = String(cp.defaultValue ?? "");
        break;
      case "Form.PasswordField":
        kind = { kind: "password" };
        kindName = "password";
        defaultStr = String(cp.defaultValue ?? "");
        break;
      case "Form.TextArea":
        kind = { kind: "text_area" };
        kindName = "text_area";
        defaultStr = String(cp.defaultValue ?? "");
        break;
      case "Form.Checkbox":
        kind = { kind: "checkbox" };
        kindName = "checkbox";
        defaultStr = cp.defaultValue ? "true" : "false";
        break;
      case "Form.DatePicker":
        kind = { kind: "date_picker" };
        kindName = "date_picker";
        defaultStr =
          cp.defaultValue instanceof Date
            ? cp.defaultValue.toISOString()
            : cp.defaultValue
              ? String(cp.defaultValue)
              : "";
        break;
      case "Form.Dropdown": {
        const options = extractFormOptions(
          child.children,
          "Form.Dropdown.Item",
          "Form.Dropdown.Section"
        );
        kind = { kind: "dropdown", options };
        kindName = "dropdown";
        defaultStr =
          cp.defaultValue !== undefined
            ? String(cp.defaultValue)
            : options.length > 0
              ? options[0][0]
              : "";
        break;
      }
      case "Form.TagPicker": {
        const options = extractFormOptions(
          child.children,
          "Form.TagPicker.Item",
          null
        );
        kind = { kind: "tag_picker", options };
        kindName = "tag_picker";
        defaultStr = Array.isArray(cp.defaultValue)
          ? cp.defaultValue.join(",")
          : String(cp.defaultValue ?? "");
        break;
      }
      case "Form.Description":
      case "Form.Separator":
      default:
        continue;
    }

    if (!id) continue;
    view.formFieldKinds[id] = kindName;

    let valueStr;
    if (cp.value !== undefined) {
      if (Array.isArray(cp.value)) valueStr = cp.value.join(",");
      else if (cp.value instanceof Date) valueStr = cp.value.toISOString();
      else if (typeof cp.value === "boolean") valueStr = cp.value ? "true" : "false";
      else valueStr = String(cp.value);
      view.formValues[id] = valueStr;
    } else if (Object.prototype.hasOwnProperty.call(view.formValues, id)) {
      valueStr = String(view.formValues[id]);
    } else {
      valueStr = defaultStr;
      view.formValues[id] = valueStr;
    }

    if (cp.error) {
      validationErrors[id] = String(cp.error);
    }

    fields.push({
      id,
      label: String(cp.title ?? cp.label ?? id),
      placeholder: String(cp.placeholder ?? ""),
      kind,
      value: valueStr,
      required: Boolean(cp.required),
    });
  }

  const submitLabel =
    view.formSubmitHandlers.length > 0
      ? view.formSubmitHandlers[0].title
      : "Submit";

  return {
    kind: "form",
    frame_id: view.frameId,
    view_gen: view.viewGen,
    title: String(p.navigationTitle ?? environment.commandName),
    submit_label: submitLabel,
    fields,
    focused_index: 0,
    validation_errors: validationErrors,
  };
}

function findPrimaryViewNode(resolved) {
  if (!resolved) return null;
  if (Array.isArray(resolved)) {
    for (const r of resolved) {
      const found = findPrimaryViewNode(r);
      if (found) return found;
    }
    return null;
  }
  if (typeof resolved !== "object") return null;
  if (
    resolved.tag === "List" ||
    resolved.tag === "Grid" ||
    resolved.tag === "Detail" ||
    resolved.tag === "Form"
  ) {
    return resolved;
  }
  if (Array.isArray(resolved.children)) {
    return findPrimaryViewNode(resolved.children);
  }
  return null;
}

function renderAndEmitView(view, method) {
  view.viewGen++;
  view.actionMap.clear();
  view.formSubmitHandlers = [];

  const visitedPaths = new Set();
  const resolved = resolveTree(view.rootElement, view, "root", visitedPaths);
  const primary = findPrimaryViewNode(resolved);

  let viewNode;
  if (!primary) {
    viewNode = {
      kind: "list",
      frame_id: view.frameId,
      view_gen: view.viewGen,
      search_placeholder: "Search...",
      query: view.query,
      is_loading: false,
      sections: [],
      selected_index: null,
      detail_pane: null,
      empty_state: { title: "Empty View", description: "" },
      filter: null,
    };
  } else if (primary.tag === "List") {
    viewNode = extractListOrGridView(primary, view, false);
  } else if (primary.tag === "Grid") {
    viewNode = extractListOrGridView(primary, view, true);
  } else if (primary.tag === "Detail") {
    viewNode = extractDetailView(primary, view);
  } else if (primary.tag === "Form") {
    viewNode = extractFormView(primary, view);
  }

  sendToHost({
    method,
    session_id: currentSessionId,
    frame_id: view.frameId,
    view: viewNode,
  });

  flushEffectsAndPrune(view, visitedPaths);
  return viewNode;
}

// ============================================================================
// 9. Internal Runtime Controller (used by loader.mjs & unit tests)
// ============================================================================

export const __aerocast_runtime = {
  setEmitter(fn) {
    rpcEmitter = typeof fn === "function" ? fn : () => {};
  },

  init(cfg) {
    currentPluginId = String(cfg.pluginId || "ext.unknown");
    currentPreferences = { ...(cfg.preferences || {}) };
    currentCapabilities = new Set(cfg.capabilities || []);
    environment.extensionName = currentPluginId.replace(/^ext\./, "");
    environment.supportPath = String(cfg.supportPath || "");
    environment.assetsPath = String(cfg.assetsPath || "");
    environment.appearance = String(cfg.appearance || "dark");
  },

  configureCommand(cfg) {
    unmountAllViews();
    if (cfg.preferences) currentPreferences = { ...cfg.preferences };
    currentSessionId = cfg.sessionId;
    currentCommandId = String(cfg.commandId || "index");
    environment.commandName = currentCommandId;
    environment.commandMode = cfg.commandMode || "view";
    environment.launchContext = cfg.launchContext ?? undefined;
  },

  async mountCommand(sessionId, ComponentFn, launchProps) {
    unmountAllViews();
    currentSessionId = sessionId;
    const rootEl = ComponentFn.constructor?.name === "AsyncFunction"
      ? await ComponentFn(launchProps)
      : createElement(ComponentFn, launchProps);
    const view = createViewInstance(rootEl);
    viewStack.push(view);
    renderAndEmitView(view, "render_tree");
  },

  handleQueryChanged(sessionId, frameId, query) {
    currentSessionId = sessionId;
    const view = activeView();
    if (!view || (frameId && view.frameId !== frameId)) return;
    view.query = String(query ?? "");
    view.selectedIndex = 0;
    if (typeof view.onSearchTextChange === "function") {
      view.onSearchTextChange(view.query);
    }
    renderAndEmitView(view, "render_tree");
  },

  handleFilterChanged(sessionId, frameId, filterId) {
    currentSessionId = sessionId;
    const view = activeView();
    if (!view || (frameId && view.frameId !== frameId)) return;
    view.selectedFilter = String(filterId ?? "");
    if (typeof view.onDropdownChange === "function") {
      view.onDropdownChange(view.selectedFilter);
    }
    renderAndEmitView(view, "render_tree");
  },

  async handleExecuteAction(sessionId, frameId, targetItemId, actionId) {
    currentSessionId = sessionId;
    const view = activeView();
    if (!view || (frameId && view.frameId !== frameId)) return;
    if (targetItemId !== null && targetItemId !== undefined) {
      const idx = view.itemIds.indexOf(String(targetItemId));
      if (idx >= 0) view.selectedIndex = idx;
    }
    const handler = view.actionMap.get(String(actionId));
    if (!handler) {
      sendToHost({
        method: "error",
        message: `Unknown action '${actionId}'`,
      });
      return;
    }
    await handler();
  },

  async handleSubmitForm(sessionId, frameId, values) {
    currentSessionId = sessionId;
    const view = activeView();
    if (!view || (frameId && view.frameId !== frameId)) return;
    view.formValues = { ...view.formValues, ...(values || {}) };
    const coerced = coerceFormValues(view.formValues, view.formFieldKinds);
    if (view.formSubmitHandlers.length === 0) {
      sendToHost({
        method: "error",
        message: "No Action.SubmitForm handler registered",
      });
      return;
    }
    await view.formSubmitHandlers[0].fn(coerced);
  },

  handlePopView(sessionId, _frameId) {
    currentSessionId = sessionId;
    if (viewStack.length > 1) {
      const popped = viewStack.pop();
      unmountView(popped);
      const prev = activeView();
      if (prev) {
        renderAndEmitView(prev, "render_tree");
      }
    } else {
      unmountAllViews();
    }
  },

  handleUiIntent(intent) {
    if (!intent || typeof intent !== "object") return;
    const view = activeView();
    if (!view || (intent.session_id != null && intent.session_id !== currentSessionId) ||
        (intent.frame_id != null && intent.frame_id !== view.frameId)) return;

    if (intent.kind === "select_index" && Number.isSafeInteger(intent.index)) {
      if (intent.index >= 0 && intent.index < view.itemIds.length) {
        view.selectedIndex = intent.index;
        if (typeof view.onSelectionChange === "function") {
          view.onSelectionChange(view.itemIds[intent.index]);
        }
        renderAndEmitView(view, "render_tree");
      }
    } else if (intent.kind === "move_selection" && Number.isSafeInteger(intent.delta)) {
      if (view.itemIds.length > 0) {
        const next = Math.max(
          0,
          Math.min(view.itemIds.length - 1, view.selectedIndex + intent.delta)
        );
        if (next !== view.selectedIndex) {
          view.selectedIndex = next;
          if (typeof view.onSelectionChange === "function") {
            view.onSelectionChange(view.itemIds[next]);
          }
          renderAndEmitView(view, "render_tree");
        }
      }
    }
  },

  handleHostResponse(requestId, ok, result, error) {
    const pending = pendingHostRequests.get(requestId);
    if (!pending) return;
    pendingHostRequests.delete(requestId);
    if (ok) {
      pending.resolve(result);
    } else {
      pending.reject(new Error(error || "Host request denied"));
    }
  },

  unmountAll() {
    unmountAllViews();
    for (const pending of pendingHostRequests.values()) {
      pending.reject(new Error("Extension host shutting down"));
    }
    pendingHostRequests.clear();
  },

  getStackDepth() {
    return viewStack.length;
  },
};

const ReactDefault = {
  createElement,
  Fragment,
  jsx,
  jsxs,
  jsxDEV,
  cloneElement,
  isValidElement,
  Children,
  createContext,
  useState,
  useReducer,
  useRef,
  useMemo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useContext,
  memo,
  forwardRef,
  Suspense,
  StrictMode,
  Component,
};

export default ReactDefault;
