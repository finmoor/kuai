// 在 Docker 容器中运行：每次一个新容器，用完就删。
"use strict";

const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");

const { codes, dataDir, fail, run, serve, settings } = require("./kuai.js");
const { choices, command, engine, extras, gone, named, options, passwd, trouble } = require("./docker.js");

/** 查过里面有要运行的程序的：镜像、挂载、程序都一样就不再查 */
const checked = new Set();

/** 运行一次 docker。`fine` 说的不成也算（没有这个容器）。 */
async function docker(args, { signal, fine = () => false, timeout = 50_000 }) {
  const name = settings.command || "docker";
  let said;
  try {
    said = await run(name, args, { signal, timeout });
  } catch (err) {
    if (err.code !== codes.MISSING) throw err;
    throw fail(`未找到 ${name} 命令，请先安装 Docker 或 Podman`, { code: codes.MISSING, en: `The ${name} command was not found. Install Docker or Podman first` });
  }
  if (said.code !== 0 && !fine(said)) throw trouble(said.stderr, said.code);
  return said;
}

/** 容器里的用户表放在插件的数据目录里，各个容器共用。 */
function usersFile(who) {
  const file = path.join(dataDir(), "passwd");
  const text = passwd(who);
  if (!fs.existsSync(file) || fs.readFileSync(file, "utf8") !== text) {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, text);
  }
  return file;
}

/** 镜像（`id` 是它这一版）在本机的，查里面有没有要运行的程序：不查的话只在终端里闪一行 docker 的报错。 */
async function check(program, image, id, more, signal) {
  const key = crypto.createHash("sha256").update(JSON.stringify([program, id, more])).digest("hex");
  if (checked.has(key)) return;
  const script = ["--entrypoint=sh", image, "-c", 'command -v -- "$1" >/dev/null || exit 1', "sh", program];
  const { code, stderr } = await docker(["run", "--rm", ...more, ...script], { signal, fine: () => true });
  // 125 是 docker 没起来（网络、上限写得不对），126、127 是镜像里没有 sh：没法查，直接起
  if (code === 125) throw trouble(stderr, code);
  if (code === 1) {
    throw fail(`镜像 ${image} 中没有 ${program}`, { code: codes.MISSING, en: `${program} was not found in the image ${image}` });
  }
  if (code === 0) checked.add(key);
}

/** 运行 Kuai 的用户。用户表里没有的（目录服务的账号）照进程的。 */
function me() {
  const home = os.homedir();
  try {
    const { uid, gid, username: name } = os.userInfo();
    return { uid, gid, home, name };
  } catch {
    return { uid: process.getuid(), gid: process.getgid(), home, name: "user" };
  }
}

async function wrap(ask, { signal }) {
  const who = me();
  const { file, stdout } = await docker(["info", "--format", "{{json .}}"], { signal });
  const { image, mounts = "" } = ask.values;
  const missing = extras(mounts, who.home).find((one) => !fs.existsSync(one.path));
  if (missing) throw fail(`要挂载的 ${missing.path} 不存在`, { code: codes.MISSING, en: `${missing.path} to mount does not exist` });

  const more = options(ask, { engine: engine(stdout), who, users: usersFile(who) });
  const found = await docker(["image", "inspect", "--format", "{{.Id}}", image], { signal, fine: ({ stderr }) => gone(stderr) });
  // 没有的由 `docker run` 下载，进度在终端里
  if (found.code === 0) await check(ask.argv[0], image, found.stdout.trim(), more, signal);
  return { argv: command(file, ask, more), label: image };
}

/** 平常程序退出时容器就删了；终端被关掉、常驻进程被结束的，容器还在跑。 */
async function done({ key }, { signal }) {
  const fine = ({ stderr }) => gone(stderr);
  const { code } = await docker(["stop", "-t", "3", named(key)], { signal, fine });
  if (code === 0) await docker(["rm", "--force", named(key)], { signal, fine });
  return {};
}

/** 本机的镜像、网络。 */
async function listed({ field, query }, { signal }) {
  const args = {
    image: ["image", "ls", "--format", "{{.Repository}}:{{.Tag}}\t{{.Size}}"],
    network: ["network", "ls", "--format", "{{.Name}}\t{{.Driver}}"],
  }[field];
  const { stdout } = await docker(args, { signal });
  return { options: choices(stdout, query) };
}

serve({ "runner.wrap": wrap, "runner.done": done, "field.options": listed });
