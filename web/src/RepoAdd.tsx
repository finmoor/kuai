// 克隆、新建项目（同电脑版 fr-git/src/clone.rs、fr-app/src/new_project.rs）：都在这台主机上做，做完登记进列表。
import { signal } from "@preact/signals";
import { useState } from "preact/hooks";
import { DirBrowser } from "./DirBrowser";
import { t, tf } from "./i18n";
import { ApiError } from "./conn";
import { clone_failure, clone_name, clone_problem, host_dir, host_join, project_problem, same_name } from "./core/fr_web";
import { call, connection, core, go, handshake, hostName } from "./state";
import { slugOf } from "./gitState";
import { Icon } from "./icons";
import { attempt, autofocus, confirm, Dialog, menu } from "./ui";

interface OpItem {
  state: string;
  outcome?: string;
  progress?: string;
}
interface Operation {
  id: string;
  done: boolean;
  items: OpItem[];
}

/** 主机上的位置换成 git、kuaid 认得的写法。 */
function hostDir(parent: string): string {
  const hello = handshake();
  return host_dir(parent, hello?.home ?? "", hello?.os ?? "");
}

/** 按 git 认的仓库根目录：位置写成相对的、大小写不同时和拼出来的不一样。 */
async function rootOf(dir: string): Promise<string> {
  try {
    return (await call<{ root?: string }>("repo.locate", { path: dir })).root ?? dir;
  } catch {
    return dir;
  }
}

