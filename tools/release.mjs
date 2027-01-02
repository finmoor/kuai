// 发版：打标签推上去，剩下的由 .github/workflows/release.yml 做。main 上的版本号总是下一个还没发的预览版，推 main
// 时安装包就编好了，所以发预览版只要一两分钟；正式版的版本号不一样，要当场编，十几分钟。CI 没过的不发布。
// 推完就行，不用等着看。
//
//   node tools/release.mjs             预览版：发现在这个版本号，再往后挪一个
//   node tools/release.mjs 3.6.0       正式版：两份更新记录的「未发布」也换成这个版本号，下一个是 3.7.0-preview.1
//   --dry-run                          只看版本号和发布说明，什么都不改
//   --trailer <一行>                   加在提交说明末尾
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const run = (command, ...args) =>
  execFileSync(command, args, { encoding: "utf8", stdio: ["ignore", "pipe", "inherit"] }).trim();
const git = (...args) => run("git", ...args);
process.chdir(git("rev-parse", "--show-toplevel"));

const args = process.argv.slice(2);
const dry = args.includes("--dry-run");
const at = args.indexOf("--trailer");
const trailer = at < 0 ? [] : args.splice(at, 2);

const now = () => /^version = "(.+)"/m.exec(readFileSync("Cargo.toml", "utf8"))[1];
const tagged = (version) => git("tag", "--list", `v${version}`) !== "";

/** 3.6.0-preview.13 → 3.6.0-preview.14，3.6.0 → 3.7.0-preview.1。 */
function following(version) {
  const [, major, minor, patch, preview] = /^(\d+)\.(\d+)\.(\d+)(?:-preview\.(\d+))?$/.exec(version);
  return preview ? `${major}.${minor}.${patch}-preview.${+preview + 1}` : `${major}.${+minor + 1}.0-preview.1`;
}

function replace(file, from, to) {
  const text = readFileSync(file, "utf8");
  if (!text.includes(from)) throw new Error(`${file} 里没有「${from}」`);
  writeFileSync(file, text.replace(from, to));
}

function setVersion(version) {
  replace("Cargo.toml", `version = "${now()}"`, `version = "${version}"`);
  run("cargo", "update", "--workspace", "--offline", "--quiet");
}

git("fetch", "-q", "--tags", "origin");
if (!dry && git("status", "--porcelain")) throw new Error("有没提交的改动");
if (!dry && git("rev-parse", "HEAD") !== git("rev-parse", "origin/main")) throw new Error("不是 origin/main 最新的");

const old = now();
const version = args.find((arg) => /^\d/.test(arg)) ?? (tagged(old) || !old.includes("-") ? following(old) : old);
if (tagged(version)) throw new Error(`v${version} 已经有了`);
// 上次发完挪版本号的那个提交，推上去不跑流程，在它上面打的标签也不跑
if (version === old && git("log", "-1", "--format=%s").includes("[skip ci]")) throw new Error("上次发版以后没有新提交");
const stable = !version.includes("-");

const files = ["Cargo.toml", "Cargo.lock", "CHANGELOG.md", "CHANGELOG.zh-CN.md"];
const before = files.map((file) => [file, readFileSync(file)]);
try {
  if (version !== old) setVersion(version);
  if (stable) {
    replace("CHANGELOG.md", "## Unreleased", `## ${version}`);
    replace("CHANGELOG.zh-CN.md", "## 未发布", `## ${version}`);
  }
  const notes = (...more) => run("pwsh", "-NoProfile", "-File", "tools/release-notes.ps1", version, ...more);
  console.log(`发布 ${version}\n\n${notes()}\n\n${notes("-Chinese")}\n`);
} finally {
  if (dry) for (const [file, text] of before) writeFileSync(file, text);
}
if (!dry) {
  if (version !== old) git("commit", "-qam", `Release ${version}`, ...trailer);
  git("tag", ...(stable ? ["-a", `v${version}`, "-m", `Kuai ${version}`] : [`v${version}`]));
  git("push", "-q", "--atomic", "origin", "HEAD:main", `v${version}`);
  // 分开推、不跑流程：一起推的话，main 上正在给这一版编的安装包会被停掉
  const next = following(version);
  setVersion(next);
  git("commit", "-qam", `Start ${next} [skip ci]`, ...trailer);
  git("push", "-q", "origin", "HEAD:main");
  console.log(`v${version} 推上去了，编好、测过就发布：gh run list --workflow release.yml；main 现在是 ${next}`);
}
