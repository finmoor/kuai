// 代码着色：用 highlight.js（常用语言那一套），用到时才加载。给一段连着的行，回每行的片段。
import type { HLJSApi } from "highlight.js";

/** 一行里的一段：文字，和它是什么（`keyword`、`string`…，没有的是空的）。 */
export type Token = [text: string, kind: string];

/** 一次着色最多这么多字：再大的不着色，免得卡住页面。 */
const MAX_CHARS = 400_000;

/** 后缀认语言。没列的不着色。 */
const BY_EXT: Record<string, string> = {
  ts: "typescript", tsx: "typescript", mts: "typescript", cts: "typescript",
  js: "javascript", jsx: "javascript", mjs: "javascript", cjs: "javascript",
  rs: "rust", py: "python", pyi: "python", go: "go", java: "java", kt: "kotlin", kts: "kotlin",
  c: "c", h: "c", cc: "cpp", cpp: "cpp", cxx: "cpp", hpp: "cpp", hh: "cpp", cs: "csharp",
  m: "objectivec", mm: "objectivec", swift: "swift", rb: "ruby", php: "php", pl: "perl", lua: "lua", r: "r",
  sh: "bash", bash: "bash", zsh: "bash", sql: "sql", graphql: "graphql", gql: "graphql",
  json: "json", jsonc: "json", yml: "yaml", yaml: "yaml", toml: "ini", ini: "ini", cfg: "ini", conf: "ini",
  html: "xml", htm: "xml", xml: "xml", svg: "xml", vue: "xml", xaml: "xml", plist: "xml",
  css: "css", scss: "scss", less: "less", md: "markdown", markdown: "markdown", vb: "vbnet", wat: "wasm",
  diff: "diff", patch: "diff",
};

const BY_NAME: Record<string, string> = {
  makefile: "makefile", gnumakefile: "makefile", ".bashrc": "bash", ".zshrc": "bash", ".profile": "bash",
  ".gitconfig": "ini", ".editorconfig": "ini",
};

/** 这个文件按哪种语言着色；认不出是 null。 */
export function languageOf(path: string): string | null {
  const name = path.slice(path.lastIndexOf("/") + 1).toLowerCase();
  if (BY_NAME[name]) return BY_NAME[name];
  const dot = name.lastIndexOf(".");
  return dot < 0 ? null : (BY_EXT[name.slice(dot + 1)] ?? null);
}

let loading: Promise<HLJSApi> | null = null;

function library(): Promise<HLJSApi> {
  loading ??= import("highlight.js/lib/common").then((module) => module.default);
  return loading;
}

const ENTITY: Record<string, string> = { "&amp;": "&", "&lt;": "<", "&gt;": ">", "&quot;": '"', "&#x27;": "'" };

/** highlight.js 出的 HTML（只有 span 和转义过的字）拆成一行行的片段；嵌着的取最里面那层。 */
function split(html: string): Token[][] {
  const lines: Token[][] = [[]];
  const stack: string[] = [];
  for (const found of html.matchAll(/<span class="([^"]*)">|<\/span>|[^<]+/g)) {
    if (found[1] !== undefined) {
      // `hljs-title function_` 取 `title`；嵌进来的另一种语言（`language-xml`）不算
      const first = found[1].split(" ")[0];
      stack.push(first.startsWith("hljs-") ? first.slice(5) : "");
    } else if (found[0] === "</span>") {
      stack.pop();
    } else {
      const kind = stack[stack.length - 1] ?? "";
      const text = found[0].replace(/&(?:amp|lt|gt|quot|#x27);/g, (entity) => ENTITY[entity]);
      text.split("\n").forEach((part, index) => {
        if (index > 0) lines.push([]);
        if (part) lines[lines.length - 1].push([part, kind]);
      });
    }
  }
  return lines;
}

/** 给 `lines`（连着的几行，不带换行）着色，回的和它一一对着；不认识的语言、太大的回 null。 */
export async function paint(language: string, lines: string[]): Promise<Token[][] | null> {
  const text = lines.join("\n");
  if (text.length > MAX_CHARS) return null;
  try {
    const hljs = await library();
    if (!hljs.getLanguage(language)) return null;
    const out = split(hljs.highlight(text, { language, ignoreIllegals: true }).value);
    return out.length === lines.length ? out : null;
  } catch {
    return null;
  }
}
