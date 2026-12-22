// 和 docker 命令打交道的那几样，不起程序，单独测。
"use strict";

/** `docker` 后面、子命令前面的：用哪个上下文。 */
function base({ context }) {
  return context ? ["--context", context] : [];
}

/** 没指定 shell 时：Linux 里有 bash 用 bash。 */
const AUTO = {
  linux: ["sh", "-c", "command -v bash >/dev/null 2>&1 && exec bash || exec sh"],
  windows: ["cmd"],
};

/** 在容器里打开一个 shell 的整条命令。 */
function shell(command, { container, user, dir, shell, ...values }, os = "linux") {
  return [
    command,
    ...base(values),
    "exec",
    "-it",
    ...(user ? ["--user", user] : []),
    ...(dir ? ["--workdir", dir] : []),
    ...(os === "linux" ? ["--env", "TERM=xterm-256color"] : []),
    container,
    ...(shell ? shell.split(/\s+/) : AUTO[os]),
  ];
}

/** `docker inspect` 的输出里这个容器的样子；`os` 是里面的系统。 */
function inspected(text) {
  const [one] = JSON.parse(text);
  return {
    status: String(one.State?.Status ?? "").toLowerCase(),
    // Podman 不写 Platform，只有 Linux 的
    os: one.Platform === "windows" ? "windows" : "linux",
    image: one.Config?.Image ?? "",
  };
}

/** `docker ps --format '{{json .}}'` 的输出（一行一个容器）：名字、镜像、开没开着。 */
function containers(text) {
  return text
    .split("\n")
    .filter((line) => line.trim())
    .map((line) => {
      const one = JSON.parse(line);
      // 有链接的容器有几个名字，带 / 的是链接的
      const names = (Array.isArray(one.Names) ? one.Names : String(one.Names).split(",")).map((name) => name.trim());
      return { name: names.find((name) => name && !name.includes("/")), image: one.Image };
    })
    .filter(({ name }) => name)
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** 写成 SSH 页的主机。 */
function hosts(text, values = {}) {
  const keep = Object.fromEntries(["context", "command"].filter((id) => values[id]).map((id) => [id, values[id]]));
  return containers(text).map(({ name, image }) => ({
    // 名字重建容器以后不变，编号会变
    id: name,
    name,
    note: image,
    state: "on",
    connect: { id: "docker", values: { container: name, ...keep } },
  }));
}

/** 名字里有 `query` 的，写成「容器」那一格的选项。 */
function options(text, query = "") {
  const wanted = query.toLowerCase();
  return containers(text)
    .filter(({ name }) => name.toLowerCase().includes(wanted))
    .map(({ name, image }) => ({ value: name, detail: image }));
}

module.exports = { base, containers, hosts, inspected, options, shell };
