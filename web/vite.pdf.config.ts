// 看 PDF 的那一页（pdf/），打包到 dist/pdf：网页版放在 iframe 里，电脑版编进程序（fr-ui 的 build.rs）。地址都是相对的。
import { defineConfig, type Plugin } from "vite";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.dirname(fileURLToPath(import.meta.url));
const lib = path.join(root, "node_modules/pdfjs-dist");

/** pdf.js 用到才去取的：字符表、标准字体、几种图的解码。这一页的地址 → pdf.js 里的文件。 */
function extras(): Map<string, string> {
  const files = new Map<string, string>();
  const take = (from: string, to: string, wanted: (name: string) => boolean) => {
    for (const name of fs.readdirSync(path.join(lib, from))) if (wanted(name)) files.set(`${to}/${name}`, path.join(lib, from, name));
  };
  // PDF 里写不到 UTF-8、UTF-32 的那几份
  take("cmaps", "cmaps", (name) => !/UTF(8|32)/.test(name));
  // Liberation 顶替的是 Arial，各个系统都有差不多的
  take("standard_fonts", "fonts", (name) => /FOXIT|Foxit/.test(name));
  take("wasm", "wasm", (name) => /^(jbig2|openjpeg|qcms_bg)\.wasm$/.test(name) || /^LICENSE_(?!.*QUICKJS)/.test(name));
  files.set("LICENSE", path.join(lib, "LICENSE"));
  return files;
}

/** 打包时一起放进去；开发时照着给（主界面的 vite.config.ts 也用它）。 */
export function pdfExtras(): Plugin {
  return {
    name: "kuai-pdf-extras",
    configureServer(server) {
      const files = extras();
      server.middlewares.use((request, response, next) => {
        const file = files.get((request.url ?? "").split("?")[0].replace(/^\/pdf\//, ""));
        if (!file) return next();
        response.end(fs.readFileSync(file));
      });
    },
    generateBundle() {
      for (const [name, file] of extras()) this.emitFile({ type: "asset", fileName: name, source: fs.readFileSync(file) });
    },
  };
}

export default defineConfig({
  root: path.join(root, "pdf"),
  base: "./",
  plugins: [pdfExtras()],
  build: {
    target: "es2022",
    outDir: path.join(root, "dist/pdf"),
    emptyOutDir: true,
    assetsInlineLimit: 0,
    chunkSizeWarningLimit: 4096,
  },
});
