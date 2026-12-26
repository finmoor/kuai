// 克隆、新建项目（同电脑版 fr-git/src/clone.rs、fr-app/src/new_project.rs）：都在这台主机上做，做完登记进列表。
import { signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import { DirBrowser, startDir } from "./DirBrowser";
import { t, tf } from "./i18n";
import { ApiError } from "./conn";
import * as fr from "./core/fr_web";
import { clone_failure, clone_name, clone_problem, host_dir, project_problem, same_name } from "./core/fr_web";
import { call, connection, core, go, handshake, hostName, link } from "./state";
import { slugOf } from "./gitState";
import { attempt, autofocus, Dialog } from "./ui";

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

/** 会建在哪（核心的 clone_target；核心还没编进来时照它拼）。 */
function clone_target(parent: string, name: string): string {
  const core = (fr as unknown as { clone_target?: (parent: string, name: string) => string }).clone_target;
  if (core) return core(parent, name);
  const trimmed = parent[1] === ":" ? parent.replace(/[/\\]+$/, "") : parent.replace(/\/+$/, "");
  return `${trimmed}/${name}`;
}

function reason(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/**
 * 对话框里按回车（同电脑版对话框的 on_ok）：在本对话框的输入框里按、不在输入法组字中才算；叠在上面的
 * 目录浏览器、按钮上的回车不算。
 */
function onEnter(box: { current: HTMLElement | null }, run: () => void) {
  return (event: KeyboardEvent) => {
    if (event.key !== "Enter" || event.isComposing) return;
    const el = event.target as HTMLElement;
    if (el.tagName !== "INPUT" || el.closest(".radd") !== box.current) return;
    event.preventDefault();
    run();
  };
}

/** 主机还没连上时：等连上把主目录填进去（同电脑版「正在连接主机…」）。 */
function useHome(fill: (home: string) => void): string | null {
  const known = handshake()?.home;
  const live = link.value.phase === "live";
  useEffect(() => {
    if (live) {
      const home = handshake()?.home;
      if (home) fill(home);
    }
  }, [live]);
  return known ?? null;
}

/** 克隆到这台主机。成功了交出仓库根目录。 */
export function CloneDialog(props: { onDone: (root: string) => void; onClose: () => void }) {
  const [url, setUrl] = useState("");
  const [parent, setParent] = useState(handshake()?.home ?? "");
  const [name, setName] = useState("");
  /** 上一次自动填进去的文件夹名：现在的名字是它（或空的）就还跟着地址变 */
  const auto = useRef("");
  /** 存放位置动过：初始目录读到了也不再替换 */
  const touched = useRef(false);
  const [status, setStatus] = useState<{ text: string; bad: boolean } | null>(
    handshake() ? null : { text: t("正在连接主机…"), bad: false },
  );
  /** 正在克隆：目标（开始时定下来的）、点没点中止 */
  const [running, setRunning] = useState<{ target: string; aborting: boolean } | null>(null);
  const run = useRef<{ id: string | null; aborting: boolean; cancelled: boolean } | null>(null);
  /** 点了「中止…」，等确认 */
  const [confirming, setConfirming] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  useHome((home) => {
    setStatus((now) => (now && !now.bad && now.text === t("正在连接主机…") ? null : now));
    setParent((now) => (now.trim() ? now : home));
  });
  // 默认放在初始目录（设了的话），没设是主目录（同电脑版）
  useEffect(() => {
    void startDir().then((dir) => {
      if (dir && !touched.current) setParent(dir);
    });
  }, []);
  const dir = hostDir(parent.trim());
  const shownTarget = running
    ? running.target
    : dir && name.trim()
      ? clone_target(dir, name.trim())
      : "";

  const typeUrl = (next: string) => {
    setUrl(next);
    // 地址变了，文件夹名跟着变；自己改过文件夹名（不是空的、不是上次自动填的）就不动它
    const current = name.trim();
    if (current && current !== auto.current) return;
    const derived = clone_name(next) ?? "";
    if (derived !== current) setName(derived);
    auto.current = derived;
  };

  const start = async () => {
    if (run.current) return;
    const problem = clone_problem(url, dir, name);
    if (problem) {
      setStatus({ text: problem, bad: true });
      return;
    }
    const live = connection();
    if (!live) {
      setStatus({ text: t("主机未连接"), bad: true });
      return;
    }
    const target = clone_target(dir, name.trim());
    const me = { id: null as string | null, aborting: false, cancelled: false };
    run.current = me;
    setRunning({ target, aborting: false });
    setConfirming(false);
    setStatus({ text: t("正在连接…"), bad: false });
    let last: OpItem | null = null;
    const seen = (op: Operation) => {
      me.id = op.id;
      // 点中止时还没拿到编号：拿到了马上取消
      if (me.aborting && !me.cancelled && !op.done) {
        me.cancelled = true;
        connection()?.send("operation.cancel", { id: op.id });
      }
      const item = op.items[0];
      if (!item) return;
      last = item;
      if (item.progress && !me.aborting) setStatus({ text: item.progress, bad: false });
    };
    try {
      const stream = live.stream("repo.clone", { parent: dir, url: url.trim(), name: name.trim() }, (head) => seen(head.result as Operation));
      const { head } = await stream.done;
      seen(head.result as Operation);
      const item = last as OpItem | null;
      if (!item || !["done", "failed", "cancelled"].includes(item.outcome ?? "")) throw new Error(t("连接中断"));
      // 主机明确说取消了（中止成了）：没克隆完的目录它删掉了
      if (item.outcome === "cancelled") {
        setStatus({ text: t("克隆已中止。"), bad: false });
        return;
      }
      if (item.outcome !== "done") {
        const said = clone_failure(JSON.stringify(item), "", target);
        setStatus({ text: me.aborting ? tf("无法确认克隆是否已中止：{err}", { err: said }) : said, bad: true });
        return;
      }
      props.onDone(await rootOf(target));
    } catch (err) {
      // 点了中止、没等到主机说停下了：停没停下不知道
      if (me.aborting) setStatus({ text: tf("无法确认克隆是否已中止：{err}", { err: reason(err) }), bad: true });
      else setStatus({ text: clone_failure(undefined, reason(err), target), bad: true });
    } finally {
      run.current = null;
      setRunning(null);
      setConfirming(false);
    }
  };

  /** 请 kuaid 停下：停下以后它删掉这次建的目录。停下之前对话框关不了。 */
  const abort = () => {
    setConfirming(false);
    const me = run.current;
    if (!me || me.aborting) return;
    me.aborting = true;
    if (me.id) {
      me.cancelled = true;
      connection()?.send("operation.cancel", { id: me.id });
    }
    setRunning((now) => now && { ...now, aborting: true });
    setStatus({ text: t("克隆已中止，正在删除未完成的目录…"), bad: false });
  };

  const busy = running !== null;
  return (
    <Dialog title={tf("克隆到 {name}", { name: hostName() })} onClose={props.onClose} width={620} closable={!busy} class="mdlg">
      <div class="radd" ref={box} onKeyDown={onEnter(box, () => void start())}>
        <label class="rfield">
          <span class="rlab">{t("地址")}</span>
          <div>
            <input
              class="field"
              ref={autofocus}
              disabled={busy}
              spellcheck={false}
              placeholder={t("例如 git@example.com:team/project.git")}
              value={url}
              onInput={(event) => typeUrl(event.currentTarget.value)}
            />
            <small>{t("从仓库页的「Code」按钮复制 HTTPS 或 SSH 地址")}</small>
          </div>
        </label>
        <label class="rfield">
          <span class="rlab">{t("存放位置")}</span>
          <div class="rab">
            <input
              class="field"
              disabled={busy}
              spellcheck={false}
              placeholder={t("存放位置")}
              value={parent}
              onInput={(event) => {
                touched.current = true;
                setParent(event.currentTarget.value);
              }}
            />
            <button class="btn" disabled={busy} onClick={() => setBrowsing(true)}>
              {t("浏览…")}
            </button>
          </div>
        </label>
        <label class="rfield">
          <span class="rlab">{t("文件夹名称")}</span>
          <input
            class="field"
            disabled={busy}
            spellcheck={false}
            placeholder={t("根据地址自动填写")}
            value={name}
            onInput={(event) => setName(event.currentTarget.value)}
          />
        </label>
        {/* 克隆到哪里（克隆期间是开始时定下来的）、说明；进度、错误另起一行 */}
        <div class="rnote">
          {shownTarget && <div>{tf("克隆到：{target}", { target: shownTarget })}</div>}
          <div>{t("目录不存在时自动创建。私有仓库在主机上认证：SSH 使用主机上的密钥，HTTPS 提示输入用户名和访问令牌。")}</div>
        </div>
        {status && (
          <p class={`rstatus ${status.bad ? "bad" : ""}`}>
            {busy && <i class="spin" />}
            {status.text}
          </p>
        )}
        {busy && confirming ? (
          <div class="dbtns">
            <span class="rask">{t("中止克隆？已下载的内容将删除。")}</span>
            <button class="btn" onClick={() => setConfirming(false)}>
              {t("继续克隆")}
            </button>
            <button class="btn dgr" onClick={abort}>
              {t("中止克隆")}
            </button>
          </div>
        ) : (
          <div class="dbtns">
            {busy ? (
              <button class="btn" onClick={() => setConfirming(true)}>
                {t("中止…")}
              </button>
            ) : (
              <button class="btn" onClick={props.onClose}>
                {t("取消")}
              </button>
            )}
            <button class="btn pri" disabled={busy} onClick={() => void start()}>
              {t("克隆")}
            </button>
          </div>
        )}
      </div>
      {browsing && (
        <DirBrowser
          title={t("选择存放位置")}
          start={dir || undefined}
          pickLabel={t("克隆到此目录")}
          onPick={(picked) => {
            touched.current = true;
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
  const [status, setStatus] = useState<{ text: string; bad: boolean } | null>(
    handshake() ? null : { text: t("正在连接主机…"), bad: false },
  );
  const [busy, setBusy] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  /** 上次建好了文件夹、初始化没成：这次直接接着初始化 */
  const [left, setLeft] = useState<string | null>(null);
  const box = useRef<HTMLDivElement>(null);
  useHome((home) => {
    setStatus((now) => (now && !now.bad && now.text === t("正在连接主机…") ? null : now));
    setParent((now) => (now.trim() ? now : home));
  });
  const clean = name.trim();
  const dir = hostDir(parent.trim());
  const problem = clean ? project_problem(clean) : undefined;
  const target = dir && clean && !problem ? clone_target(dir, clean) : "";
  /** 改了名字、位置：预览跟着变，原来的错误不再作数 */
  const edited = (set: (value: string) => void) => (event: { currentTarget: HTMLInputElement }) => {
    set(event.currentTarget.value);
    if (!busy) setStatus((now) => (now?.bad ? null : now));
  };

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

  // 位置下面一行（同电脑版）：进度或错误，名字不对，将创建在哪；再下面是固定的说明
  const line = status ?? (problem ? { text: problem, bad: true } : target ? { text: tf("将创建 {target}", { target }), bad: false } : { text: t("填写项目名称后创建。"), bad: false });
  return (
    <Dialog title={tf("在 {name} 上新建项目", { name: hostName() })} onClose={props.onClose} width={560} class="mdlg">
      <div class="radd" ref={box} onKeyDown={onEnter(box, () => void create())}>
        <label class="rfield">
          <span class="rlab">{t("项目名称")}</span>
          <input
            class="field"
            ref={autofocus}
            disabled={busy}
            spellcheck={false}
            placeholder={t("例如 my-app")}
            value={name}
            onInput={edited(setName)}
          />
        </label>
        <label class="rfield">
          <span class="rlab">{t("位置")}</span>
          <div class="rab">
            <input class="field" disabled={busy} spellcheck={false} placeholder={t("位置")} value={parent} onInput={edited(setParent)} />
            <button class="btn" disabled={busy} onClick={() => setBrowsing(true)}>
              {t("浏览…")}
            </button>
          </div>
        </label>
        <p class={`rnote ${line.bad ? "bad" : ""}`}>{line.text}</p>
        <p class="rnote">{t("新建同名文件夹并初始化为 Git 仓库。")}</p>
        <div class="dbtns">
          <button class="btn" onClick={props.onClose}>
            {t("取消")}
          </button>
          <button class="btn pri" disabled={busy || !target} onClick={() => void create()}>
            {busy && <i class="spin" />}
            {t("创建并打开")}
          </button>
        </div>
      </div>
      {browsing && (
        <DirBrowser
          title={t("选择位置")}
          start={dir || undefined}
          onPick={(picked) => {
            setParent(picked);
            if (!busy) setStatus((now) => (now?.bad ? null : now));
            setBrowsing(false);
          }}
          onClose={() => setBrowsing(false)}
        />
      )}
    </Dialog>
  );
}


// ---------- 「+」：添加仓库（同电脑版仓库标签栏最右的「+」） ----------

/** 新加的仓库：登记进列表（看着的工作区 `workspace` 也放进去），在这一页打开最后一个。 */
export async function addRepos(roots: string[], workspace: string): Promise<void> {
  const host = core();
  if (!host || roots.length === 0) return;
  const ops: unknown[] = roots.map((path) => ({ op: "add_repo", path }));
  if (workspace) for (const path of roots) ops.push(...(JSON.parse(host.workspace_member(workspace, path, true)) as unknown[]));
  if (!(await attempt(() => call("state.apply", { ops })))) return;
  const slug = encodeURIComponent(slugOf(roots[roots.length - 1]));
  go(location.pathname.includes("/files") ? `/files/${slug}` : `/git/${slug}`);
}

/** 正在添加：开着哪个对话框，加进哪个工作区（id，空的是不加）。 */
const addAsk = signal<{ what: "open" | "clone" | "new"; workspace: string } | null>(null);

/** 仓库标签行的「+」：开对话框。对话框由 [`AddRepoDialogs`] 画。 */
export function askAdd(what: "open" | "clone" | "new", workspace: string): void {
  addAsk.value = { what, workspace };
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
