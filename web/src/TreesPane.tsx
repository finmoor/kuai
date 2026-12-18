// 工作树、子仓库两张总览表（同电脑版 worktrees.rs、subs.rs 的总览）：每行在哪个分支、有几个改动、和上游差几个
// 提交、最近一次提交；点一行进到它的 Git 页。工作树上面可以新建、清理，子仓库上面可以过滤、全部获取、全部拉取。
import { useEffect, useRef, useState } from "preact/hooks";
import { worktree_default_path } from "./core/fr_web";
import { openInFiles } from "./filesState";
import { stamp } from "./GitLog";
import {
  addTree,
  bulkSubs,
  enterChild,
  findSubrepos,
  lockTree,
  newTreeAsk,
  pruneTrees,
  removeTree,
  samePath,
  staleTrees,
  subPath,
  subrepos,
  summarize,
  worktrees,
  type Summary,
  type TreeRow,
} from "./gitTrees";
import { busy, current, head, refs, reloads, type Branch, type Node, type RefsView } from "./gitState";
import { refNameError } from "./gitActions";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { generation } from "./state";
import { termMenu } from "./termMenu";
import { Dialog, fail, menu, type MenuEntry } from "./ui";

const leaf = (path: string) => path.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? path;

/** 表里的一行。 */
interface Line {
  key: string;
  name: string;
  /** 名字后面的小标签 */
  tags: { text: string; strong?: boolean }[];
  locked?: string;
  /** 写短的位置、完整路径 */
  short: string;
  full: string;
  branch: string;
  /** 不在分支上：分支图标标黄 */
  detached: boolean;
  gone: boolean;
  own: boolean;
  summary?: Summary;
  enter: () => void;
  items: () => MenuEntry[];
}

function Table(props: { first: string; lines: Line[]; empty?: string }) {
  return (
    <div class="tt">
      <div class="tt-hd">
        <span class="c-name">{props.first}</span>
        <span class="c-br">{t("分支")}</span>
        <span class="c-ch">{t("改动")}</span>
        <span class="c-sy">{t("同步")}</span>
        <span class="c-last">{t("最近提交")}</span>
        <span class="c-act" />
      </div>
      <div class="tt-rows">
        {props.lines.length === 0 && props.empty && <div class="empty">{props.empty}</div>}
        {props.lines.map((line) => (
          <Row key={line.key} line={line} />
        ))}
      </div>
    </div>
  );
}

function Row(props: { line: Line }) {
  const { line } = props;
  const s = line.summary;
  const dash = <span class="mu">—</span>;
  const sync = s ? [s.ahead > 0 ? `↑${s.ahead}` : "", s.behind > 0 ? `↓${s.behind}` : ""].filter(Boolean).join(" ") : "";
  return (
    <div
      class={`tt-row ${line.own ? "own" : ""} ${line.gone ? "gone" : ""}`}
      onClick={line.enter}
      onContextMenu={(event) => menu(event, line.items())}
    >
      <div class="c-name">
        <div class="nm">
          <Icon name="folderGit" class="ic" />
          <span class="tx" title={line.full}>
            {line.name}
          </span>
          {line.tags.map((tag) => (
            <span key={tag.text} class={`tg ${tag.strong ? "on" : ""}`}>
              {tag.text}
            </span>
          ))}
          {line.locked !== undefined && (
            <span class="lk" title={line.locked ? tf("已锁定：{reason}", { reason: line.locked }) : t("已锁定：清理时保留")}>
              <Icon name="key" />
            </span>
          )}
        </div>
        {/* 省略前面：结尾才认得出是哪个目录。从右往左排会把开头的 `..` 挪到后面，前后加从左往右的标记 */}
        <div class="pt" title={line.full}>
          {`\u200e${line.short}\u200e`}
        </div>
      </div>
      <div class="c-br">
        {!line.gone && <Icon name="branch" class={line.detached ? "warn" : ""} />}
        <span class="tx">{line.branch}</span>
      </div>
      <div class="c-ch">{line.gone ? dash : s && !s.error ? s.changes > 0 ? <span class="pill">{s.changes}</span> : dash : null}</div>
      <div class="c-sy">{line.gone ? dash : s && !s.error ? sync || (s.upstream ? dash : <span class="mu">{t("无上游")}</span>) : null}</div>
      <div class="c-last">
        {line.gone ? (
          dash
        ) : !s ? (
          <span class="mu">{t("正在读取…")}</span>
        ) : s.error ? (
          <span class="bad" title={s.error}>
            {s.error}
          </span>
        ) : s.time === 0 ? (
          dash
        ) : (
          <>
            <span class="tx" title={s.subject}>
              {s.subject}
            </span>
            {/* 年月日时分（同电脑版） */}
            <span class="mu">{stamp(s.time)}</span>
          </>
        )}
      </div>
      <div class="c-act">
        {!line.gone && (
          <>
            <button
              class="ib"
              title={t("在此新建终端")}
              onClick={(event) => {
                event.stopPropagation();
                menu(event.currentTarget as HTMLElement, termMenu(line.full, line.name));
              }}
            >
              <Icon name="term" />
            </button>
            <button
              class="ib"
              title={t("在文件页中打开")}
              onClick={(event) => {
                event.stopPropagation();
                openInFiles(line.full, "", { dir: true });
              }}
            >
              <Icon name="files" />
            </button>
          </>
        )}
      </div>
    </div>
  );
}

