// 从头打包网页端：核心编成 WebAssembly，界面打包、压缩，产物在 web/dist（编 kuaid 时带进去）。
// 打包脚本（tools/package.ps1、tools/package-linux.sh）和 CI 都调它。用法：node web/scripts/all.mjs
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const web = path.dirname(path.dirname(fileURLToPath(import.meta.url)));

function fail(message) {
  console.error(`网页打包失败：${message}`);
  process.exit(1);
}

function output(command, args) {
  try {
    return execFileSync(command, args, { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
  } catch {
    return null;
  }
}

function run(command, args) {
  // npm 在 Windows 上是 .cmd，要经 shell 才起得来（参数都是写死的，拼成一条命令给 shell）
  const line = `${command} ${args.join(" ")}`;
  const result = spawnSync(line, { cwd: web, stdio: "inherit", shell: true });
  if (result.status !== 0) fail(line);
}

const targets = output("rustup", ["target", "list", "--installed"]);
if (targets !== null && !targets.split(/\r?\n/).includes("wasm32-unknown-unknown")) {
  fail("先运行 rustup target add wasm32-unknown-unknown");
}

// 命令行工具的版本要和核心用的 wasm-bindgen 一字不差（crates/fr-web/Cargo.toml 里钉死的）
const manifest = fs.readFileSync(path.join(web, "../crates/fr-web/Cargo.toml"), "utf8");
const wanted = /^wasm-bindgen = "=([\d.]+)"/m.exec(manifest)?.[1];
if (!wanted) fail("crates/fr-web/Cargo.toml 里没找到 wasm-bindgen 的版本");
const have = /wasm-bindgen ([\d.]+)/.exec(output("wasm-bindgen", ["--version"]) ?? "")?.[1];
if (have !== wanted) {
  fail(
    `要 wasm-bindgen ${wanted}（现在${have ? `是 ${have}` : "没装"}）。` +
      `先运行 cargo install wasm-bindgen-cli --version ${wanted} --locked`,
  );
}

if (!fs.existsSync(path.join(web, "node_modules")) || process.env.CI) run("npm", ["ci"]);
run("npm", ["run", "core"]);
run("npm", ["test"]);
run("npm", ["run", "build"]);