function reason(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/** 克隆到这台主机。成功了交出仓库根目录。 */
export function CloneDialog(props: { onDone: (root: string) => void; onClose: () => void }) {
  const [url, setUrl] = useState("");
  const [parent, setParent] = useState(handshake()?.home ?? "");
  const [name, setName] = useState("");
  const [named, setNamed] = useState(false);
  const [status, setStatus] = useState<{ text: string; bad: boolean } | null>(null);
  const [op, setOp] = useState<{ id: string; aborting: boolean } | null>(null);
  const [running, setRunning] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const shownName = named ? name : (clone_name(url) ?? "");
  const dir = hostDir(parent.trim());
  const target = dir && shownName.trim() ? host_join(dir, shownName.trim(), handshake()?.os ?? "") : "";

  const start = async () => {
    if (running) return;
    const problem = clone_problem(url, dir, shownName);
    if (problem) {
      setStatus({ text: problem, bad: true });
      return;
    }
    const live = connection();
    if (!live) {
      setStatus({ text: t("主机未连接"), bad: true });
      return;
    }
    const done = target;
    setRunning(true);
    setStatus({ text: t("正在连接…"), bad: false });
    let last: OpItem | null = null;
    let aborting = false;
    const seen = (op: Operation) => {
      setOp((now) => {
        aborting = now?.aborting ?? false;
        return { id: op.id, aborting };
      });
      const item = op.items[0];
      if (!item) return;
      last = item;
      if (item.progress && !aborting) setStatus({ text: item.progress, bad: false });
    };
    try {
      const stream = live.stream("repo.clone", { parent: dir, url: url.trim(), name: shownName.trim() }, (head) =>
        seen(head.result as Operation),
      );
      const { head } = await stream.done;
      seen(head.result as Operation);
      const item = last as OpItem | null;
      if (!item || !["done", "failed", "cancelled"].includes(item.outcome ?? "")) throw new Error(t("连接中断"));
      if (item.outcome === "cancelled") {
        setStatus({ text: t("克隆已中止。"), bad: false });
        return;
      }
      if (item.outcome !== "done") {
        setStatus({ text: clone_failure(JSON.stringify(item), "", done), bad: true });
        return;
      }
      props.onDone(await rootOf(done));
    } catch (err) {
      // 点了中止、没等到主机的回答（连接断了）：停没停下不知道
      if (aborting && !(err instanceof ApiError)) {
        setStatus({ text: tf("无法确认克隆是否已中止：{err}", { err: reason(err) }), bad: true });
      } else {
        setStatus({ text: clone_failure(undefined, reason(err), done), bad: true });
      }
    } finally {
      setRunning(false);
      setOp(null);
    }
  };

  /** 请 kuaid 停下：停下以后它删掉这次建的目录。停下之前对话框关不了。 */
  const abort = async () => {
    const ok = await confirm({ title: t("中止克隆？已下载的内容将删除。"), action: t("中止克隆"), danger: true });
    if (!ok || !op) return;
    setOp({ ...op, aborting: true });
    connection()?.send("operation.cancel", { id: op.id });
    setStatus({ text: t("克隆已中止，正在删除未完成的目录…"), bad: false });
  };

  const close = () => {
    if (!running) props.onClose();
  };
  return (
    <Dialog title={tf("克隆到 {name}", { name: hostName() })} onClose={close} wide>
      <label class="dfield">
        <span class="rhead">
          {t("地址")}
          <small>{t("从仓库页的「Code」按钮复制 HTTPS 或 SSH 地址")}</small>
        </span>
        <input
          class="field mono"
          ref={autofocus}
          disabled={running}
          placeholder={t("例如 git@example.com:team/project.git")}
          value={url}
          onInput={(event) => setUrl(event.currentTarget.value)}
          onKeyDown={(event) => event.key === "Enter" && void start()}
        />
      </label>
      <label class="dfield">
        <span>{t("存放位置")}</span>
        <div class="rab">
          <input
            class="field mono"
            disabled={running}
            placeholder={t("存放位置")}
            value={parent}
            onInput={(event) => setParent(event.currentTarget.value)}
          />
          <button class="btn" disabled={running} onClick={() => setBrowsing(true)}>
            {t("浏览…")}
          </button>
        </div>
      </label>
      <label class="dfield">
        <span>{t("文件夹名称")}</span>
        <input
          class="field mono"
          disabled={running}
          placeholder={t("根据地址自动填写")}
          value={shownName}
          onInput={(event) => {
            setNamed(true);
            setName(event.currentTarget.value);
          }}
        />
      </label>
      <p class="rnote">
        {t("目录不存在时自动创建。私有仓库在主机上认证：SSH 使用主机上的密钥，HTTPS 提示输入用户名和访问令牌。")}
      </p>
      {target && !status && <p class="rnote mono">{tf("克隆到：{target}", { target })}</p>}
      {status && <p class={`rnote ${status.bad ? "bad" : ""}`}>{status.text}</p>}
      <div class="dbtns">
        {running ? (
          <button class="btn danger" disabled={!op || op.aborting} onClick={() => void abort()}>
            {t("中止…")}
          </button>
        ) : (
          <button class="btn" onClick={props.onClose}>
            {t("取消")}
          </button>
        )}
        <button class="btn pri" disabled={running} onClick={() => void start()}>
          {t("克隆")}
        </button>
      </div>
      {browsing && (
        <DirBrowser
          title={t("选择存放位置")}
          start={dir || undefined}
          pickLabel={t("克隆到此目录")}
          onPick={(picked) => {
            setParent(picked);
            setBrowsing(false);
          }}
          onClose={() => setBrowsing(false)}
        />
      )}
    </Dialog>
  );
}

/** 新建项目：在位置下新建同名文件夹、初始化成仓库。成功了交出仓库根目录。 */
export function NewProjectDialog(props: { onDone: (root: string) => void; onClose: () => void }) {
  const [name, setName] = useState("");
  const [parent, setParent] = useState(handshake()?.home ?? "");
  const [status, setStatus] = useState<{ text: string; bad: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  /** 上次建好了文件夹、初始化没成：这次直接接着初始化 */
  const [left, setLeft] = useState<string | null>(null);
  const clean = name.trim();
  const dir = hostDir(parent.trim());
  const problem = clean ? project_problem(clean) : undefined;
  const target = dir && clean && !problem ? host_join(dir, clean, handshake()?.os ?? "") : "";

  const create = async () => {
    if (busy || !target) return;
    setBusy(true);
    setStatus({ text: t("正在创建…"), bad: false });
    try {
      if (left !== target) {
        try {
          await call("dir.list", { path: dir });
        } catch (err) {
          throw new Error(tf("无法访问位置：{err}", { err: reason(err) }));
        }
        try {
          const all = await call<{ items: { name: string }[] }>("dir.list", { path: dir, hidden: true });
          if (all.items.some((item) => same_name(dir, item.name, clean))) {
            throw new Error(tf("「{name}」已存在，请换一个名称", { name: clean }));
          }
        } catch (err) {
          if (err instanceof Error && !(err instanceof ApiError)) throw err;
        }
        try {
          await call("fs.mkdir", { repo: dir, path: clean });
        } catch (err) {
          throw new Error(tf("无法创建文件夹：{err}", { err: reason(err) }));
        }
      }
      let root: string;
      try {
        root = (await call<{ root?: string }>("repo.init", { dir: target })).root ?? target;
      } catch (err) {
        // 空的删掉（同名可以直接重试），删不掉的留着下次接着用
        let kept = false;
        try {
          await call("fs.remove", { repo: dir, path: clean, kind: "dir" });
        } catch {
          kept = true;
        }
        setLeft(kept ? target : null);
        throw new Error(tf("初始化仓库失败：{err}", { err: reason(err) }));
      }
      setLeft(null);
      setStatus(null);
      props.onDone(root);
    } catch (err) {
      setStatus({ text: reason(err), bad: true });
    } finally {
      setBusy(false);
    }
  };

  const hint = status ?? (problem ? { text: problem, bad: true } : target ? { text: tf("将创建 {target}", { target }), bad: false } : { text: t("填写项目名称后创建。"), bad: false });
  return (
    <Dialog title={tf("在 {name} 上新建项目", { name: hostName() })} onClose={props.onClose}>
      <label class="dfield">
        <span>{t("项目名称")}</span>
        <input
          class="field"
          ref={autofocus}
          disabled={busy}
          placeholder={t("例如 my-app")}
          value={name}
          onInput={(event) => setName(event.currentTarget.value)}
          onKeyDown={(event) => event.key === "Enter" && void create()}
        />
      </label>
      <label class="dfield">
        <span>{t("位置")}</span>
        <div class="rab">
          <input
            class="field mono"
            disabled={busy}
            placeholder={t("位置")}
            value={parent}
            onInput={(event) => setParent(event.currentTarget.value)}
          />
          <button class="btn" disabled={busy} onClick={() => setBrowsing(true)}>
            {t("浏览…")}
          </button>
        </div>
      </label>
      <p class="rnote">{t("新建同名文件夹并初始化为 Git 仓库。")}</p>
      <p class={`rnote mono ${hint.bad ? "bad" : ""}`}>{hint.text}</p>
      <div class="dbtns">
        <button class="btn" onClick={props.onClose}>
          {t("取消")}
        </button>
        <button class="btn pri" disabled={busy || !target} onClick={() => void create()}>
          {t("创建并打开")}
        </button>
      </div>
      {browsing && (
        <DirBrowser
          title={t("选择位置")}
          start={dir || undefined}
          onPick={(picked) => {
            setParent(picked);
            setBrowsing(false);
          }}
          onClose={() => setBrowsing(false)}
        />
      )}
    </Dialog>
  );
}


// ---------- 「+」：添加仓库（同电脑版仓库标签栏最右的「+」） ----------

/** 新加的仓库：登记进列表（看着的工作区 `workspace` 也放进去，按名字认），打开最后一个。 */
async function addRepos(roots: string[], workspace: string): Promise<void> {
  const host = core();
  if (!host || roots.length === 0) return;
  const ops: unknown[] = roots.map((path) => ({ op: "add_repo", path }));
  const page = JSON.parse(host.repos_page("")) as { filters: { key: string; name: string }[] };
  const key = workspace ? page.filters.find((one) => one.name === workspace && one.key !== "")?.key : undefined;
  if (key) for (const path of roots) ops.push(...(JSON.parse(host.workspace_member(key, path, true)) as unknown[]));
  if (await attempt(() => call("state.apply", { ops }))) go(`/git/${encodeURIComponent(slugOf(roots[roots.length - 1]))}`);
}

/** 正在添加：开着哪个对话框，加进哪个工作区。 */
const addAsk = signal<{ what: "open" | "clone" | "new"; workspace: string } | null>(null);

/** 「+」本身：弹出三种添加法。放在分组标题（一个按钮）里，所以对话框另由 [`AddRepoDialogs`] 画在外面。 */
export function AddRepoButton(props: { workspace: string }) {
  const ask = (what: "open" | "clone" | "new") => (addAsk.value = { what, workspace: props.workspace });
  return (
    <span
      class="dots add"
      role="button"
      title={t("添加仓库")}
      onClick={(event) => {
        event.stopPropagation();
        menu(event.currentTarget as HTMLElement, [
          { text: t("打开仓库…"), icon: "folder", run: () => ask("open") },
          { text: t("克隆…"), icon: "dl", run: () => ask("clone") },
          { text: t("新建项目…"), icon: "plus", run: () => ask("new") },
        ]);
      }}
    >
      <Icon name="plus" />
    </span>
  );
}

export function AddRepoDialogs() {
  const now = addAsk.value;
  if (!now) return null;
  const adding = now.what;
  const close = () => (addAsk.value = null);
  const done = (roots: string[]) => {
    addAsk.value = null;
    void addRepos(roots, now.workspace);
  };
  return (
    <>
      {adding === "open" && (
        <DirBrowser title={tf("打开 {name} 上的仓库", { name: hostName() })} onClose={close} onRepos={done} />
      )}
      {adding === "clone" && <CloneDialog onClose={close} onDone={(root) => done([root])} />}
      {adding === "new" && <NewProjectDialog onClose={close} onDone={(root) => done([root])} />}
    </>
  );
}
