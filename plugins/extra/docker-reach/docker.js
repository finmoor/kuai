// 和 docker 命令打交道的那几样，不起程序，单独测。
"use strict";

/** `docker` 后面、子命令前面的：用哪个上下文。 */
function base({ context }) {
  return context ? ["--context", context] : [];
}

/** 怎么进到容器里：后面接着的在里面运行。 */
function prefix(command, { container, user, ...values }) {
  return [command, ...base(values), "exec", "-i", ...(user ? ["--user", user] : []), container];
}

/** `docker inspect` 的输出里这个容器的样子；`os` 是里面的系统。 */
function inspected(text) {
  const [one] = JSON.parse(text);
  // Podman 不写 Platform，只有 Linux 的
  return { status: String(one.State?.Status ?? "").toLowerCase(), os: one.Platform === "windows" ? "windows" : "linux" };
}

/** `docker ps --format '{{json .}}'` 的输出（一行一个容器）写成主机。 */
function containers(text, values = {}) {
  const keep = Object.fromEntries(["context", "command"].filter((id) => values[id]).map((id) => [id, values[id]]));
  return text
    .split("\n")
    .filter((line) => line.trim())
    .map((line) => {
      const one = JSON.parse(line);
      // 有链接的容器有几个名字，带 / 的是链接的
      const names = (Array.isArray(one.Names) ? one.Names : String(one.Names).split(",")).map((name) => name.trim());
      const name = names.find((name) => name && !name.includes("/"));
      return (
        name && {
          // 名字重建容器以后不变，编号会变
          id: name,
          name,
          note: one.Image,
          state: String(one.State).toLowerCase() === "running" ? "on" : "off",
          reach: { id: "docker", values: { container: name, ...keep } },
        }
      );
    })
    .filter(Boolean)
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** 名字里有 `query` 的，写成「容器」那一格的选项。 */
function options(text, query = "") {
  const wanted = query.toLowerCase();
  return containers(text)
    .filter(({ name }) => name.toLowerCase().includes(wanted))
    .map(({ name, note }) => ({ value: name, detail: note }));
}

module.exports = { base, containers, inspected, options, prefix };
