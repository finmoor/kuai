// 比较（同电脑版 fr-git/src/repo/compare.rs）：两个提交、分支、标签，或它们和本地修改之间差在哪。顶上选基准、对比两端
// （可交换、可从共同祖先比较），左边「文件」「提交」两栏，右边选中文件的改动。两端按仓库记着，点「关闭」才清掉。
import { signal } from "@preact/signals";
import { useEffect, useState } from "preact/hooks";
import { changes, gitUrl, head, refs, type Branch } from "./gitState";
import { patchItems } from "./gitPatch";
import { FileDiffCard, FileRow, sidesOf, type Changed, type DiffEnds, type End } from "./GitFileDiff";
import { FileList, TreeToggle } from "./GitTree";
import { commitFileMenu, when } from "./GitLog";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { connection, go, narrow } from "./state";
import { fail, input, Item, menu, Popup, reason, type MenuEntry } from "./ui";

/** 比较的一端：本地修改，或一个能解析成提交的名字（分支、远程分支、标签、HEAD、哈希）。 */
export type Side = { worktree: true } | { rev: string; kind: "head" | "branch" | "remote" | "tag" | "commit" };

interface Pair {
  base: Side;
  other: Side;
  fromBase: boolean;
}

/** 各仓库正在比的两端。 */
const pairs = signal<Record<string, Pair>>({});

function sideName(side: Side): string {
  if ("worktree" in side) return t("本地修改");
  return side.kind === "commit" ? side.rev.slice(0, 8) : side.rev;
}

function endOf(side: Side): End {
  return "worktree" in side ? "worktree" : { commit: side.rev };
}

/** 从菜单进来：`base` 当基准，`other` 当对比。 */
export function compareEnds(repo: string, base: Side, other: Side): void {
  pairs.value = { ...pairs.value, [repo]: { base, other, fromBase: pairs.value[repo]?.fromBase ?? false } };
  go(gitUrl(repo, "/compare"));
}

/** 当前分支这一端（分离的 HEAD 是 HEAD）。 */
export function currentSide(): Side {
  const branch = head.value?.branch;
  return branch ? { rev: branch, kind: "branch" } : { rev: "HEAD", kind: "head" };
}

/** 两端还没定时挑一对常用的：main（或 master）对当前分支；当前分支有上游又有出入的，上游对它；都没有是 HEAD 对本地修改。 */
function defaultPair(): Pair {
  const branches = refs.value?.branches ?? [];
  const flat: Branch[] = [];
  const walk = (nodes: typeof branches) =>
    nodes.forEach((node) => {
      if (node.branch) flat.push(node.branch);
      walk(node.children ?? []);
    });
  walk(branches);
  const current = flat.find((one) => one.current);
  for (const main of ["main", "master"]) {
    if (flat.some((one) => one.name === main) && current?.name !== main) {
      return { base: { rev: main, kind: "branch" }, other: currentSide(), fromBase: false };
    }
  }
  if (current?.upstream && !current.gone && ((current.ahead ?? 0) > 0 || (current.behind ?? 0) > 0)) {
    return { base: { rev: current.upstream, kind: "remote" }, other: currentSide(), fromBase: false };
  }
  return { base: { rev: "HEAD", kind: "head" }, other: { worktree: true }, fromBase: false };
}

interface CommitRow {
  id: string;
  parents: string[];
  author: string;
  time: number;
  subject: string;
}

interface Compared {
  ahead: number;
  behind: number;
  ahead_commits: CommitRow[];
  behind_commits: CommitRow[];
  merge_base?: string;
}

