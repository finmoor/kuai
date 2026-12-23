// 和 docker 命令打交道的那几样，不起程序，单独测。
"use strict";

const path = require("node:path");

const { codes, fail } = require("./kuai.js");

const named = (key) => `kuai-${key}`;

/** `docker info` 说的：不用 root 运行没有、是不是 Podman、要不要管 SELinux。 */
function engine(text) {
  const info = JSON.parse(text);
  if (info.host) {
    const { rootless = false, selinuxEnabled: selinux = false } = info.host.security ?? {};
    return { podman: true, rootless, selinux };
  }
  const security = (info.SecurityOptions ?? []).join();
  return { podman: false, rootless: /name=rootless/.test(security), selinux: /name=selinux/.test(security) };
}

/** 问 docker 不成的：能说清怎么办的说清，别的照原话。 */
function trouble(stderr, code) {
  // 后面接着的是用法
  const said = stderr.trim().split(/\n\s*\n/)[0].replace(/^docker: /, "");
  if (/permission denied/i.test(said)) {
    return fail("当前用户没有使用 Docker 的权限。请将用户加入 docker 组，重新登录后重启 Kuai 的常驻进程", {
      code: codes.DENIED,
      en: "The current user is not allowed to use Docker. Add it to the docker group, log in again and restart the Kuai daemon",
    });
  }
  if (/cannot connect to the docker daemon|failed to connect to the docker api|is the docker daemon running/i.test(said)) {
    return fail("Docker 未运行，请先启动 Docker 服务", { en: "Docker is not running. Start the Docker service first" });
  }
  return fail(said || `docker 的退出码是 ${code}`, said ? {} : { en: `docker exited with code ${code}` });
}

/** 没有这个容器、镜像。 */
const gone = (stderr) => /no such (container|image|object)|no container with (name|id)|image not known|already in progress/i.test(stderr);

/** 「额外的挂载」那一格：`~/.npm, /srv/data:ro, /srv/tools:/opt/tools`。 */
function extras(text, home) {
  const full = (one) => (one === "~" || one.startsWith("~/") ? path.posix.join(home, one.slice(1)) : one);
  return text
    .split(/[,\n]/)
    .map((one) => one.trim())
    .filter(Boolean)
    .map((one) => {
      const parts = one.split(":").map((part) => part.trim());
      const mode = /^(ro|rw)$/.test(parts.at(-1)) ? parts.pop() : "rw";
      const [from, to = from] = parts.map(full);
      if (parts.length > 2 || ![from, to].every((dir) => dir?.startsWith("/"))) {
        throw fail(`挂载 ${one} 的写法不正确，应为 主机路径、主机路径:容器路径，只读加 :ro`, {
          code: codes.BAD_PARAMS,
          en: `Invalid mount ${one}. Use host or host:container, with :ro for read-only`,
        });
      }
      return { path: from, to, mode };
    });
}

/** `--mount` 的一条。各项是 CSV 的一格，路径里有逗号、引号的要包起来。 */
function mount({ path: from, to = from, mode }) {
  const cell = (text) => (/[",]/.test(text) ? `"${text.replaceAll('"', '""')}"` : text);
  return ["--mount", ["type=bind", cell(`src=${from}`), cell(`dst=${to}`), ...(mode === "ro" ? ["readonly"] : [])].join()];
}

const inside = (dir, top) => dir === top || dir.startsWith(`${top.replace(/\/$/, "")}/`);

/**
 * 要给的空目录：主目录，和它到各个挂载之间的那几层。不给的话由 docker 建，是 root 的，里面的程序写不了。主目录已经
 * 带进去了的不用。
 */
function blanks(home, targets) {
  if (targets.some((dir) => inside(home, dir))) return [];
  const all = new Set([home]);
  for (const target of targets.filter((dir) => inside(dir, home))) {
    for (let dir = path.posix.dirname(target); dir !== home; dir = path.posix.dirname(dir)) {
      if (!targets.some((other) => inside(dir, other))) all.add(dir);
    }
  }
  return [...all].sort();
}

/**
 * `docker run` 的参数，镜像以前的那些。`who` 是用户（`{uid, gid, home}`），`users` 是给容器看的用户表放在哪。
 *
 * 里外同一个用户、同一个主目录：主目录是空的、能写的，要带进去的一样样挂在里面。
 */
function options({ values = {}, env = {}, cwd, mounts = [] }, { engine: { podman, rootless, selinux }, who, users }) {
  // 不用 root 运行的 Docker 里，容器的 root 就是主机上的这个用户
  const [uid, gid] = rootless && !podman ? [0, 0] : [who.uid, who.gid];
  const all = [...mounts, ...extras(values.mounts ?? "", who.home)];
  // Podman 不认 uid、gid，是 root 的，只能谁都写得了
  const owned = podman ? "mode=1777" : `mode=0700,uid=${uid},gid=${gid}`;
  // root 的主目录在镜像里就有
  const own = who.uid === 0 ? [] : blanks(who.home, all.map(({ path: from, to = from }) => to));
  return [
    "--init",
    `--user=${uid}:${gid}`,
    ...(rootless && podman ? ["--userns=keep-id"] : []),
    // 不改主机上文件的 SELinux 标签
    ...(selinux ? ["--security-opt=label=disable"] : []),
    `--workdir=${cwd}`,
    ...(values.network ? [`--network=${values.network}`] : []),
    ...(values.memory ? [`--memory=${values.memory}`] : []),
    ...(values.cpus ? [`--cpus=${values.cpus}`] : []),
    ...own.map((dir) => `--tmpfs=${dir}:exec,${owned}`),
    ...(users && !podman ? mount({ path: users, to: "/etc/passwd", mode: "ro" }) : []),
    ...all.flatMap(mount),
    // 只写名字：值由 docker 从自己的环境里取，不出现在命令行里
    ...Object.keys(env).map((name) => `--env=${name}`),
    `--env=HOME=${who.home}`,
    "--env=LANG=C.UTF-8",
  ];
}

/** 容器里的用户表：查自己是谁的程序（Node.js 的 `os.userInfo`）在没有这个用户的镜像里会报错。 */
function passwd({ uid, gid, home, name }) {
  const root = "root:x:0:0:root:/root:/bin/sh\n";
  return uid === 0 ? root : `${root}${name}:x:${uid}:${gid}:${name}:${home}:/bin/sh\n`;
}

/** 在终端里运行的那一条。程序和参数在最后：第一句话接在后面就是它的参数。 */
function command(docker, { key, values, argv, tty }, more) {
  return [
    docker,
    "run",
    "--rm",
    "--interactive",
    // 默认的 Ctrl+P 会被 docker 扣下
    ...(tty ? ["--tty", "--detach-keys=ctrl-^,ctrl-@", "--env=TERM", "--env=COLORTERM"] : []),
    `--name=${named(key)}`,
    "--label=kuai.runner=docker-runner",
    ...more,
    // 镜像自己的入口不要：运行的就是 argv
    "--entrypoint=",
    values.image,
    ...argv,
  ];
}

/** 名字里有 `query` 的镜像、网络，一行一个 `名字\t说明`。 */
function choices(text, query = "") {
  const wanted = query.toLowerCase();
  const rows = text.split("\n").map((line) => line.trim().split("\t"));
  const seen = new Set();
  return rows
    .filter(([name]) => name && !name.includes("<none>") && name.toLowerCase().includes(wanted) && !seen.has(name) && seen.add(name))
    .map(([value, detail]) => (detail ? { value, detail } : { value }));
}

module.exports = { choices, command, engine, extras, gone, mount, named, options, passwd, trouble };
