import { defineConfig, type Plugin } from "vite";
import preact from "@preact/preset-vite";
import fs from "node:fs";
import path from "node:path";

const root = path.dirname(new URL(import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1"));

/** 源码里 `t("…")`、`tf("…")`、`tk("…")` 用到的句子。 */
function used(dir: string, found = new Set<string>()): Set<string> {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name !== "core") used(full, found);
      continue;
    }
    if (!/\.tsx?$/.test(entry.name)) continue;
    const text = fs.readFileSync(full, "utf8");
    for (const hit of text.matchAll(/\b(?:tf?|tk)\(\s*"((?:[^"\\]|\\.)*)"/g)) {
      found.add(JSON.parse(`"${hit[1]}"`));
    }
  }
  return found;
}

/**
 * 界面文字的英文：中文原文是键，译文和桌面端共用 `crates/fr-core/locales/en.json`，只带网页用到的。
 * 打包时缺译文就报错（开发时只提醒）。
 */
function english(): Plugin {
  const id = "virtual:english";
  let building = false;
  return {
    name: "kuai-english",
    configResolved(config) {
      building = config.command === "build";
    },
    resolveId: (source) => (source === id ? "\0" + id : null),
    load(loaded) {
      if (loaded !== "\0" + id) return null;
      const all = JSON.parse(
        fs.readFileSync(path.join(root, "../crates/fr-core/locales/en.json"), "utf8"),
      ) as Record<string, string>;
      const table: Record<string, string> = {};
      const missing: string[] = [];
      for (const text of used(path.join(root, "src"))) {
        if (text in all) table[text] = all[text];
        else missing.push(text);
      }
      if (missing.length > 0) {
        const list = missing.map((text) => `  ${JSON.stringify(text)}`).join("\n");
        const message = `en.json 里没有这些句子的英文：\n${list}`;
        if (building) this.error(message);
        else this.warn(message);
      }
      return `export default ${JSON.stringify(table)};`;
    },
  };
}

// 开发时把接口转给本机的 kuaid（先 `kuai web enable`）。网关核对来源，转过去时写成它自己的地址。
const gateway = process.env.KUAI_WEB ?? "http://127.0.0.1:5824";
const forward = {
  target: gateway,
  changeOrigin: true,
  headers: { origin: gateway },
};

// 版本号跟着工作区（kuaid、电脑版同一个）
const cargo = fs.readFileSync(path.join(root, "../Cargo.toml"), "utf8");
const version = /^version = "([^"]+)"/m.exec(cargo)?.[1] ?? "0.0.0";

export default defineConfig({
  plugins: [preact(), english()],
  define: { __VERSION__: JSON.stringify(version) },
  build: {
    target: "es2022",
    // 核心（WebAssembly）单独一个文件，别的合在一起
    assetsInlineLimit: 0,
    chunkSizeWarningLimit: 4096,
  },
  server: {
    proxy: {
      "/api": forward,
      "/ws": { ...forward, ws: true },
      "/plugin-view": { ...forward, ws: true },
    },
  },
});