/** 选一端的下拉：本地修改、HEAD、分支、远程分支、标签，或填一个提交。 */
function SidePicker(props: { repo: string; side: Side; onPick: (side: Side) => void }) {
  const [filter, setFilter] = useState("");
  const view = refs.value;
  const branches: string[] = [];
  const walk = (nodes: NonNullable<typeof view>["branches"], into: string[]) =>
    nodes.forEach((node) => {
      if (node.branch) into.push(node.branch.name);
      walk(node.children ?? [], into);
    });
  if (view) walk(view.branches, branches);
  const remotes: string[] = [];
  view?.remotes.forEach((remote) => walk(remote.children, remotes));
  const tags = view?.tags.map((tag) => tag.name) ?? [];
  const needle = filter.trim().toLowerCase();
  const keep = (name: string) => !needle || name.toLowerCase().includes(needle);
  const choose = async (close: () => void) => {
    close();
    const typed = await input({ title: t("指定提交"), value: "", placeholder: t("提交哈希或分支、标签名称"), action: t("确定") });
    const rev = typed?.trim();
    if (!rev) return;
    if (rev.startsWith("-")) return fail(t("不能以 - 开头"));
    try {
      const got = await connection()?.call<{ items: { id: string }[] }>("repo.commit.get", { repo: props.repo, ids: [rev] });
      if (!got?.items[0]) return fail(tf("找不到提交 {typed}", { typed: rev }));
      props.onPick({ rev: got.items[0].id, kind: "commit" });
    } catch {
      fail(tf("找不到提交 {typed}", { typed: rev }));
    }
  };
  return (
    <Popup
      align="left"
      button={(on, toggle) => (
        <button class={`btn cmp-end ${on ? "on" : ""}`} onClick={toggle} title={sideName(props.side)}>
          <Icon name={"worktree" in props.side ? "filePlus" : props.side.kind === "tag" ? "tag" : props.side.kind === "commit" ? "commit" : props.side.kind === "remote" ? "cloud" : "branch"} />
          <span class="lb">{sideName(props.side)}</span>
          <Icon name="down" class="cv" />
        </button>
      )}
    >
      {(close) => {
        const pick = (side: Side) => {
          close();
          setFilter("");
          props.onPick(side);
        };
        return (
          <div class="cmp-pick">
            <input class="field srch" placeholder={t("过滤分支、标签…")} value={filter} onInput={(event) => setFilter(event.currentTarget.value)} />
            <div class="cmp-opts">
              {!needle && <Item text={t("本地修改（工作区）")} icon="filePlus" onClick={() => pick({ worktree: true })} />}
              {!needle && <Item text="HEAD" icon="commit" onClick={() => pick({ rev: "HEAD", kind: "head" })} />}
              {branches.some(keep) && <h4>{t("分支|分组")}</h4>}
              {branches.filter(keep).map((name) => (
                <Item key={`b:${name}`} text={name} icon="branch" onClick={() => pick({ rev: name, kind: "branch" })} />
              ))}
              {remotes.some(keep) && <h4>{t("远程|分组")}</h4>}
              {remotes.filter(keep).map((name) => (
                <Item key={`r:${name}`} text={name} icon="cloud" onClick={() => pick({ rev: name, kind: "remote" })} />
              ))}
              {tags.some(keep) && <h4>{t("标签|分组")}</h4>}
              {tags.filter(keep).map((name) => (
                <Item key={`t:${name}`} text={name} icon="tag" onClick={() => pick({ rev: name, kind: "tag" })} />
              ))}
            </div>
            <Item text={t("指定提交…")} icon="search" onClick={() => void choose(close)} />
          </div>
        );
      }}
    </Popup>
  );
}

export function ComparePane(props: { repo: string }) {
  // 两端还没定时等分支读到再挑，免得先拿「HEAD 对本地修改」读一遍
  if (!pairs.value[props.repo] && !refs.value) return <div class="empty">{t("正在读取…")}</div>;
  return <Compare repo={props.repo} />;
}

