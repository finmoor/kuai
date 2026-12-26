// 工作树、子仓库两页（同电脑版 worktrees.rs、subs.rs 的总览）：左边列着每个在哪个分支、有几个改动、和上游差几个
// 提交，点一个在旁边看它的详情，双击、点「进入」进到它的 Git 页。工作树上面可以新建、清理，子仓库上面可以过滤、
// 全部获取、全部拉取。
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { worktree_default_path } from "./core/fr_web";
import { dirtyIn, openInFiles } from "./filesState";
import { stamp } from "./gitTime";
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
import { busy, current, gitUrl, head, refs, reloads, type Branch, type Node, type RefsView } from "./gitState";
import { refNameError } from "./gitActions";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { Cell, CreateButton, Facts, FilterField, Info, ListPage, MoreButton, Note, Nt, Row, Top } from "./lay";
import { generation, go, groups, narrow } from "./state";
import { termMenu } from "./termMenu";
import { copyText, Dialog, fail, menu, type MenuEntry } from "./ui";

const leaf = (path: string) => path.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? path;

/** 和上游差几个：「↑2 ↓1」「已同步」「无上游」。 */
function sync(s: Summary): string {
  const far = [s.ahead > 0 ? `↑${s.ahead}` : "", s.behind > 0 ? `↓${s.behind}` : ""].filter(Boolean).join(" ");
  return far || (s.upstream ? t("已同步") : t("无上游"));
}

/** 一行右边的两格：几个改动、和上游差几个。 */
function StateCells(props: { of?: Summary }) {
  const s = props.of;
  if (!s) return null;
  if (s.error) return <Cell tone="bad">{t("读取失败")}</Cell>;
  return (
    <>
      {s.changes > 0 && <Cell>{tf("{n} 个改动", { n: s.changes })}</Cell>}
      <Cell class="tr-sync">{sync(s)}</Cell>
    </>
  );
}

/** 详情里的几行：改动、同步、最近提交。 */
function stateFacts(s?: Summary): [string, ComponentChildren][] {
  if (!s) return [[t("改动"), <span class="mu">{t("正在读取…")}</span>]];
  if (s.error) return [[t("改动"), <span class="bad">{s.error}</span>]];
  const rows: [string, ComponentChildren][] = [
    [t("改动"), s.changes === 0 ? t("无") : s.changes],
    [t("同步"), sync(s)],
  ];
  if (s.time !== 0) {
    rows.push([
      t("最近提交"),
      <>
        {s.subject}
        <small>{stamp(s.time)}</small>
      </>,
    ]);
  }
  return rows;
}

/** 路径写成好比的样子：正斜杠、去掉结尾的斜杠，Windows 的不分大小写。 */
function norm(path: string): string {
  const out = path.replace(/\\/g, "/").replace(/\/+$/, "");
  return /^[a-z]:/i.test(out) ? out.toLowerCase() : out;
}

/** 移除前先处理完的（同电脑版 `remove_worktree_dialog`）：锁定、里面的会话还在跑、文件页里有没保存的。 */
function removeBlock(tree: TreeRow): string | null {
  if (tree.locked !== undefined) return t("工作树已锁定，请先解锁。");
  const dir = norm(tree.dir);
  const running = groups.value
    .filter((group) => group.kind !== "scratch" && (norm(group.key) === dir || norm(group.key).startsWith(`${dir}/`)))
    .some((group) => group.sessions.some((row) => row.state !== "exited"));
  if (running) return t("工作树中有终端运行，请先结束。");
  if (dirtyIn(tree.dir) > 0) return t("工作树中有未保存的文件，请先保存或放弃修改。");
  return null;
}

/** 在哪个分支：分离的写提交。 */
function branchOf(branch: string | undefined, sha: string | undefined): string {
  if (branch) return branch;
  return sha ? tf("分离的 HEAD（{head}）", { head: sha.slice(0, 8) }) : t("暂无提交");
}

// ---------- 工作树 ----------

