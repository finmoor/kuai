// 只打包看 PDF 的那一页（web/pdf），产物在 web/dist/pdf，编界面程序时带进去（crates/fr-ui/build.rs）。只要 Node，不用
// Rust 和 wasm-bindgen；整个网页端见 web/scripts/all.mjs。打包脚本和发版都在编界面程序之前调它。
//
// 打包过、之后没改过的不重打：产物的修改时间一变，界面的几个包都要重编。用法：node tools/pack-pdf.mjs
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const web = path.join(path.dirname(path.dirname(fileURLToPath(import.meta.url))), "web");
const pages = ["index.html", "index.html.gz"].map((name) => path.join(web, "dist/pdf", name));

/** 这个文件，或这个目录里最后改过的那个，是什么时候改的。 */
function changed(file) {
  const stat = fs.statSync(file);
  if (!stat.isDirectory()) return stat.mtimeMs;
  return Math.max(0, ...fs.readdirSync(file).map((name) => changed(path.join(file, name))));
}

function run(line) {
  // npm、npx 在 Windows 上是 .cmd，要经 shell 才起得来
  const result = spawnSync(line, { cwd: web, stdio: "inherit", shell: true });
  if (result.status === 0) return;
  console.error(`看 PDF 的那一页打包失败：${line}`);
  process.exit(1);
}

const made = pages.find((page) => fs.existsSync(page));
const sources = ["pdf", "vite.pdf.config.ts", "package-lock.json"].map((name) => changed(path.join(web, name)));
if (made && changed(made) >= Math.max(...sources)) {
  console.log("web/dist/pdf 是新的，不重打");
  process.exit(0);
}
// 装过以后锁文件又变了的（加了依赖）重装
const installed = path.join(web, "node_modules/.package-lock.json");
const stale = !fs.existsSync(installed) || changed(installed) < changed(path.join(web, "package-lock.json"));
if (stale || process.env.CI) run("npm ci");
run("npx vite build -c vite.pdf.config.ts");
run("node scripts/pack.mjs");
if (!pages.some((page) => fs.existsSync(page))) {
  console.error("打包完没有 web/dist/pdf/index.html");
  process.exit(1);
}