function Compare(props: { repo: string }) {
  const { repo } = props;
  const pair = pairs.value[repo] ?? defaultPair();
  const set = (next: Partial<Pair>) => (pairs.value = { ...pairs.value, [repo]: { ...pair, ...next } });
  const [tab, setTab] = useState<"files" | "commits">("files");
  const [files, setFiles] = useState<Changed[] | null>(null);
  const [counts, setCounts] = useState<Compared | null>(null);
  const [error, setError] = useState("");
  const [file, setFile] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const bothWork = "worktree" in pair.base && "worktree" in pair.other;
  const bothRevs = !("worktree" in pair.base) && !("worktree" in pair.other);
  const fromBase = pair.fromBase && bothRevs;
  const ends: DiffEnds = { from: endOf(pair.base), to: endOf(pair.other), ...(fromBase ? { merge_base: true } : {}) };
  // 一端是本地修改时：未跟踪的文件 git 不列，从工作区状态补上
  const untracked = (changes.value?.unstaged ?? []).filter((row) => row.kind === "untracked").map((row) => row.path);
  const key = JSON.stringify([repo, pair, head.value?.history, head.value?.changes]);
  useEffect(() => {
    const live = connection();
    if (!live || bothWork) return;
    let gone = false;
    setError("");
    live.call<{ items: Changed[] }>("repo.diff.files", { repo, ...ends }).then(
      (got) => {
        if (gone) return;
        const extra: Changed[] = [];
        if ("worktree" in pair.other) extra.push(...untracked.map((path) => ({ path, status: "added", untracked: true })));
        if ("worktree" in pair.base) extra.push(...untracked.map((path) => ({ path, status: "deleted", untracked: true })));
        const list = [...got.items, ...extra.filter((one) => !got.items.some((have) => have.path === one.path))];
        setFiles(list);
        setFile((old) => (old && list.some((one) => one.path === old) ? old : narrow.value ? null : (list[0]?.path ?? null)));
      },
      (err) => !gone && (setFiles([]), setError(tf("读取改动失败：{err}", { err: reason(err) }))),
    );
    // 两边各自独有的提交：本地修改那一端按 HEAD 数
    const rev = (side: Side) => ("worktree" in side ? "HEAD" : side.rev);
    live.call<Compared>("repo.compare", { repo, base: rev(pair.base), other: rev(pair.other) }).then(
      (got) => !gone && setCounts(got),
      () => !gone && setCounts(null),
    );
    return () => {
      gone = true;
    };
  }, [key]);
  const needle = filter.trim().toLowerCase();
  const shown = (files ?? []).filter((one) => !needle || one.path.toLowerCase().includes(needle));
  const picked = files?.find((one) => one.path === file);
  // 未跟踪的文件：从无比到工作区（交换了方向就反过来）
  const fileEnds = (one: Changed): DiffEnds =>
    !one.untracked ? ends : one.status === "added" ? { from: "empty", to: "worktree" } : { from: "worktree", to: "empty" };
  const commitList = (title: string, rows: CommitRow[], total: number) => (
    <>
      <div class="gs">
        {title}
        <span class="n">{total}</span>
      </div>
      {rows.map((row) => (
        <div key={row.id} class="cmp-commit" onClick={() => go(gitUrl(repo, `/commit/${row.id}`))} title={row.id}>
          <span class="tx">{row.subject}</span>
          <span class="au">{row.author}</span>
          <span class="tm">{when(row.time)}</span>
          <span class="id">{row.id.slice(0, 7)}</span>
        </div>
      ))}
      {total > rows.length && <div class="cmp-more">{tf("仅列出最近 {n} 个", { n: rows.length })}</div>}
    </>
  );
  return (
    <div class={`cmp ${picked ? "has-file" : ""}`}>
      <div class="cmp-bar">
        <span class="cmp-l">{t("基准")}</span>
        <SidePicker repo={repo} side={pair.base} onPick={(base) => set({ base })} />
        <button class="ib" title={t("交换两边")} onClick={() => set({ base: pair.other, other: pair.base })}>
          <Icon name="swap" />
        </button>
        <span class="cmp-l">{t("对比")}</span>
        <SidePicker repo={repo} side={pair.other} onPick={(other) => set({ other })} />
        <button
          class={`ib ${fromBase ? "on" : ""}`}
          disabled={!bothRevs}
          title={
            bothRevs
              ? tf("只看 {other} 从共同祖先以来的改动，不含 {base} 上之后的提交", { other: sideName(pair.other), base: sideName(pair.base) })
              : t("一端是本地修改时不可用")
          }
          onClick={() => set({ fromBase: !pair.fromBase })}
        >
          <Icon name="merge" />
        </button>
        <span class="sp" />
        {counts && !bothWork && (
          <span class="cmp-sum">
            ↑{counts.ahead} ↓{counts.behind} · {tf("{n} 个文件", { n: files?.length ?? 0 })}
          </span>
        )}
        {!bothWork && (
          <button class="btn" onClick={(event) => menu(event.currentTarget, patchItems({ kind: "range", from: ends.from, to: ends.to, merge_base: ends.merge_base }))}>
            {t("补丁")}
          </button>
        )}
        <button
          class="btn"
          onClick={() => {
            const next = { ...pairs.value };
            delete next[repo];
            pairs.value = next;
            go(gitUrl(repo, "/log"));
          }}
        >
          {t("关闭")}
        </button>
      </div>
      {bothWork ? (
        <div class="empty">{t("两端均为本地修改，无法比较。")}</div>
      ) : (
        <div class="cmp-main">
          <div class="cmp-side">
            <div class="cmp-tabs">
              <button class={tab === "files" ? "on" : ""} onClick={() => setTab("files")}>
                {t("文件")}
                <span class="n">{files?.length ?? ""}</span>
              </button>
              <button class={tab === "commits" ? "on" : ""} onClick={() => setTab("commits")}>
                {t("提交|分栏")}
                <span class="n">{counts ? counts.ahead + counts.behind : ""}</span>
              </button>
            </div>
            {tab === "files" ? (
              <>
                <div class="cmp-fbar">
                  <label class="gfilter">
                    <Icon name="search" />
                    <input type="text" placeholder={t("过滤文件…")} value={filter} spellcheck={false} onInput={(event) => setFilter(event.currentTarget.value)} />
                  </label>
                  <TreeToggle />
                </div>
                <div class="cmp-list">
                  {error && <div class="gnone bad">{error}</div>}
                  {files === null && !error && <div class="gnone">{t("正在读取…")}</div>}
                  {files && files.length === 0 && !error && <div class="gnone">{t("两端没有差异。")}</div>}
                  {files && files.length > 0 && shown.length === 0 && <div class="gnone">{t("没有匹配的文件")}</div>}
                  <FileList
                    items={shown}
                    filtering={filter.trim() !== ""}
                    render={(one, depth) => (
                      <FileRow
                        key={one.path}
                        file={one}
                        depth={depth}
                        on={one.path === file}
                        onClick={() => setFile(one.path)}
                        onMenu={
                          "worktree" in pair.other
                            ? undefined
                            : (event) => menu(event, commitFileMenu(repo, (pair.other as { rev: string }).rev, undefined, one))
                        }
                      />
                    )}
                  />
                </div>
              </>
            ) : (
              <div class="cmp-list">
                {counts ? (
                  <>
                    {commitList(tf("仅 {name} 有", { name: sideName(pair.other) }), counts.ahead_commits, counts.ahead)}
                    {commitList(tf("仅 {name} 有", { name: sideName(pair.base) }), counts.behind_commits, counts.behind)}
                  </>
                ) : (
                  <div class="gnone">{t("正在读取…")}</div>
                )}
              </div>
            )}
          </div>
          {picked ? (
            <FileDiffCard
              key={`${key}:${picked.path}`}
              repo={repo}
              ends={fileEnds(picked)}
              file={picked}
              sides={sidesOf(fileEnds(picked), picked, fromBase ? counts?.merge_base : undefined)}
              onClose={() => setFile(null)}
            />
          ) : (
            !narrow.value && <div class="dcard empty">{t("选择文件以查看改动")}</div>
          )}
        </div>
      )}
    </div>
  );
}

/**
 * 比较的入口，点的这一项当基准：提交右键「与 HEAD 比较」「与本地修改比较」；分支、标签右键「与当前分支比较」（就是当前
 * 分支的不列）「与本地修改比较」。
 */
export function compareItems(repo: string, side: Exclude<Side, { worktree: true }>, isCurrent = false): MenuEntry[] {
  const items: MenuEntry[] = [];
  if (side.kind === "commit") {
    items.push({ text: t("与 HEAD 比较"), run: () => compareEnds(repo, side, { rev: "HEAD", kind: "head" }) });
  } else if (!isCurrent) {
    const current = currentSide();
    const detached = !("worktree" in current) && current.kind === "head";
    items.push({ text: detached ? t("与 HEAD 比较") : t("与当前分支比较"), run: () => compareEnds(repo, side, current) });
  }
  items.push({ text: t("与本地修改比较"), run: () => compareEnds(repo, side, { worktree: true }) });
  return items;
}