export function WorktreesPane(props: { repo: string; child?: string }) {
  const { repo } = props;
  const list = refs.value ? worktrees() : [];
  const [summaries, setSummaries] = useState<Record<string, Summary>>({});
  const [removing, setRemoving] = useState<TreeRow | null>(null);
  const key = list.map((tree) => `${tree.path}:${tree.head ?? ""}:${tree.branch ?? ""}`).join("|");
  useEffect(() => {
    let gone = false;
    const dirs = list.filter((tree) => tree.prunable === undefined && !tree.bare).map((tree) => tree.dir);
    void summarize(dirs).then(
      (got) => !gone && setSummaries(got),
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [key, generation.value, head.value?.history, reloads.value]);
  const enter = (tree: TreeRow) => {
    if (tree.prunable !== undefined) return fail(t("工作树目录已不存在。"));
    if (!tree.here) enterChild(repo, tree.dir, "worktree");
  };
  const itemsOf = (tree: TreeRow): MenuEntry[] => {
    const copy: MenuEntry = { text: t("复制路径"), run: () => void copyText(tree.dir) };
    if (tree.prunable !== undefined) return [{ text: t("移除记录…"), run: () => void pruneTrees() }, { sep: true }, copy];
    const out: MenuEntry[] = [];
    if (!tree.here) out.push({ text: t("进入此工作树"), run: () => enter(tree) });
    out.push(
      { text: t("在此新建终端"), children: termMenu(tree.dir, tree.name) },
      { text: t("在文件页中打开"), run: () => openInFiles(tree.dir, "", { dir: true }) },
      { sep: true },
      copy,
    );
    if (tree.main) return out;
    out.push(
      { sep: true },
      { text: tree.locked !== undefined ? t("解除锁定") : t("锁定"), run: () => void lockTree(tree, tree.locked === undefined) },
      {
        text: t("移除…"),
        run: () => {
          const why = removeBlock(tree);
          if (why) fail(why);
          else setRemoving(tree);
        },
      },
    );
    return out;
  };
  const stale = staleTrees().length;
  const asked = list.find((tree) => tree.path === props.child);
  const picked = asked ?? list.find((tree) => tree.here) ?? list[0];
  const pick = (tree: TreeRow) => go(gitUrl(repo, `/worktrees/${encodeURIComponent(tree.path)}`), !narrow.value);
  return (
    <>
      <ListPage
        picked={!!asked}
        top={
          <Top>
            <span class="ly-what">{stale > 0 ? tf("{n} 个工作树的目录已不存在", { n: stale }) : t("为同一仓库同时检出多个分支。")}</span>
            {stale > 0 && (
              <button class="btn sm" title={t("移除目录缺失的工作树记录（git worktree prune）")} disabled={!!busy.value} onClick={() => void pruneTrees()}>
                {t("清理…")}
              </button>
            )}
            <span class="sp" />
            <CreateButton text={t("新建工作树…")} disabled={!!busy.value} onClick={() => (newTreeAsk.value = {})} />
          </Top>
        }
        list={
          <div class="ly-rows">
            {list.map((tree) => {
              const gone = tree.prunable !== undefined;
              return (
                <Row
                  key={tree.path}
                  icon="folderGit"
                  title={tree.name}
                  small={branchOf(tree.branch, tree.head)}
                  on={!narrow.value && tree === picked}
                  gone={gone}
                  onPick={() => pick(tree)}
                  onEnter={() => enter(tree)}
                  menu={() => itemsOf(tree)}
                >
                  {tree.locked !== undefined && <Icon name="lock" class="lk" />}
                  {gone ? <Cell tone="warn">{t("目录已不存在")}</Cell> : <StateCells of={summaries[tree.dir]} />}
                </Row>
              );
            })}
          </div>
        }
        detail={picked && <TreeDetail tree={picked} summary={summaries[picked.dir]} enter={() => enter(picked)} items={() => itemsOf(picked)} />}
      />
      {removing && <RemoveTreeDialog tree={removing} changes={summaries[removing.dir]?.changes ?? 0} onClose={() => setRemoving(null)} />}
    </>
  );
}

function TreeDetail(props: { tree: TreeRow; summary?: Summary; enter: () => void; items: () => MenuEntry[] }) {
  const { tree } = props;
  const gone = tree.prunable !== undefined;
  const said = [
    tree.here && t("当前"),
    tree.made_by,
    tree.locked !== undefined && (tree.locked ? tf("已锁定：{reason}", { reason: tree.locked }) : t("已锁定：清理时保留")),
  ].filter(Boolean);
  return (
    <Info
      at={tree.path}
      title={tree.name}
      meta={said.length > 0 && said.map((one) => <span key={String(one)}>{one}</span>)}
      acts={
        <>
          {!tree.here && !gone && (
            <button class="btn sm pri" onClick={props.enter}>
              {t("进入此工作树")}
            </button>
          )}
          {gone ? (
            <button class="btn sm" disabled={!!busy.value} onClick={() => void pruneTrees()}>
              {t("移除记录…")}
            </button>
          ) : (
            <TermButton dir={tree.dir} name={tree.name} />
          )}
          <MoreButton items={props.items} />
        </>
      }
    >
      <Facts
        rows={[
          [t("分支"), branchOf(tree.branch, tree.head)],
          [t("目录"), <code>{tree.dir}</code>],
          ...(gone ? [[t("状态"), t("目录已不存在")] as [string, string]] : stateFacts(props.summary)),
        ]}
      />
    </Info>
  );
}

/** 「在此新建终端」：点开选预设。 */
function TermButton(props: { dir: string; name: string }) {
  return (
    <button class="btn sm" onClick={(event) => menu(event.currentTarget, termMenu(props.dir, props.name))}>
      {t("在此新建终端")}
    </button>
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
export function NewTreeDialog(props: { repo: string; branch?: string; from?: string; onClose: () => void }) {
  const { repo } = props;
  const trees = worktrees();
  const branches = localBranches();
  // 能选的已有分支：没在任何工作树里检出的本地分支
  const free = branches.map((branch) => branch.name).filter((name) => !trees.some((tree) => tree.branch === name));
  const preset = props.branch && free.includes(props.branch) ? props.branch : undefined;
  const [existing, setExisting] = useState(!!preset);
  const [picked, setPicked] = useState(preset ?? free[0] ?? "");
  const [name, setName] = useState((props.from && props.branch) || "");
  const [base, setBase] = useState(props.from ?? head.value?.branch ?? "");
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
  // 同电脑版 worktrees.rs 的新建对话框：宽 540，两种做法二选一，没选的那一组灰着
  return (
    <Dialog title={t("新建工作树")} onClose={props.onClose} width={540}>
      <form
        class="nt-body"
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <p class="nt-lead">{t("为同一仓库同时检出多个分支。")}</p>
        <div class="nt-group">
          <label class="pt-radio">
            <input type="radio" name="nt-mode" checked={!existing} onChange={() => (setExisting(false), setProblem(null))} />
            {t("新建分支")}
          </label>
          <div class="nt-row">
            <input
              class="field nt-name"
              value={name}
              disabled={existing}
              placeholder={t("分支名称，例如 feature/login")}
              spellcheck={false}
              autoFocus={!preset}
              onInput={(event) => (setName(event.currentTarget.value), setProblem(null))}
            />
            <span class="nt-on">{t("基于")}</span>
            <input class="field nt-base" value={base} disabled={existing} placeholder={t("留空使用 HEAD")} spellcheck={false} onInput={(event) => setBase(event.currentTarget.value)} />
          </div>
        </div>
        <div class="nt-group">
          <label class="pt-radio">
            <input type="radio" name="nt-mode" checked={existing} disabled={free.length === 0} onChange={() => (setExisting(true), setProblem(null))} />
            {t("已有分支")}
          </label>
          <div class="nt-col">
            {free.length === 0 ? (
              <span class="mu">{t("本地分支均已在工作树中检出。")}</span>
            ) : (
              <>
                <button
                  type="button"
                  class="field nt-pick"
                  disabled={!existing}
                  onClick={(event) =>
                    menu(
                      event.currentTarget,
                      free.map((one) => ({ text: one, on: one === picked, run: () => (setPicked(one), setExisting(true)) })),
                      { min: 360, max: 320 },
                    )
                  }
                >
                  <span class="tx">{picked}</span>
                  <Icon name="down" />
                </button>
                <span class="mu">{t("已在其他工作树中检出的分支不可选。")}</span>
              </>
            )}
          </div>
        </div>
        <div class="nt-col nt-place">
          <span>{t("位置")}</span>
          <input class="field" value={dir} placeholder={t("工作树的目录")} spellcheck={false} onInput={(event) => (setPlace(event.currentTarget.value), setProblem(null))} />
        </div>
        <label class="chk">
          <input type="checkbox" checked={openAfter} onChange={() => setOpenAfter(!openAfter)} />
          {t("创建后打开")}
        </label>
        {problem && <p class="nt-bad">{problem}</p>}
        <div class="dbtns">
          <button type="button" class="btn" onClick={props.onClose}>
            {t("取消")}
          </button>
          <button type="submit" class="btn pri">
            {t("创建")}
          </button>
        </div>
      </form>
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

export function SubreposPane(props: { repo: string; child?: string }) {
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
  const enter = (relative: string) => enterChild(repo, subPath(repo, relative), "subrepo");
  const itemsOf = (relative: string): MenuEntry[] => {
    const full = subPath(repo, relative);
    return [
      { text: t("进入此仓库"), run: () => enter(relative) },
      { text: t("在此新建终端"), children: termMenu(full, leaf(relative)) },
      { text: t("在文件页中打开"), run: () => openInFiles(full, "", { dir: true }) },
      { sep: true },
      { text: t("复制路径"), run: () => void copyText(full) },
    ];
  };
  const branchAt = (relative: string) => {
    const s = summaries[subPath(repo, relative)];
    return s && !s.error ? branchOf(s.branch, s.head) : "";
  };
  const asked = shown.find((relative) => relative === props.child);
  const picked = asked ?? shown[0];
  const pick = (relative: string) => go(gitUrl(repo, `/subrepos/${encodeURIComponent(relative)}`), !narrow.value);
  // 先写在做的（全部获取、拉取几个了），再写正在查找
  const progress = bulk ? tf("{label}：{done}/{total}", bulk) : !found ? t("正在查找子仓库…") : "";
  const top = (
    <Top>
      <span class="seg">
        <button class={onlyChanged ? "" : "on"} onClick={() => setOnlyChanged(false)}>
          {tf("全部 {n}", { n: list.length })}
        </button>
        <button class={onlyChanged ? "on" : ""} onClick={() => setOnlyChanged(true)}>
          {tf("有改动 {n}", { n: changed })}
        </button>
      </span>
      <FilterField search value={filter} placeholder={t("过滤子仓库…")} onInput={setFilter} />
      <span class="tr-prog">
        {progress && (
          <>
            <i class="spin sm" />
            <span>{progress}</span>
          </>
        )}
      </span>
      <button class="btn sm" title={t("各子仓库：git fetch --all")} disabled={!!bulk} onClick={() => void run(false)}>
        {t("全部获取")}
      </button>
      <button class="btn sm" title={t("仅快进（git pull --ff-only）")} disabled={!!bulk} onClick={() => void run(true)}>
        {t("全部拉取")}
      </button>
      <button
        class="ib"
        title={t("重新扫描子仓库")}
        disabled={!found}
        onClick={() => {
          subrepos.value = { ...subrepos.value, [repo]: undefined };
          setRound((n) => n + 1);
        }}
      >
        <Icon name="refresh" />
      </button>
    </Top>
  );
  if (!picked) {
    return (
      <div class="ly-page">
        {top}
        <Note text={!found ? t("正在查找子仓库…") : list.length === 0 ? t("未找到子仓库") : t("没有匹配的子仓库")} />
      </div>
    );
  }
  const branch = branchAt(picked);
  return (
    <ListPage
      picked={!!asked}
      top={top}
      list={
        <div class="ly-rows">
          {shown.map((relative) => (
            <Row
              key={relative}
              icon="layers"
              title={leaf(relative)}
              small={[branchAt(relative), relative.includes("/") ? relative.slice(0, relative.lastIndexOf("/")) : ""].filter(Boolean).join(" · ")}
              on={!narrow.value && relative === picked}
              onPick={() => pick(relative)}
              onEnter={() => enter(relative)}
              menu={() => itemsOf(relative)}
            >
              <StateCells of={summaries[subPath(repo, relative)]} />
            </Row>
          ))}
          {found?.truncated && <Nt>{t("目录过多，子仓库未全部列出。")}</Nt>}
        </div>
      }
      detail={
        <Info
          at={picked}
          title={leaf(picked)}
          acts={
            <>
              <button class="btn sm pri" onClick={() => enter(picked)}>
                {t("进入此仓库")}
              </button>
              <TermButton dir={subPath(repo, picked)} name={leaf(picked)} />
              <MoreButton items={() => itemsOf(picked)} />
            </>
          }
        >
          <Facts rows={[branch !== "" && [t("分支"), branch], [t("目录"), <code>{picked}</code>], ...stateFacts(summaries[subPath(repo, picked)])]} />
        </Info>
      }
    />
  );
}
