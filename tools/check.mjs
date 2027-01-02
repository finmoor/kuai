// 改完在本机跑一下：照改了哪里挑测试，一般一分钟上下。全套由 CI 跑，不用在本机跑完再推。
//
//   node tools/check.mjs              和 main 比，改到的（没提交的也算）
//   node tools/check.mjs 休眠 归档    名字里有这些字的测试
//   node tools/check.mjs all          全套（约十分钟；偶尔挂的自动重跑，列在最后）
//
// 要先装 cargo-nextest（https://nexte.st）。
import { execFileSync, spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { availableParallelism } from "node:os";
import { dirname } from "node:path";

const windows = process.platform === "win32";
const git = (...args) =>
  execFileSync("git", ["-c", "core.quotepath=off", ...args], { encoding: "utf8" }).split("\n").filter(Boolean);
process.chdir(git("rev-parse", "--show-toplevel")[0]);

// 没有窗口的进程，Windows 会放到能效核上，慢好几倍
if (windows) {
  const args = ["-NoProfile", "-File", "tools/fast.ps1", "-Root", String(process.pid)];
  spawn("pwsh", args, { stdio: "ignore", windowsHide: true }).on("error", () => {}).unref();
}

const words = process.argv.slice(2);
const all = words[0] === "all";
const [base] = git("merge-base", "origin/main", "HEAD");
const changed = words.length
  ? []
  : [...git("diff", "--name-only", base), ...git("ls-files", "--others", "--exclude-standard")].filter((path) =>
      existsSync(path),
    );
const touched = (...starts) => all || changed.some((path) => starts.some((start) => path.startsWith(start)));

/** 这个文件是哪个包的：{ name, rest }，rest 是包里的路径。 */
function owner(path) {
  for (let dir = dirname(path); dir !== "."; dir = dirname(dir)) {
    if (!existsSync(`${dir}/Cargo.toml`)) continue;
    const name = /^name = "(.+)"/m.exec(readFileSync(`${dir}/Cargo.toml`, "utf8"))?.[1];
    return name && { name, rest: path.slice(dir.length + 1) };
  }
}

/** 这个文件里改到的函数，不管是不是测试：不是的挑不出东西。 */
function functions(path) {
  const lines = readFileSync(path, "utf8").split("\n");
  const names = git("diff", "-U0", base, "--", path).map((line) => {
    let at = Number(/^@@ .*\+(\d+)/.exec(line)?.[1] ?? 0);
    while (at > 0 && !/^(async )?fn /.test(lines[at - 1] ?? "")) at--;
    return at > 0 && /fn ([^\s(<]+)/.exec(lines[at - 1])[1];
  });
  return [...new Set(names)].filter(Boolean);
}

/** 改了这个文件要跑哪些测试（nextest 的挑选式子）。测试多的两个包只跑同一块的，别的整包跑。 */
function pick(path) {
  const { name, rest } = owner(path) ?? {};
  if (!name) return [];
  if (!["kuaid", "fr-app"].includes(name)) return [`package(=${name})`];
  const [, parts] = /^(?:src|tests)\/(.+)\.rs$/.exec(rest) ?? [];
  if (!parts) return [];
  const [first, second] = parts.split("/");
  // 几千行的大文件（tests/plugins.rs、ui_tests.rs）只跑改到的那几条
  const shared = rest.startsWith("tests/") || first === "ui_tests";
  if (shared && !second) return functions(path).map((one) => `package(=${name}) & test(${one})`);
  const area = shared ? second : first.replace(/_(page|win)$/, "");
  return [`package(=${name}) & test(/^(ui_tests::)?${area}/)`];
}

// 文档、译文、清单和代码对得上的测试：多半在别的包里，照改到的文件挑不着。都很快，每次都跑
const matching = [
  "package(=fr-plugin) & binary(docs)",
  "package(=fr-core) & (binary(changelog) | test(/i18n|图标三端都有|用到的字都给了/))",
  "package(=kuaid) & test(/文档里的命令都认得|同名插件对得上|时限表和代码一样|都声明了会用到什么/)",
];

const jobs = [];
function run(name, command, args, quiet) {
  const began = Date.now();
  const child = spawn(command, args, {
    // 在 Kuai、Claude Code 的会话里带着它们的变量，测试的结果不一样
    env: Object.fromEntries(
      Object.entries(process.env).filter(([key]) => !/^(CLAUDE|ANTHROPIC|KUAI|FR_|AI_AGENT)/.test(key)),
    ),
    shell: windows && command === "npm",
    windowsHide: true,
  });
  let out = "";
  for (const stream of [child.stdout, child.stderr]) stream.on("data", (data) => (out += data));
  child.on("error", (error) => (out += error.message));
  const done = new Promise((resolve) => child.on("close", (code) => resolve(code === 0)));
  jobs.push(
    done.then((ok) => {
      if (!ok || !quiet) console.log(`${ok ? "过" : "挂"}  ${name}，${Math.round((Date.now() - began) / 1000)} 秒`);
      if (!ok) console.log(out.split("\n").slice(-200).join("\n"));
      return ok;
    }),
  );
}

// 一个包一个进程：一起交给 rustfmt 的话，它一个个文件挨着来
const sources = all ? git("ls-files", "*/Cargo.toml") : changed.filter((path) => path.endsWith(".rs"));
for (const name of new Set(sources.map((path) => owner(path)?.name).filter(Boolean)))
  run(`排版 ${name}`, "cargo", ["fmt", "-p", name, "--check"], true);

const picked = words.length ? words.map((word) => `test(${word})`) : [...new Set(changed.flatMap(pick))];
if (!words.length && touched("crates/", "plugins/", "CHANGELOG")) picked.push(...matching);
if (all || picked.length) {
  // 多半在等别的进程，不占处理器：同时跑的比核数多些
  const threads = String(Math.ceil(availableParallelism() * 1.25));
  const args = ["nextest", "run", "--workspace", "--no-tests", "pass", "--test-threads", threads];
  if (!all) console.log(`测试：\n  ${picked.join("\n  ")}`);
  run("测试", "cargo", [...args, ...(all ? ["--profile", "ci"] : ["-E", picked.join(" | ")])]);
}
if (touched("web/")) {
  // 新的工作树里还没装依赖、没编过核心
  const npm = (...args) => execFileSync("npm", ["--prefix", "web", ...args], { stdio: "ignore", shell: windows });
  if (!existsSync("web/node_modules")) npm("ci");
  if (!existsSync("web/src/core")) npm("run", "core");
  run("网页的类型", "npm", ["--prefix", "web", "run", "check"]);
  run("网页的测试", "npm", ["--prefix", "web", "test"]);
}
if (touched("plugins/sdk/", "plugins/official")) {
  const tests = git("ls-files", "--recurse-submodules", "plugins/sdk/test.js", "plugins/official/plugins/*/test.js");
  run("插件的测试", "node", ["--test", ...tests]);
}
if (!jobs.length) console.log("没有要跑的");
process.exitCode = (await Promise.all(jobs)).every(Boolean) ? 0 : 1;
