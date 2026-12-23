// node --test plugins/extra/docker-runner/test.js
"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");

const { choices, command, engine, extras, gone, mount, options, passwd, trouble } = require("./docker.js");

const who = { uid: 1000, gid: 1000, home: "/home/me", name: "me" };
const plain = { podman: false, rootless: false, selinux: false };
const ask = {
  key: "k1",
  values: { image: "node:22-bookworm" },
  argv: ["claude", "--session-id", "c1"],
  env: { HTTPS_PROXY: "http://user:secret@proxy:8080" },
  cwd: "/home/me/app",
  mounts: [
    { path: "/home/me/.claude", mode: "rw", kind: "config" },
    { path: "/home/me/app", mode: "rw", kind: "repo" },
    { path: "/home/me/.gitconfig", mode: "ro", kind: "config" },
  ],
  tty: true,
};

test("在终端里运行的那一条：程序在最后，环境变量只写名字", () => {
  const argv = command("docker", ask, options(ask, { engine: plain, who, users: "/data/passwd" }));
  assert.deepEqual(argv, [
    "docker", "run", "--rm", "--interactive", "--tty", "--detach-keys=ctrl-^,ctrl-@", "--env=TERM", "--env=COLORTERM",
    "--name=kuai-k1", "--label=kuai.runner=docker-runner", "--init", "--user=1000:1000", "--workdir=/home/me/app",
    "--tmpfs=/home/me:exec,mode=0700,uid=1000,gid=1000",
    "--mount", "type=bind,src=/data/passwd,dst=/etc/passwd,readonly",
    "--mount", "type=bind,src=/home/me/.claude,dst=/home/me/.claude",
    "--mount", "type=bind,src=/home/me/app,dst=/home/me/app",
    "--mount", "type=bind,src=/home/me/.gitconfig,dst=/home/me/.gitconfig,readonly",
    "--env=HTTPS_PROXY", "--env=HOME=/home/me", "--env=LANG=C.UTF-8",
    "--entrypoint=", "node:22-bookworm", "claude", "--session-id", "c1",
  ]);
  assert.ok(!command("docker", { ...ask, tty: false }, []).includes("--tty"));
});

test("填了的那几格", () => {
  const values = { mounts: "~/.npm, /srv/tools:/opt/tools:ro", network: "host", memory: "4g", cpus: 1.5 };
  const more = options({ ...ask, values }, { engine: plain, who }).join(" ");
  for (const one of ["--network=host", "--memory=4g", "--cpus=1.5", "src=/home/me/.npm,dst=/home/me/.npm", "src=/srv/tools,dst=/opt/tools,readonly"]) {
    assert.ok(more.includes(one), one);
  }
});

test("主目录：本来就带进去了的、root 的不盖", () => {
  const tmpfs = (cwd, whose = who, more = []) =>
    options({ cwd, mounts: [cwd, ...more].map((path) => ({ path, mode: "rw" })) }, { engine: plain, who: whose })
      .filter((one) => one.startsWith("--tmpfs="))
      .map((one) => one.slice(8).split(":")[0]);
  assert.deepEqual(tmpfs("/home/me/app"), ["/home/me"]);
  assert.deepEqual(tmpfs("/home/me"), []);
  assert.deepEqual(tmpfs("/home"), []);
  assert.deepEqual(tmpfs("/"), []);
  assert.deepEqual(tmpfs("/home/m"), ["/home/me"]);
  assert.deepEqual(tmpfs("/srv", { ...who, uid: 0, home: "/root" }), []);
  // 中间的几层也给：不给的是 root 的，写不了
  const more = ["/home/me/.local/share/x", "/home/me/.config/git", "/home/me/w/app/sub/deep"];
  assert.deepEqual(tmpfs("/home/me/w/app", who, more), ["/home/me", "/home/me/.config", "/home/me/.local", "/home/me/.local/share", "/home/me/w"]);
});

test("不用 root 运行的、管 SELinux 的", () => {
  const docker = (...security) => engine(JSON.stringify({ SecurityOptions: ["name=seccomp,profile=builtin", ...security] }));
  assert.deepEqual(docker(), plain);
  assert.deepEqual(docker("name=rootless", "name=selinux"), { podman: false, rootless: true, selinux: true });
  const podman = engine(JSON.stringify({ host: { security: { rootless: true, selinuxEnabled: true } } }));
  assert.deepEqual(podman, { podman: true, rootless: true, selinux: true });
  const flags = (one) => options(ask, { engine: one, who, users: "/data/passwd" }).join(" ");
  assert.match(flags(podman), /--user=1000:1000 --userns=keep-id --security-opt=label=disable/);
  assert.ok(!flags(podman).includes("/etc/passwd"));
  assert.match(flags(podman), /--tmpfs=\/home\/me:exec,mode=1777 /);
  assert.match(flags(docker("name=rootless")), /--user=0:0 .*uid=0,gid=0/);
});

test("额外的挂载怎么写", () => {
  assert.deepEqual(extras(" ~ , /srv/data:ro,\n/a:/b:rw,", "/home/me"), [
    { path: "/home/me", to: "/home/me", mode: "rw" },
    { path: "/srv/data", to: "/srv/data", mode: "ro" },
    { path: "/a", to: "/b", mode: "rw" },
  ]);
  for (const bad of ["data", "/a:b", "/a:/b:/c", ":ro", "~other"]) assert.throws(() => extras(bad, "/home/me"), /写法不正确/, bad);
  assert.deepEqual(mount({ path: '/a,b"c' }), ["--mount", 'type=bind,"src=/a,b""c","dst=/a,b""c"']);
});

test("docker 说的话", () => {
  const said = (text) => trouble(text, 1).message;
  assert.match(said("permission denied while trying to connect to the Docker daemon socket at unix:///var/run/docker.sock"), /没有使用 Docker 的权限/);
  assert.match(said("Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?"), /未运行/);
  assert.match(said("failed to connect to the docker API at unix:///var/run/docker.sock; check if the path is correct"), /未运行/);
  assert.equal(said("docker: invalid reference format\n\nRun 'docker run --help' for more information\n"), "invalid reference format");
  assert.equal(said(""), "docker 的退出码是 1");
  for (const text of [
    "Error response from daemon: No such container: kuai-k1",
    "Error response from daemon: removal of container 1f is already in progress",
    'Error: no container with name or ID "kuai-k1" found: no such container',
    "Error: node:22: image not known",
  ]) assert.ok(gone(text), text);
  assert.ok(!gone("Cannot connect to the Docker daemon"));
});

test("本机的镜像", () => {
  const text = "node:22-bookworm\t1.1GB\n<none>:<none>\t1GB\nnode:22-bookworm\t1.1GB\nredis:8\t120MB\n";
  assert.deepEqual(choices(text), [{ value: "node:22-bookworm", detail: "1.1GB" }, { value: "redis:8", detail: "120MB" }]);
  assert.deepEqual(choices(text, "RED"), [{ value: "redis:8", detail: "120MB" }]);
});

test("容器里的用户表", () => {
  assert.equal(passwd(who), "root:x:0:0:root:/root:/bin/sh\nme:x:1000:1000:me:/home/me:/bin/sh\n");
  assert.equal(passwd({ ...who, uid: 0 }).split("\n").length, 2);
});
