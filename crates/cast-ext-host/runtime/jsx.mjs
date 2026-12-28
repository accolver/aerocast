// Zero-dependency JSX + TypeScript transpiler and Node.js ESM loader hooks
// for AeroCast's out-of-process extension runtime.

import { readFile } from "node:fs/promises";
import { existsSync, statSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import { dirname, extname, resolve as resolvePath } from "node:path";
import * as nodeModule from "node:module";

const SHIM_URL = new URL("./shim.mjs", import.meta.url).href;

const VIRTUAL_SPECIFIERS = new Set([
  "react",
  "react/jsx-runtime",
  "react/jsx-dev-runtime",
  "@raycast/api",
  "@aerocast/api",
]);

const EXPR_START_KEYWORDS = new Set([
  "return",
  "yield",
  "await",
  "throw",
  "case",
  "default",
  "export",
  "of",
  "in",
  "void",
  "typeof",
  "delete",
  "do",
  "else",
]);

const HTML_ENTITIES = {
  amp: "&",
  lt: "<",
  gt: ">",
  quot: '"',
  apos: "'",
  nbsp: "\u00a0",
};

function decodeEntities(text) {
  return text.replace(/&(#x?[0-9a-fA-F]+|[a-zA-Z]+);/g, (full, body) => {
    if (body[0] === "#") {
      const code =
        body[1] === "x" || body[1] === "X"
          ? parseInt(body.slice(2), 16)
          : parseInt(body.slice(1), 10);
      return Number.isFinite(code) ? String.fromCodePoint(code) : full;
    }
    return Object.prototype.hasOwnProperty.call(HTML_ENTITIES, body)
      ? HTML_ENTITIES[body]
      : full;
  });
}

function cleanJsxText(raw) {
  if (!raw) return "";
  const decoded = decodeEntities(raw);
  if (!decoded.includes("\n") && !decoded.includes("\r")) {
    return decoded;
  }
  const lines = decoded.split(/\r\n|\n|\r/);
  let firstNonEmpty = -1;
  let lastNonEmpty = -1;
  for (let i = 0; i < lines.length; i++) {
    if (lines[i].trim().length > 0) {
      if (firstNonEmpty === -1) firstNonEmpty = i;
      lastNonEmpty = i;
    }
  }
  if (firstNonEmpty === -1) return "";
  const out = [];
  for (let i = firstNonEmpty; i <= lastNonEmpty; i++) {
    let line = lines[i];
    if (i > 0) line = line.replace(/^[ \t]+/, "");
    if (i < lines.length - 1) line = line.replace(/[ \t]+$/, "");
    if (line.length > 0) out.push(line);
  }
  return out.join(" ");
}

function isIdentStart(ch) {
  if (!ch) return false;
  const c = ch.charCodeAt(0);
  return (
    (c >= 65 && c <= 90) ||
    (c >= 97 && c <= 122) ||
    c === 95 ||
    c === 36
  );
}

function isIdentPart(ch) {
  if (!ch) return false;
  const c = ch.charCodeAt(0);
  return (
    (c >= 65 && c <= 90) ||
    (c >= 97 && c <= 122) ||
    (c >= 48 && c <= 57) ||
    c === 95 ||
    c === 36
  );
}

function isJsxNamePart(ch) {
  return isIdentPart(ch) || ch === "-" || ch === ".";
}

function isWhitespace(ch) {
  return ch === " " || ch === "\t" || ch === "\n" || ch === "\r" || ch === "\f" || ch === "\v";
}

function isRegexAllowedAfter(prevToken) {
  if (!prevToken) return true;
  if (EXPR_START_KEYWORDS.has(prevToken)) return true;
  if (prevToken === "{" || prevToken === "(" || prevToken === "[" || prevToken === "," ||
      prevToken === ";" || prevToken === ":" || prevToken === "?" || prevToken === "=" ||
      prevToken === "=>" || prevToken === "!" || prevToken === "~" || prevToken === "+" ||
      prevToken === "-" || prevToken === "*" || prevToken === "/" || prevToken === "%" ||
      prevToken === "&" || prevToken === "|" || prevToken === "^" || prevToken === "<" ||
      prevToken === ">" || prevToken === "&&" || prevToken === "||" || prevToken === "??") {
    return true;
  }
  return false;
}

class JsxTransformer {
  constructor(source) {
    this.src = source;
    this.len = source.length;
    this.pos = 0;
    this.usedJsx = false;
  }

  transform() {
    const out = this.parseCodeUntil(null);
    return { code: out, usedJsx: this.usedJsx };
  }

  peek(offset = 0) {
    return this.src[this.pos + offset] || "";
  }

  skipWs() {
    while (this.pos < this.len && isWhitespace(this.src[this.pos])) {
      this.pos++;
    }
  }

  looksLikeJsxStart() {
    if (this.src[this.pos] !== "<") return false;
    const next = this.src[this.pos + 1] || "";
    // Fragment: <>
    if (next === ">") return true;
    // Allow whitespace before > in fragment: < >
    if (isWhitespace(next)) {
      let j = this.pos + 1;
      while (j < this.len && isWhitespace(this.src[j])) j++;
      if (this.src[j] === ">") return true;
      return false;
    }
    if (!isIdentStart(next)) return false;

    // Scan tag name
    let j = this.pos + 1;
    while (j < this.len && isJsxNamePart(this.src[j])) j++;
    const tagName = this.src.slice(this.pos + 1, j);
    if (!tagName) return false;

    // Inspect token immediately after tag name to exclude TS arrow generics:
    //   <T,>(x: T) => ...
    //   <T extends Foo>(x: T) => ...
    //   <T = Default>(x: T) => ...
    let k = j;
    while (k < this.len && isWhitespace(this.src[k])) k++;
    const after = this.src[k] || "";
    if (after === "," || after === "=") return false;
    if (after === "/" && this.src[k + 1] === ">") return true;
    if (after === ">") return true;
    if (this.src.startsWith("extends", k) && !isIdentPart(this.src[k + 7] || "")) {
      return false;
    }
    // JSX attributes must start with an identifier or `{...`
    if (isIdentStart(after) || (after === "{" && this.src.slice(k + 1).trimStart().startsWith("..."))) {
      return true;
    }
    return false;
  }

  parseCodeUntil(stopChar) {
    let out = "";
    let braceDepth = 0;
    let prevToken = "";
    let exprStart = true;

    while (this.pos < this.len) {
      const ch = this.src[this.pos];

      if (stopChar && ch === stopChar && braceDepth === 0) {
        break;
      }

      // Line comment
      if (ch === "/" && this.src[this.pos + 1] === "/") {
        const start = this.pos;
        this.pos += 2;
        while (this.pos < this.len && this.src[this.pos] !== "\n") this.pos++;
        out += this.src.slice(start, this.pos);
        continue;
      }

      // Block comment
      if (ch === "/" && this.src[this.pos + 1] === "*") {
        const start = this.pos;
        this.pos += 2;
        while (
          this.pos < this.len &&
          !(this.src[this.pos] === "*" && this.src[this.pos + 1] === "/")
        ) {
          this.pos++;
        }
        if (this.pos < this.len) this.pos += 2;
        out += this.src.slice(start, this.pos);
        continue;
      }

      // Single or double quoted string
      if (ch === "'" || ch === '"') {
        out += this.readString(ch);
        prevToken = "STR";
        exprStart = false;
        continue;
      }

      // Template literal (may contain JSX inside ${...})
      if (ch === "`") {
        out += this.readTemplateLiteral();
        prevToken = "STR";
        exprStart = false;
        continue;
      }

      // Regex literal
      if (ch === "/" && isRegexAllowedAfter(prevToken)) {
        out += this.readRegexLiteral();
        prevToken = "REGEX";
        exprStart = false;
        continue;
      }

      // JSX element or fragment
      if (ch === "<" && exprStart && this.looksLikeJsxStart()) {
        out += this.parseJsxElement();
        prevToken = "JSX";
        exprStart = false;
        continue;
      }

      // Whitespace
      if (isWhitespace(ch)) {
        out += ch;
        this.pos++;
        continue;
      }

      // Identifier or keyword
      if (isIdentStart(ch)) {
        const start = this.pos;
        this.pos++;
        while (this.pos < this.len && isIdentPart(this.src[this.pos])) this.pos++;
        const word = this.src.slice(start, this.pos);
        out += word;
        prevToken = word;
        exprStart = EXPR_START_KEYWORDS.has(word);
        continue;
      }

      // Number
      if (ch >= "0" && ch <= "9") {
        const start = this.pos;
        while (
          this.pos < this.len &&
          /[0-9a-fA-FxXoObBn._]/.test(this.src[this.pos])
        ) {
          this.pos++;
        }
        out += this.src.slice(start, this.pos);
        prevToken = "NUM";
        exprStart = false;
        continue;
      }

      // Two-char / three-char operators
      const two = this.src.slice(this.pos, this.pos + 2);
      const three = this.src.slice(this.pos, this.pos + 3);

      if (three === "===" || three === "!==" || three === "..." || three === "??=" || three === "&&=" || three === "||=") {
        out += three;
        this.pos += 3;
        prevToken = three;
        exprStart = true;
        continue;
      }

      if (two === "=>" || two === "&&" || two === "||" || two === "??" ||
          two === "==" || two === "!=" || two === "<=" || two === ">=" ||
          two === "+=" || two === "-=" || two === "*=" || two === "/=") {
        out += two;
        this.pos += 2;
        prevToken = two;
        exprStart = true;
        continue;
      }

      if (two === "++" || two === "--") {
        out += two;
        this.pos += 2;
        prevToken = two;
        exprStart = false;
        continue;
      }

      // Braces tracking for nested expression containers
      if (ch === "{") {
        braceDepth++;
        out += ch;
        this.pos++;
        prevToken = "{";
        exprStart = true;
        continue;
      }
      if (ch === "}") {
        if (braceDepth > 0) braceDepth--;
        out += ch;
        this.pos++;
        prevToken = "}";
        // After block/object close, expression might start on next statement
        exprStart = true;
        continue;
      }

      if (ch === ")" || ch === "]") {
        out += ch;
        this.pos++;
        prevToken = ch;
        exprStart = false;
        continue;
      }

      out += ch;
      this.pos++;
      prevToken = ch;
      exprStart =
        ch === "(" ||
        ch === "[" ||
        ch === "," ||
        ch === ";" ||
        ch === ":" ||
        ch === "?" ||
        ch === "=" ||
        ch === "!" ||
        ch === "~" ||
        ch === "+" ||
        ch === "-" ||
        ch === "*" ||
        ch === "/" ||
        ch === "%" ||
        ch === "&" ||
        ch === "|" ||
        ch === "^" ||
        ch === "<" ||
        ch === ">";
    }

    return out;
  }

  readString(quote) {
    const start = this.pos;
    this.pos++;
    while (this.pos < this.len) {
      const ch = this.src[this.pos];
      if (ch === "\\") {
        this.pos += 2;
        continue;
      }
      if (ch === quote) {
        this.pos++;
        break;
      }
      this.pos++;
    }
    return this.src.slice(start, this.pos);
  }

  readRegexLiteral() {
    const start = this.pos;
    this.pos++; // opening /
    let inClass = false;
    while (this.pos < this.len) {
      const ch = this.src[this.pos];
      if (ch === "\\") {
        this.pos += 2;
        continue;
      }
      if (ch === "[") {
        inClass = true;
        this.pos++;
        continue;
      }
      if (ch === "]") {
        inClass = false;
        this.pos++;
        continue;
      }
      if (ch === "/" && !inClass) {
        this.pos++;
        while (this.pos < this.len && /[a-zA-Z]/.test(this.src[this.pos])) {
          this.pos++;
        }
        break;
      }
      if (ch === "\n") break;
      this.pos++;
    }
    return this.src.slice(start, this.pos);
  }

  readTemplateLiteral() {
    let out = "`";
    this.pos++; // opening `
    while (this.pos < this.len) {
      const ch = this.src[this.pos];
      if (ch === "\\") {
        out += this.src.slice(this.pos, this.pos + 2);
        this.pos += 2;
        continue;
      }
      if (ch === "`") {
        out += "`";
        this.pos++;
        break;
      }
      if (ch === "$" && this.src[this.pos + 1] === "{") {
        out += "${";
        this.pos += 2;
        out += this.parseCodeUntil("}");
        if (this.src[this.pos] === "}") {
          out += "}";
          this.pos++;
        }
        continue;
      }
      out += ch;
      this.pos++;
    }
    return out;
  }

  parseJsxElement() {
    this.usedJsx = true;
    this.pos++; // consume '<'
    this.skipWs();

    // Fragment: <>...</>
    if (this.src[this.pos] === ">") {
      this.pos++; // consume '>'
      const children = this.parseJsxChildren("");
      const args = ["__aerocast_react.Fragment", "null", ...children];
      return `__aerocast_react.createElement(${args.join(", ")})`;
    }

    // Tag name (e.g. List, List.Item.Detail, div)
    const nameStart = this.pos;
    while (this.pos < this.len && isJsxNamePart(this.src[this.pos])) {
      this.pos++;
    }
    const tagName = this.src.slice(nameStart, this.pos);
    const tagExpr =
      /^[a-z]/.test(tagName) && !tagName.includes(".")
        ? JSON.stringify(tagName)
        : tagName;

    // Parse attributes
    const propEntries = [];
    let selfClosing = false;

    while (this.pos < this.len) {
      this.skipWs();
      if (this.src[this.pos] === "/" && this.src[this.pos + 1] === ">") {
        selfClosing = true;
        this.pos += 2;
        break;
      }
      if (this.src[this.pos] === ">") {
        this.pos++;
        break;
      }

      // Spread attribute: {...expr}
      if (this.src[this.pos] === "{") {
        this.pos++; // consume '{'
        const expr = this.parseCodeUntil("}").trim();
        if (this.src[this.pos] === "}") this.pos++;
        if (expr.startsWith("...")) {
          propEntries.push(expr);
        }
        continue;
      }

      // Named attribute
      const attrStart = this.pos;
      while (
        this.pos < this.len &&
        (isIdentPart(this.src[this.pos]) || this.src[this.pos] === "-" || this.src[this.pos] === ":")
      ) {
        this.pos++;
      }
      const attrName = this.src.slice(attrStart, this.pos);
      if (!attrName) {
        // Recovery to avoid infinite loop on unexpected character
        this.pos++;
        continue;
      }
      const keyExpr = /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(attrName)
        ? attrName
        : JSON.stringify(attrName);

      this.skipWs();
      if (this.src[this.pos] !== "=") {
        propEntries.push(`${keyExpr}: true`);
        continue;
      }
      this.pos++; // consume '='
      this.skipWs();

      const valCh = this.src[this.pos];
      if (valCh === '"' || valCh === "'") {
        const rawStr = this.readString(valCh);
        const inner = rawStr.slice(1, -1);
        propEntries.push(`${keyExpr}: ${JSON.stringify(decodeEntities(inner))}`);
      } else if (valCh === "{") {
        this.pos++; // consume '{'
        const expr = this.parseCodeUntil("}").trim();
        if (this.src[this.pos] === "}") this.pos++;
        propEntries.push(`${keyExpr}: (${expr || "undefined"})`);
      } else if (valCh === "<") {
        const nested = this.parseJsxElement();
        propEntries.push(`${keyExpr}: ${nested}`);
      }
    }

    const propsExpr =
      propEntries.length === 0 ? "null" : `{ ${propEntries.join(", ")} }`;

    if (selfClosing) {
      return `__aerocast_react.createElement(${tagExpr}, ${propsExpr})`;
    }

    const children = this.parseJsxChildren(tagName);
    const args = [tagExpr, propsExpr, ...children];
    return `__aerocast_react.createElement(${args.join(", ")})`;
  }

  parseJsxChildren(expectedClosingTag) {
    const children = [];

    while (this.pos < this.len) {
      const ch = this.src[this.pos];

      // Closing tag: </Tag> or </>
      if (ch === "<" && this.src[this.pos + 1] === "/") {
        this.pos += 2;
        this.skipWs();
        while (this.pos < this.len && this.src[this.pos] !== ">") {
          this.pos++;
        }
        if (this.src[this.pos] === ">") this.pos++;
        break;
      }

      // Nested JSX element/fragment
      if (ch === "<") {
        children.push(this.parseJsxElement());
        continue;
      }

      // Expression container: {expr}
      if (ch === "{") {
        this.pos++; // consume '{'
        const expr = this.parseCodeUntil("}");
        if (this.src[this.pos] === "}") this.pos++;
        const trimmed = stripOuterComments(expr).trim();
        if (trimmed.length > 0) {
          children.push(`(${trimmed})`);
        }
        continue;
      }

      // Text node until '<' or '{'
      const textStart = this.pos;
      while (this.pos < this.len && this.src[this.pos] !== "<" && this.src[this.pos] !== "{") {
        this.pos++;
      }
      const cleaned = cleanJsxText(this.src.slice(textStart, this.pos));
      if (cleaned.length > 0) {
        children.push(JSON.stringify(cleaned));
      }
    }

    void expectedClosingTag;
    return children;
  }
}

function stripOuterComments(expr) {
  let s = expr.trim();
  while (s.startsWith("/*")) {
    const end = s.indexOf("*/");
    if (end === -1) break;
    s = s.slice(end + 2).trim();
  }
  while (s.endsWith("*/")) {
    const start = s.lastIndexOf("/*");
    if (start === -1) break;
    s = s.slice(0, start).trim();
  }
  return s;
}

/**
 * Lowers simple TypeScript `enum` declarations to plain frozen objects so
 * Node's `stripTypeScriptTypes({ mode: "strip" })` accepts them seamlessly.
 */
function lowerSimpleEnums(source) {
  return source.replace(
    /\b(export\s+)?(const\s+)?enum\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*\{([^}]*)\}/g,
    (_full, exp, _isConst, name, body) => {
      const entries = [];
      let nextNum = 0;
      for (const rawItem of body.split(",")) {
        const item = rawItem.replace(/\/\/.*$/gm, "").replace(/\/\*[\s\S]*?\*\//g, "").trim();
        if (!item) continue;
        const eq = item.indexOf("=");
        if (eq === -1) {
          entries.push(`${item}: ${nextNum}`);
          nextNum++;
        } else {
          const key = item.slice(0, eq).trim();
          const val = item.slice(eq + 1).trim();
          const parsed = Number(val);
          if (Number.isInteger(parsed)) nextNum = parsed + 1;
          entries.push(`${key}: ${val}`);
        }
      }
      return `${exp || ""}const ${name} = { ${entries.join(", ")} };`;
    }
  );
}

/**
 * Fallback lightweight TypeScript type stripper for Node v20 environments
 * without `module.stripTypeScriptTypes`.
 */
function fallbackStripTs(source) {
  let out = source;
  // Remove `import type ...;`
  out = out.replace(/^\s*import\s+type\s+[\s\S]*?;\s*$/gm, "");
  // Remove `export type ...;`
  out = out.replace(/^\s*export\s+type\s+\{[^}]*\}(?:\s+from\s+["'][^"']+["'])?;?\s*$/gm, "");
  // Remove `interface Foo { ... }`
  out = out.replace(/^\s*(?:export\s+)?interface\s+[A-Za-z_$][A-Za-z0-9_$<>,\s]*\{[\s\S]*?^\s*\}/gm, "");
  // Remove single-line `type Foo = ...;`
  out = out.replace(/^\s*(?:export\s+)?type\s+[A-Za-z_$][A-Za-z0-9_$<>,\s]*=[^;]+;\s*$/gm, "");
  // Remove `as Type` assertions (simple identifiers / unions)
  out = out.replace(/\s+as\s+[A-Za-z_$][A-Za-z0-9_$.<>\[\]| ]*(?=[,);}\]\n])/g, "");
  // Remove `satisfies Type`
  out = out.replace(/\s+satisfies\s+[A-Za-z_$][A-Za-z0-9_$.<>\[\]| ]*(?=[,);}\]\n])/g, "");
  // Remove parameter / variable `: Type` annotations (conservative)
  out = out.replace(/([A-Za-z_$][A-Za-z0-9_$]*)\??\s*:\s*(?:string|number|boolean|any|unknown|void|never|null|undefined|object|Record<[^>]+>|Array<[^>]+>|Promise<[^>]+>|[A-Z][A-Za-z0-9_$.<>|\[\] ]*)(?=\s*[,)=;])/g, "$1");
  return out;
}