function branchText(branch: string | undefined, sha: string | undefined, gone: boolean): string {
  if (gone) return t("目录已不存在");
  if (branch) return branch;
  if (sha) return tf("分离的 HEAD（{head}）", { head: sha.slice(0, 8) });
  return t("暂无提交");
}

// ---------- 工作树 ----------

export function WorktreesPane(props: { repo: string }) {
  const { repo } = props;
  const list = refs.value ? worktrees() : [];
  const [summaries, setSummaries] = useState<Record<string, Summary>>({});
  const [removing, setRemoving] = useState<TreeRow | null>(null);
  const live = list.filter((tree) => tree.prunable === undefined);
  const key = list.map((tree) => `${tree.path}:${tree.head ?? ""}:${tree.branch ?? ""}`).join("|");
  useEffect(() => {
    let gone = false;
    const dirs = live.filter((tree) => !tree.bare).map((tree) => tree.dir);
    void summarize(dirs).then(
      (got) => !gone && setSummaries(got),
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [key, generation.value, head.value?.history, reloads.value]);
  const lines: Line[] = list.map((tree) => {
    const gone = tree.prunable !== undefined;
    const enter = () => {
      if (gone) return fail(t("工作树目录已不存在。"));
      if (tree.here) return;
      enterChild(repo, tree.dir, "worktree");
    };
    const items = (): MenuEntry[] => {
      const copy: MenuEntry = { text: t("复制路径"), icon: "copy", run: () => void navigator.clipboard?.writeText(tree.dir) };
      if (gone) return [{ text: t("移除记录…"), run: () => void pruneTrees() }, { sep: true }, copy];
      const out: MenuEntry[] = [];
      if (!tree.here) out.push({ text: t("进入此工作树"), run: enter });
      out.push(
        { text: t("在此新建终端"), head: true },
        ...termMenu(tree.dir, tree.name).map((item) => ("sep" in item || item.head ? item : { ...item, sub: true })),
        { text: t("在文件页中打开"), icon: "files", run: () => openInFiles(tree.dir, "", { dir: true }) },
        { sep: true },
        copy,
      );
      if (tree.main) return out;
      out.push(
        { sep: true },
        { text: tree.locked !== undefined ? t("解除锁定") : t("锁定"), run: () => void lockTree(tree, tree.locked === undefined) },
        {
          text: t("移除…"),
          icon: "trash",
          danger: true,
          run: () => (tree.locked !== undefined ? fail(t("工作树已锁定，请先解锁。")) : setRemoving(tree)),
        },
      );
      return out;
    };
    return {
      key: tree.path,
      name: tree.name,
      tags: [...(tree.made_by ? [{ text: tree.made_by }] : []), ...(tree.here ? [{ text: t("当前"), strong: true }] : [])],
      locked: tree.locked,
      short: tree.short,
      full: tree.dir,
      branch: branchText(tree.branch, tree.head, gone),
      detached: !tree.branch,
      gone,
      own: tree.here,
      summary: summaries[tree.dir],
      enter,
      items,
    };
  });
  const stale = staleTrees().length;
  return (
    <div class="tp">
      <div class="tp-bar">
        <b>{t("工作树")}</b>
        <span class="pill">{live.length}</span>
        <span class="tp-what">{t("为同一仓库同时检出多个分支。")}</span>
        {stale > 0 && (
          <button class="btn sm ghost" title={t("移除目录缺失的工作树记录（git worktree prune）")} onClick={() => void pruneTrees()}>
            {t("清理…")}
          </button>
        )}
        <button class="btn sm pri" disabled={!!busy.value} onClick={() => (newTreeAsk.value = {})}>
          <Icon name="plus" />
          {t("新建工作树…")}
        </button>
      </div>
      <Table first={t("工作树|列")} lines={lines} />
      {removing && <RemoveTreeDialog tree={removing} changes={summaries[removing.dir]?.changes ?? 0} onClose={() => setRemoving(null)} />}
    </div>
  );
}

/** 所有本地分支（不按左栏的过滤）。 */
function localBranches(): Branch[] {
  const mine = current();
  const all = mine ? (JSON.parse(mine.refs("")) as RefsView) : null;
  const out: Branch[] = [];
  const walk = (nodes: Node[]) => {
    for (const node of nodes) {
      if (node.branch) out.push(node.branch);
      if (node.children) walk(node.children);
    }
  };
  walk(all?.branches ?? []);
  return out;
}

/** 新建工作树：新建一个分支，或者检出一个已有的分支（已经在别的工作树里检出的选不了）。`branch` 是预先选好的
 * 已有分支（从分支的右键菜单来）。 */
export function NewTreeDialog(props: { repo: string; branch?: string; onClose: () => void }) {
  const { repo } = props;
  const trees = worktrees();
  const branches = localBranches();
  // 能选的已有分支：没在任何工作树里检出的本地分支
  const free = branches.map((branch) => branch.name).filter((name) => !trees.some((tree) => tree.branch === name));
  const preset = props.branch && free.includes(props.branch) ? props.branch : undefined;
  const [existing, setExisting] = useState(!!preset);
  const [picked, setPicked] = useState(preset ?? free[0] ?? "");
  const [name, setName] = useState("");
  const [base, setBase] = useState(head.value?.branch ?? "");
  // 位置跟着分支名变，直到用户自己改过它
  const [place, setPlace] = useState<string | null>(null);
  const [openAfter, setOpenAfter] = useState(true);
  const [problem, setProblem] = useState<string | null>(null);
  const branch = existing ? picked : name.trim();
  const dir = place ?? worktree_default_path(repo, branch);
  const submit = async () => {
    const found = !branch
      ? existing
        ? t("请选择分支")
        : t("请填写分支名称")
      : !existing && (refNameError(branch) || (branches.some((one) => one.name === branch) ? tf("分支 {name} 已存在", { name: branch }) : null))
        ? (refNameError(branch) ?? tf("分支 {name} 已存在", { name: branch }))
        : !dir.trim()
          ? t("请填写工作树路径")
          : trees.some((tree) => samePath(tree.path, dir.trim()))
            ? t("此位置已有工作树")
            : null;
    if (found) return setProblem(found);
    props.onClose();
    const made = await addTree(dir.trim(), branch, existing ? null : base.trim());
    if (made && openAfter) enterChild(repo, repo.includes("\\") ? made.replace(/\//g, "\\") : made, "worktree");
  };
  return (
    <Dialog title={t("新建工作树")} onClose={props.onClose} wide>
      <p class="nt-lead">{t("为同一仓库同时检出多个分支。")}</p>
      <div class={`nt-group ${existing ? "off" : ""}`}>
        <label class="pt-radio">
          <input type="radio" name="nt-mode" checked={!existing} onChange={() => (setExisting(false), setProblem(null))} />
          {t("新建分支")}
        </label>
        <div class="nt-fields">
          <input
            class="field"
            value={name}
            disabled={existing}
            placeholder={t("分支名称，例如 feature/login")}
            spellcheck={false}
            autoFocus={!preset}
            onInput={(event) => (setName(event.currentTarget.value), setProblem(null))}
          />
          <div class="nt-base">
            <span>{t("基于")}</span>
            <input class="field" value={base} disabled={existing} placeholder={t("留空使用 HEAD")} spellcheck={false} onInput={(event) => setBase(event.currentTarget.value)} />
          </div>
        </div>
      </div>
      <div class={`nt-group ${existing ? "" : "off"}`}>
        <label class="pt-radio">
          <input type="radio" name="nt-mode" checked={existing} disabled={free.length === 0} onChange={() => (setExisting(true), setProblem(null))} />
          {t("已有分支")}
        </label>
        <div class="nt-fields">
          {free.length === 0 ? (
            <span class="mu">{t("本地分支均已在工作树中检出。")}</span>
          ) : (
            <>
              <select class="field" value={picked} disabled={!existing} onChange={(event) => setPicked(event.currentTarget.value)}>
                {free.map((one) => (
                  <option key={one} value={one}>
                    {one}
                  </option>
                ))}
              </select>
              <span class="mu">{t("已在其他工作树中检出的分支不可选。")}</span>
            </>
          )}
        </div>
      </div>
      <div class="nt-place">
        <span>{t("位置")}</span>
        <input class="field" value={dir} placeholder={t("工作树的目录")} spellcheck={false} onInput={(event) => (setPlace(event.currentTarget.value), setProblem(null))} />
      </div>
      <label class="chk nt-open">
        <input type="checkbox" checked={openAfter} onChange={() => setOpenAfter(!openAfter)} />
        {t("创建后打开")}
      </label>
      {problem && <p class="pt-why bad">{problem}</p>}
      <div class="dbtns">
        <button class="btn" onClick={props.onClose}>
          {t("取消")}
        </button>
        <button class="btn pri" onClick={() => void submit()}>
          {t("新建")}
        </button>
      </div>
    </Dialog>
  );
}

/** 移除一个工作树：目录会被删掉，所以先说清楚；里面有没提交的改动时要勾「仍然移除」。 */
function RemoveTreeDialog(props: { tree: TreeRow; changes: number; onClose: () => void }) {
  const { tree, changes } = props;
  const [force, setForce] = useState(false);
  let text = tf("目录 {dir} 将被删除。", { dir: tree.dir });
  if (tree.branch) text += tf("分支 {branch} 保留。", { branch: tree.branch });
  return (
    <Dialog title={tf("移除工作树 {name}？", { name: tree.name })} onClose={props.onClose}>
      <p class="nt-lead">{text}</p>
      {changes > 0 && (
        <div class="rt-warn">
          <p>{tf("{n} 个未提交的改动，移除后无法恢复。", { n: changes })}</p>
          <label class="chk">
            <input type="checkbox" checked={force} onChange={() => setForce(!force)} />
            {t("仍然移除")}
          </label>
        </div>
      )}
      <div class="dbtns">
        <button class="btn" onClick={props.onClose}>
          {t("取消")}
        </button>
        <button
          class="btn dgr"
          disabled={changes > 0 && !force}
          onClick={() => {
            props.onClose();
            void removeTree(tree, force);
          }}
        >
          {t("移除")}
        </button>
      </div>
    </Dialog>
  );
}

// ---------- 子仓库 ----------

export function SubreposPane(props: { repo: string }) {
  const { repo } = props;
  const found = subrepos.value[repo];
  const [summaries, setSummaries] = useState<Record<string, Summary>>({});
  const [filter, setFilter] = useState("");
  const [onlyChanged, setOnlyChanged] = useState(false);
  const [bulk, setBulk] = useState<{ label: string; done: number; total: number } | null>(null);
  const [round, setRound] = useState(0);
  useEffect(() => {
    if (!found) void findSubrepos(repo);
  }, [repo, found === undefined]);
  // 刷新：重新找子仓库
  const reloaded = useRef(reloads.value);
  useEffect(() => {
    if (reloaded.current === reloads.value) return;
    reloaded.current = reloads.value;
    void findSubrepos(repo);
  }, [reloads.value]);
  const list = found?.repos ?? [];
  useEffect(() => {
    let gone = false;
    void summarize(list.map((relative) => subPath(repo, relative))).then(
      (got) => !gone && setSummaries(got),
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [list.join("|"), generation.value, round, reloads.value]);
  const changed = list.filter((relative) => (summaries[subPath(repo, relative)]?.changes ?? 0) > 0).length;
  const needle = filter.trim().toLowerCase();
  const shown = list.filter(
    (relative) => (!needle || relative.toLowerCase().includes(needle)) && (!onlyChanged || (summaries[subPath(repo, relative)]?.changes ?? 0) > 0),
  );
  const run = async (pull: boolean) => {
    if (bulk) return;
    const label = pull ? t("全部拉取") : t("全部获取");
    setBulk({ label, done: 0, total: list.length });
    try {
      await bulkSubs(repo, pull, summaries, (done, total) => setBulk({ label, done, total }));
    } finally {
      setBulk(null);
      setRound((n) => n + 1);
    }
  };
  const lines: Line[] = shown.map((relative) => {
    const full = subPath(repo, relative);
    const s = summaries[full];
    const enter = () => enterChild(repo, full, "subrepo");
    return {
      key: relative,
      name: leaf(relative),
      tags: [],
      short: relative,
      full,
      branch: s && !s.error ? branchText(s.branch, s.head, false) : "",
      detached: !!s && !s.error && !s.branch,
      gone: false,
      own: false,
      summary: s,
      enter,
      items: () => [
        { text: t("进入此仓库"), run: enter },
        { text: t("在此新建终端"), head: true },
        ...termMenu(full, leaf(relative)).map((item) => ("sep" in item || item.head ? item : { ...item, sub: true })),
        { text: t("在文件页中打开"), icon: "files", run: () => openInFiles(full, "", { dir: true }) },
        { sep: true },
        { text: t("复制路径"), icon: "copy", run: () => void navigator.clipboard?.writeText(full) },
      ],
    };
  });
  const empty = !found ? t("正在查找子仓库…") : list.length === 0 ? t("未找到子仓库") : t("没有匹配的子仓库");
  return (
    <div class="tp">
      <div class="tp-bar">
        <b>{t("子仓库")}</b>
        <label class="f tp-filter">
          <Icon name="search" />
          <input type="text" value={filter} placeholder={t("过滤子仓库…")} spellcheck={false} onInput={(event) => setFilter(event.currentTarget.value)} />
        </label>
        <span class="seg">
          <button class={onlyChanged ? "" : "on"} onClick={() => setOnlyChanged(false)}>
            {tf("全部 {n}", { n: list.length })}
          </button>
          <button class={onlyChanged ? "on" : ""} onClick={() => setOnlyChanged(true)}>
            {tf("有改动 {n}", { n: changed })}
          </button>
        </span>
        <span class="sp" />
        {bulk ? (
          <span class="mu">{tf("{label}：{done}/{total}", bulk)}</span>
        ) : (
          <>
            <button class="btn sm" title={t("各子仓库：git fetch --all")} disabled={list.length === 0} onClick={() => void run(false)}>
              {t("全部获取")}
            </button>
            <button class="btn sm" title={t("仅快进（git pull --ff-only）")} disabled={list.length === 0} onClick={() => void run(true)}>
              {t("全部拉取")}
            </button>
          </>
        )}
        <button
          class="ib"
          title={t("重新扫描子仓库")}
          onClick={() => {
            subrepos.value = { ...subrepos.value, [repo]: undefined };
            setRound((n) => n + 1);
          }}
        >
          <Icon name="refresh" />
        </button>
      </div>
      <Table first={t("仓库")} lines={lines} empty={empty} />
      {found?.truncated && <p class="tp-note">{t("目录过多，子仓库未全部列出。")}</p>}
    </div>
  );
}
