// 这份代码测过没有、安装包编好没有。文件按内容算成编号，测过的、编好的各留一个带编号的附件；编号一样就不再测、不再编，
// 不管是哪个提交、哪个分支。结果写成 <名字>=<值>，交给 $GITHUB_OUTPUT。
//
//   node tools/ci/state.mjs tested        ci.yml：rust、web 两组测试的编号，各测过没有
//   node tools/ci/state.mjs wait-tested   release.yml，推标签时：等到都测过；这份代码的 CI 挂了就报错
//   node tools/ci/state.mjs packages      release.yml：安装包的编号，要不要编，在哪次运行里编好的
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";

const run = (command, ...args) => execFileSync(command, args, { encoding: "utf8", maxBuffer: 1 << 28 }).trim();
const wait = (seconds) => new Promise((resolve) => setTimeout(resolve, seconds * 1000));
// 提示写到标准错误：标准输出是结果
const say = (text) => console.error(text);

/** 问 GitHub。偶尔一次连不上的，隔几秒再问。 */
function ask(path) {
  for (let tries = 1; ; tries++) {
    try {
      return JSON.parse(run("gh", "api", `repos/${process.env.GITHUB_REPOSITORY}/${path}`));
    } catch (error) {
      if (tries === 5) throw error;
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 5000);
    }
  }
}

/** 各用得到哪些文件。`rust` 里后几个是核对三端一致时要读的。 */
const USES = {
  rust: [
    /^(crates|plugins|vendor|assets\/os|\.cargo|\.config|\.github\/actions|tools\/ci)\//,
    /^Cargo\.(toml|lock)$/,
    /^CHANGELOG/,
    /^\.github\/workflows\/(ci|tests)\.yml$/,
    /^web\/(pdf\/|src\/pluginIcons\.ts$)/,
    /\/PluginIcons\.kt$/,
  ],
  web: [
    /^(web|plugins|assets\/os|crates\/fr-(web|front|core)|\.github\/actions|tools\/ci)\//,
    /^Cargo\.(toml|lock)$/,
    /^\.github\/workflows\/ci\.yml$/,
  ],
  // 只改了测试、别的工具的不用重编
  packages: [
    /^(?!.*\/(tests|ui_tests)\/)(crates|plugins|vendor|assets\/os|web|android\/(?!e2e))/,
    /^(\.cargo\/|Cargo\.(toml|lock)$|LICENSE$)/,
    /^tools\/(installer\/|package|third-party|pack-pdf|make-icon)/,
    /^\.github\/workflows\/(release|android)\.yml$/,
  ],
};

/** `group` 的编号。`plain` 把版本号换成什么再算。 */
function key(group, plain = (version) => version) {
  const version = /^version = "(.+)"/m.exec(run("git", "show", "HEAD:Cargo.toml"))[1];
  const hash = createHash("sha256");
  for (const line of run("git", "ls-tree", "-r", "HEAD").split("\n")) {
    const [about, path] = line.split("\t");
    if (!USES[group].some((one) => one.test(path))) continue;
    const text = /^Cargo\.(toml|lock)$/.test(path) && run("git", "show", `HEAD:${path}`);
    hash.update(`${path}\n${text ? text.replaceAll(`"${version}"`, `"${plain(version)}"`) : about}\n`);
  }
  return hash.digest("hex").slice(0, 20);
}

/** 名叫 `name` 的附件在哪次运行里，没有的是 undefined。只认本仓库自己的：外人提的 PR 也能传附件，名字随便起。 */
function kept(name) {
  const { artifacts } = ask(`actions/artifacts?name=${name}&per_page=20`);
  const ours = artifacts.find(
    ({ expired, workflow_run: from }) => !expired && from && from.head_repository_id === from.repository_id,
  );
  return ours?.workflow_run.id;
}

/** 测试的编号不算版本号（是不是预览版算）：发版只改版本号，不用再测一遍。 */
const tests = () =>
  ["rust", "web"].map((group) => [
    group,
    key(group, (version) => (version.includes("-") ? "preview" : "release")),
  ]);
const tested = ([group, key]) => Boolean(kept(`tested-${group}-${key}`));

/** 等 `workflow` 在这个提交上的那次运行跑完，回它；没有的回 undefined。`branch` 只看这个分支推的。 */
async function finished(workflow, branch) {
  // 空的 branch= 一条都查不到
  const from = `head_sha=${run("git", "rev-parse", "HEAD")}&per_page=1${branch ? `&branch=${branch}` : ""}`;
  for (let tries = 0; ; tries++) {
    const [one] = ask(`actions/workflows/${workflow}/runs?${from}`).workflow_runs;
    // 一起推的，列表里可能晚几秒才有
    if (one?.status === "completed" || (!one && tries)) return one;
    if (one) say(`${one.status} ${one.html_url}`);
    await wait(20);
  }
}

const asked = {
  tested() {
    for (const one of tests()) console.log(`${one[0]}=${one[1]}\n${one[0]}_done=${tested(one)}`);
  },

  async "wait-tested"() {
    if (tests().every(tested)) return say("这份代码测过了");
    const ci = await finished("ci.yml");
    if (ci?.conclusion !== "success" && !tests().every(tested)) throw new Error("CI 没过，不发布");
  },

  async packages() {
    const id = key("packages");
    console.log(`key=${id}`);
    const built = () => {
      const [from, ...others] = ["windows", "linux", "android"].map((name) => kept(`${name}-${id}`));
      return others.every(Boolean) && from;
    };
    let from = built();
    // 推标签时 main 上正在编这个提交的，等它编完，比另编一遍快
    if (!from && process.env.GITHUB_REF.startsWith("refs/tags/") && (await finished("release.yml", "main"))) from = built();
    console.log(from ? `build=false\nrun=${from}` : "build=true");
  },
};
await asked[process.argv[2]]();