export function transformJsx(source) {
  const transformer = new JsxTransformer(source);
  const { code, usedJsx } = transformer.transform();
  if (!usedJsx) return code;
  return `import * as __aerocast_react from "react";\n${code}`;
}

export function transformJsxTs(source, filename = "file.tsx") {
  const ext = extname(filename).toLowerCase();
  const isJsx = ext === ".tsx" || ext === ".jsx";
  const isTs = ext === ".ts" || ext === ".tsx";

  let code = isJsx ? transformJsx(source) : source;
  if (!isTs) return code;

  code = lowerSimpleEnums(code);

  if (typeof nodeModule.stripTypeScriptTypes === "function") {
    try {
      return nodeModule.stripTypeScriptTypes(code, { mode: "strip" });
    } catch {
      return fallbackStripTs(code);
    }
  }
  return fallbackStripTs(code);
}

// ============================================================================
// Node.js ESM Loader Hooks (`module.register(new URL("./jsx.mjs", ...))`)
// ============================================================================

const PROBE_EXTS = [
  ".tsx",
  ".ts",
  ".jsx",
  ".js",
  ".mjs",
  "/index.tsx",
  "/index.ts",
  "/index.jsx",
  "/index.js",
  "/index.mjs",
];

export async function resolve(specifier, context, nextResolve) {
  if (VIRTUAL_SPECIFIERS.has(specifier)) {
    return {
      url: SHIM_URL,
      shortCircuit: true,
    };
  }

  // Handle extensionless relative imports inside extensions (e.g. `./utils` -> `./utils.ts`)
  if (
    (specifier.startsWith("./") || specifier.startsWith("../")) &&
    context.parentURL &&
    context.parentURL.startsWith("file:")
  ) {
    const parentDir = dirname(fileURLToPath(context.parentURL));
    const base = resolvePath(parentDir, specifier);
    if (!existsSync(base) || (existsSync(base) && statSync(base).isDirectory())) {
      for (const suffix of PROBE_EXTS) {
        const candidate = base + suffix;
        if (existsSync(candidate) && statSync(candidate).isFile()) {
          return {
            url: pathToFileURL(candidate).href,
            shortCircuit: true,
          };
        }
      }
    }
  }

  return nextResolve(specifier, context);
}

export async function load(url, context, nextLoad) {
  if (url.startsWith("file:")) {
    const pathname = fileURLToPath(url);
    const ext = extname(pathname).toLowerCase();
    if (ext === ".tsx" || ext === ".ts" || ext === ".jsx") {
      const raw = await readFile(pathname, "utf8");
      const transformed = transformJsxTs(raw, pathname);
      return {
        format: "module",
        source: transformed,
        shortCircuit: true,
      };
    }
    if (ext === ".js" && !pathname.includes("/node_modules/")) {
      const raw = await readFile(pathname, "utf8");
      if (/^\s*(?:import|export)\b/m.test(raw)) {
        return {
          format: "module",
          source: raw,
          shortCircuit: true,
        };
      }
    }
  }
  return nextLoad(url, context);
}
