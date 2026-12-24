// Git 页 → 合并请求（同电脑版 fr-git/src/repo/requests.rs）：列表和详情、创建的框；顶栏、左栏、提交行旁边的小牌，和
// 点小牌弹出的卡片。读什么、写什么由 forge.ts 和核心定。
import { signal } from "@preact/signals";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { ApiError } from "./conn";
import { forge_draft } from "./core/fr_web";
import {
  addCreated,
  cardOf,
  focusChecks,
  forges,
  listOf,
  marks,
  moreOf,
  openRequest,
  openSite,
  pickRemote,
  refreshChecks,
  refreshRequests,
  requestOf,
  showTab,
  spot,
  spots,
  TABS,
  type CheckKind,
  type CheckLine,
  type ForgeCard,
  type ForgeMark,
  type ForgeNotice,
  type RequestKind,
  type RequestLine,
  type Tab,
} from "./forge";
import { checkoutBranch, checkoutRemote, fetchFrom, pushForRequest } from "./gitActions";
import { compareEnds, type Side } from "./GitCompare";
import { FileRow, type Changed } from "./GitFileDiff";
import { Who } from "./GitLog";
import { allRefs, busy, cancelBusy, rtick, type Branch, type Node } from "./gitState";
import { stamp } from "./gitTime";
import { hasTreesItem, newTreeAsk, treeHolding } from "./gitTrees";
import { createRequest, creating, openWeb, requestUrl } from "./gitWeb";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { connection, generation, go, link, narrow } from "./state";
import { autofocus, Cancel, Check, copyText, Dialog, menu, type MenuEntry, reason, say, useDismiss } from "./ui";
import "./forge.css";

const TAB_NAMES: Record<Tab, () => string> = {
  open: () => t("打开|合并请求"),
  merged: () => t("已合并"),
  closed: () => t("已关闭|合并请求"),
};

/** 图标，样式名 */
const CHECKS: Record<CheckKind, [string, string]> = {
  none: ["", ""],
  pass: ["circleCheck", "ok"],
  fail: ["circleX", "bad"],
  running: ["loaderCircle", "run"],
  skipped: ["circleMinus", "off"],
};
const REQUESTS: Record<RequestKind, string> = { open: "pr", draft: "pr", merged: "merge", closed: "prClosed" };
/** 核心给的 Lucide 名字 → 这里的 */
const NOTICES: Record<string, string> = { "key-round": "keyRound", package: "pkg", "triangle-alert": "triangleAlert" };

function CheckIcon(props: { kind: CheckKind }) {
  const [icon, tone] = CHECKS[props.kind];
  return icon ? <Icon name={icon} class={`px-ck ${tone}`} /> : null;
}

function RequestIcon(props: { kind: RequestKind }) {
  return <Icon name={REQUESTS[props.kind]} class={`px-pr ${props.kind}`} />;
}

function openUrl(url: string): void {
  if (url) window.open(url, "_blank", "noopener");
}

// ---------- 分支、提交旁边的小牌 ----------

/** 弹着的卡片：从哪处点开的，摆在它旁边。 */
interface Card {
  key: string;
  at: DOMRect;
  mark: ForgeMark;
  /** 没有合并请求时写哪个分支；空的照提交找 */
  branch: string;
}
const card = signal<Card | null>(null);

/** 一处小牌的点法：点了弹卡片，再点收起；不算点了它所在的那一行。 */
function popOn(key: string, mark: ForgeMark, branch = "") {
  const stop = (event: Event) => event.stopPropagation();
  return {
    title: mark.tip,
    onClick: (event: MouseEvent) => {
      event.stopPropagation();
      const at = (event.currentTarget as HTMLElement).getBoundingClientRect();
      card.value = card.value?.key === key ? null : { key, at, mark, branch };
    },
    onDblClick: stop,
    onMouseDown: stop,
  };
}

/** 同上，画在一行里面的（行自己能点，不能套 `button`）。 */
function popIn(key: string, mark: ForgeMark, branch = "") {
  const on = popOn(key, mark, branch);
  return {
    ...on,
    role: "button" as const,
    tabIndex: 0,
    onKeyDown: (event: KeyboardEvent) => {
      if (event.key !== "Enter" && event.key !== " ") return;
      event.preventDefault();
      event.stopPropagation();
      (event.currentTarget as HTMLElement).click();
    },
  };
}

const lit = (key: string) => (card.value?.key === key ? "on" : "");

/** 顶栏分支名右边：当前分支的合并请求、检查。`bare`：地方不够，只画图标。 */
export function HeadMark(props: { branch: string; bare: boolean }) {
  const mark = marks.value.head;
  if (!mark) return null;
  const { request } = mark;
  return (
    <button class={`px-mr px-popb ${lit("head")}`} {...popOn("head", mark, props.branch)}>
      {request ? (
        <>
          <RequestIcon kind={request.kind} />
          {!props.bare && <b>{request.id}</b>}
          {request.marked && <CheckIcon kind={request.checks} />}
        </>
      ) : (
        <>
          <CheckIcon kind={mark.checks} />
          {!props.bare && <span>{t("检查")}</span>}
        </>
      )}
    </button>
  );
}

/** 左栏分支行尾。`remote`：远程分支（`origin/x`）。 */
export function SideMark(props: { branch: string; remote: boolean }) {
  const mark = (props.remote ? marks.value.remotes : marks.value.branches)[props.branch];
  if (!mark?.request) return null;
  const key = `${props.remote ? "r" : "b"}:${props.branch}`;
  return (
    <span class={`px-mk px-popb ${lit(key)}`} {...popIn(key, mark, props.branch)}>
      <RequestIcon kind={mark.request.kind} />
      {mark.request.marked && <CheckIcon kind={mark.request.checks} />}
    </span>
  );
}

/** 提交行上的小牌占多宽：引用的牌子让出来。 */
export function markWidth(id: string): number {
  const mark = marks.value.commits[id];
  if (!mark) return 0;
  return mark.request ? 44 + mark.request.id.length * 7 : 26;
}

/** 提交行的引用牌子后面。 */
export function CommitMark(props: { id: string }) {
  const mark = marks.value.commits[props.id];
  if (!mark) return null;
  const key = `c:${props.id}`;
  const { request } = mark;
  if (!request) {
    return (
      <span class={`px-mk px-popb ${lit(key)}`} {...popIn(key, mark)}>
        <CheckIcon kind={mark.checks} />
      </span>
    );
  }
  return (
    <span class={`rchip px-rmr px-popb ${lit(key)}`} {...popIn(key, mark)}>
      <RequestIcon kind={request.kind} />
      {request.id}
      {request.marked && <CheckIcon kind={request.checks} />}
    </span>
  );
}

// ---------- 检查 ----------

/** 各项检查；点了在网页上看。 */
function CheckRows(props: { items: CheckLine[] }) {
  return (
    <>
      {props.items.map((one, at) => (
        <button
          key={`${at}:${one.name}`}
          class="px-cr"
          title={one.url ? tf("在网页上查看 {name}", { name: one.name }) : one.name}
          disabled={!one.url}
          onClick={() => openUrl(one.url)}
        >
          <CheckIcon kind={one.kind} />
          <span class="nm">{one.name}</span>
          <span class="t">{one.note}</span>
          {one.url && <Icon name="ext" class="go" />}
        </button>
      ))}
    </>
  );
}

/** 没有检查可列时写的。 */
function noChecks(got: ForgeCard): string {
  if (got.trouble && !got.known) return got.trouble;
  return got.known ? t("暂无检查") : t("正在读取…");
}

function RefreshChecks(props: { got: ForgeCard }) {
  const { got } = props;
  return (
    <button class="ib" title={t("刷新")} disabled={got.reading || link.value.phase !== "live"} onClick={() => refreshChecks(got.commit)}>
      <Icon name="refresh" class={got.reading ? "px-turn" : ""} />
    </button>
  );
}

// ---------- 点小牌弹出的卡片 ----------

const WIDE = 372;

function everyBranch(nodes: Node[]): Branch[] {
  return nodes.flatMap((node) => [...(node.branch ? [node.branch] : []), ...everyBranch(node.children ?? [])]);
}

/** 停在提交 `id` 上的分支：本地的在前。`local` 是本地的名字，远程分支的是空的。 */
function branchAt(id: string): { name: string; local: string } | null {
  const all = allRefs.value;
  const mine = everyBranch(all?.branches ?? []).find((one) => one.target === id);
  if (mine) return { name: mine.name, local: mine.name };
  const far = (all?.remotes ?? []).flatMap((one) => everyBranch(one.children)).find((one) => one.target === id);
  return far ? { name: far.name, local: "" } : null;
}

export function CardPop(props: { repo: string }) {
  const open = card.value;
  useDismiss(open !== null, ".px-popb", () => (card.value = null));
  // 列表滚走了、窗口变了：小牌不在那里了
  useEffect(() => {
    if (!open) return;
    const away = (event: Event) => {
      if (!(event.target instanceof Element && event.target.closest(".px-mpop"))) card.value = null;
    };
    window.addEventListener("scroll", away, true);
    window.addEventListener("resize", away);
    return () => {
      window.removeEventListener("scroll", away, true);
      window.removeEventListener("resize", away);
    };
  }, [open]);
  useEffect(() => () => void (card.value = null), [props.repo]);
  return open ? <CardBody key={open.key} card={open} repo={props.repo} /> : null;
}

function CardBody(props: { card: Card; repo: string }) {
  const { repo } = props;
  const { at, mark } = props.card;
  const commit = mark.commit;
  useEffect(() => {
    watch("card", commit);
    return () => watch("card", "");
  }, [commit]);
  const got = cardOf(commit, mark.request?.id ?? "");
  // 摆在小牌下面，放不下的在上面
  const box = useRef<HTMLDivElement>(null);
  const [above, setAbove] = useState(false);
  const rows = got?.checks.items.length ?? 0;
  useLayoutEffect(() => {
    const tall = box.current?.offsetHeight ?? 0;
    setAbove(at.bottom + 6 + tall > window.innerHeight - 8 && at.top > window.innerHeight - at.bottom);
  }, [rows]);
  if (!got) return null;
  const close = () => (card.value = null);
  const left = Math.max(8, Math.min(at.left, window.innerWidth - Math.min(WIDE, window.innerWidth - 16) - 8));
  const place = above ? { bottom: `${window.innerHeight - at.top + 6}px`, top: "auto" } : { top: `${at.bottom + 6}px` };
  const request = got.request ?? mark.request;
  const here = request ? null : props.card.branch ? { name: props.card.branch, local: props.card.branch } : branchAt(commit);
  const home = spot.value;
  const mainOf = allRefs.value?.remotes.find((one) => one.name === home?.remote)?.head;
  return (
    <div ref={box} class="pop px-popb px-mpop" style={{ left: `${left}px`, ...place }}>
      <div class="px-mh">
        {request ? <RequestIcon kind={request.kind} /> : <Icon name="branch" class="px-pr open" />}
        <b title={request?.title ?? here?.name}>{request?.title ?? here?.name ?? commit.slice(0, 8)}</b>
        {request ? <code>{request.id}</code> : <span class="px-rv">{tf("暂无{request}", { request: home?.request ?? "" })}</span>}
      </div>
      {request && (
        <div class="px-ms">
          <span title={`${request.source} → ${request.target}`}>
            {request.source} → {request.target}
          </span>
          {request.kind === "draft" ? (
            <span class="tg">{request.state}</span>
          ) : (
            <span class={`px-rv ${request.kind === "open" ? request.review_tone : ""}`}>{request.kind === "open" ? request.review : request.state}</span>
          )}
        </div>
      )}
      {home?.checks && (
        <>
          <div class="px-ch">
            <span>{t("检查")}</span>
            <code title={t("检查的提交")}>{commit.slice(0, 8)}</code>
            <span class="t">{got.checks.count && tf("{count} 通过", { count: got.checks.count })}</span>
            <RefreshChecks got={got} />
          </div>
          <div class="px-cl">{rows > 0 ? <CheckRows items={got.checks.items} /> : <div class="px-none">{noChecks(got)}</div>}</div>
        </>
      )}
      <div class="px-mf">
        {request ? (
          <>
            <button class="btn bsm" onClick={() => (close(), go(requestUrl(repo, request.id)))}>
              {t("查看详情")}
            </button>
            <button class="btn bsm" onClick={() => (close(), void compareRequest(repo, request))}>
              {t("查看改动")}
            </button>
          </>
        ) : (
          here?.local &&
          here.local !== mainOf && (
            <button class="btn bsm pri" onClick={() => (close(), void createRequest(here.local))}>
              {tf("创建{request}…", { request: home?.request ?? "" })}
            </button>
          )
        )}
        <span class="sp" />
        <button
          class="ib"
          title={t("在网页上查看")}
          onClick={() => (request ? openUrl(request.url) : void openWeb(home?.remote ?? "", "commit", commit))}
        >
          <Icon name="ext" />
        </button>
      </div>
    </div>
  );
}

/** 卡片、详情各看着哪个提交的检查：卡片开着的先算它。 */
const watched = { card: "", detail: "" };
function watch(where: keyof typeof watched, commit: string): void {
  watched[where] = commit;
  focusChecks(watched.card || watched.detail);
}

// ---------- 改动 ----------

/** 合并请求从哪个提交比起。提交还没获取到本地的抛出 `not_found`。 */
async function baseOf(repo: string, line: RequestLine): Promise<string> {
  const live = connection();
  if (!live) throw new Error(t("主机未连接"));
  const state = line.kind === "draft" ? "open" : line.kind;
  const ask = { repo, remote: spot.value?.remote ?? "", target: line.target, head: line.head, state };
  return (await live.call<{ base: string }>("plugin.forge.range", ask)).base;
}

/** 把它的提交获取到本地。别的仓库来的、来源分支多半已经删了的，只取那一个提交。 */
function fetchRequest(line: RequestLine): Promise<boolean> {
  const alone = line.fork || line.kind === "merged" || line.kind === "closed";
  return fetchFrom(spot.value?.remote ?? "", alone ? line.head : undefined);
}

const missing = (err: unknown) => err instanceof ApiError && err.code === "not_found";

/** 在「比较」中看它的改动；`file` 是选中哪个文件。 */
async function compareRequest(repo: string, line: RequestLine, file?: string): Promise<void> {
  let base: string;
  try {
    base = await baseOf(repo, line);
  } catch (err) {
    const again = async () => {
      if (await fetchRequest(line)) void compareRequest(repo, line, file);
    };
    say({ text: reason(err), ...(missing(err) ? { actions: [{ label: t("获取"), run: () => void again() }] } : {}) });
    return;
  }
  const remote = spot.value?.remote ?? "";
  const tips = new Map((allRefs.value?.remotes ?? []).flatMap((one) => everyBranch(one.children)).map((one) => [one.name, one.target]));
  const head: Side = { rev: line.head, kind: "commit" };
  const live = line.kind === "open" || line.kind === "draft";
  const target = `${remote}/${line.target}`;
  // 打开着的用分支的名字，从共同祖先比起；已经合并、关闭了的用两个提交
  if (!live || !tips.has(target)) return compareEnds(repo, { rev: base, kind: "commit" }, head, { file, fromBase: false });
  const source = `${remote}/${line.source}`;
  const other: Side = !line.fork && tips.get(source) === line.head ? { rev: source, kind: "remote" } : head;
  compareEnds(repo, { rev: target, kind: "remote" }, other, { file, fromBase: true });
}

/** 一个合并请求改了哪些文件。 */
interface Files {
  items?: Changed[];
  error?: string;
  /** 提交还没获取到本地 */
  missing?: boolean;
}

function useFiles(repo: string, line: RequestLine): [Files, () => void] {
  const [got, setGot] = useState<Files>({});
  const [round, setRound] = useState(0);
  const key = `${line.id}:${line.head}:${line.target}:${line.kind}`;
  const seen = useRef("");
  useEffect(() => {
    let gone = false;
    if (seen.current !== key) setGot({});
    seen.current = key;
    const read = async () => {
      try {
        const base = await baseOf(repo, line);
        const ends = { from: { commit: base }, to: { commit: line.head } };
        const files = await connection()?.call<{ items: Changed[] }>("repo.diff.files", { repo, ...ends });
        if (!gone && files) setGot({ items: files.items });
      } catch (err) {
        if (!gone) setGot({ error: reason(err), missing: missing(err) });
      }
    };
    // 用键盘一路往下翻时不逐个读
    const timer = window.setTimeout(() => void read(), 120);
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
    // 获取过以后（rtick）再看一眼在不在本地
  }, [key, round, generation.value, got.missing ? rtick.value : 0]);
  return [got, () => setRound((now) => now + 1)];
}

// ---------- 页面 ----------

/** 切到它的来源分支：本地有的切过去，没有的照远程上的新建一个；远程上的还没获取过，先获取。 */
async function switchTo(line: RequestLine): Promise<void> {
  if (everyBranch(allRefs.value?.branches ?? []).some((one) => one.name === line.source)) return checkoutBranch(line.source);
  const far = `${spot.value?.remote}/${line.source}`;
  if (!hasRemote(far) && !(await fetchRequest(line))) return;
  await checkoutRemote(far);
}

const hasRemote = (far: string) => (allRefs.value?.remotes ?? []).some((one) => everyBranch(one.children).some((branch) => branch.name === far));

/** 能切到来源分支：打开着的，在这个仓库里，不是当前分支。 */
const switchable = (line: RequestLine) => (line.kind === "open" || line.kind === "draft") && !line.fork && !line.current;

function requestMenu(repo: string, line: RequestLine): MenuEntry[] {
  const items: MenuEntry[] = [{ text: t("查看改动"), run: () => void compareRequest(repo, line) }];
  if (switchable(line)) {
    items.push({ text: tf("切换到 {name}", { name: line.source }), run: () => switchTo(line) });
    const all = allRefs.value;
    const local = everyBranch(all?.branches ?? []).some((one) => one.name === line.source);
    // 本地没有的，照远程上的新建一个
    const far = `${spot.value?.remote}/${line.source}`;
    const known = local || hasRemote(far);
    if (known && hasTreesItem(repo) && !treeHolding(line.source)) {
      items.push({ text: t("在新工作树中检出…"), run: () => (newTreeAsk.value = { branch: line.source, from: local ? undefined : far }) });
    }
  }
  items.push(
    { sep: true },
    { text: t("在网页上查看"), disabled: !line.url, run: () => openUrl(line.url) },
    { text: t("复制链接"), disabled: !line.url, run: () => void copyText(line.url) },
  );
  return items;
}

function Detail(props: { repo: string; line: RequestLine }) {
  const { repo, line } = props;
  const [part, setPart] = useState<"checks" | "files">("checks");
  const [files, again] = useFiles(repo, line);
  const checks = spot.value?.checks ?? false;
  const shown = checks ? part : "files";
  useEffect(() => {
    watch("detail", line.head);
    return () => watch("detail", "");
  }, [line.head]);
  const got = cardOf(line.head, line.id);
  const sum = (of: "added" | "removed") => (files.items ?? []).reduce((all, one) => all + (one[of] ?? 0), 0);
  const list = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (list.current) list.current.scrollTop = 0;
  }, [line.id, shown]);
  const row = (name: string, value: string) => (
    <div class="kv">
      <span class="k1">{name}</span>
      <span class="v" title={value}>
        {value}
      </span>
    </div>
  );
  return (
    <div class="hdet px-det">
      <div class="hinfo">
        <div class="ar">
          <Who name={line.author} big />
          <div>
            <b>{line.author}</b>
            <span>{stamp(line.updated / 1000)}</span>
          </div>
        </div>
        <div class="msg">
          <b>{line.title}</b>
        </div>
        <div class="hln" />
        <div class="kvs" style="--kw:48px">
          {row(t("编号"), line.id)}
          <div class="kv">
            <span class="k1">{t("状态")}</span>
            <span class="px-kv">
              <RequestIcon kind={line.kind} />
              {line.state}
            </span>
          </div>
          {row(t("来源"), line.source)}
          {row(t("目标"), line.target)}
          {line.review && (
            <div class="kv">
              <span class="k1">{t("评审")}</span>
              <span class={`px-rv ${line.review_tone}`}>{line.review}</span>
            </div>
          )}
        </div>
        <div class="px-dbt">
          {switchable(line) && (
            <button class="btn bsm" onClick={() => switchTo(line)}>
              {t("切换到此分支")}
            </button>
          )}
          {line.url && (
            <button class="btn bsm" onClick={() => openUrl(line.url)}>
              <Icon name="ext" />
              {t("在网页上查看")}
            </button>
          )}
        </div>
      </div>
      <div class="dcard">
        <div class="px-dtabs">
          <span class="seg">
            {checks && (
              <button class={shown === "checks" ? "on" : ""} onClick={() => setPart("checks")}>
                {t("检查")} {got?.checks.count}
              </button>
            )}
            <button class={shown === "files" ? "on" : ""} onClick={() => setPart("files")}>
              {t("改动")} {files.items?.length}
            </button>
          </span>
          <span class="sp" />
          {shown === "checks" && got && (
            <>
              <code title={t("检查的提交")}>{line.head.slice(0, 8)}</code>
              <RefreshChecks got={got} />
            </>
          )}
          {shown === "files" && files.items && (
            <>
              <span class="pm plus">+{sum("added")}</span>
              <span class="pm minus">−{sum("removed")}</span>
              <button class="ib" title={t("在「比较」中打开")} onClick={() => void compareRequest(repo, line)}>
                <Icon name="compare" />
              </button>
            </>
          )}
        </div>
        <div class="px-dl" ref={list}>
          {shown === "checks" ? (
            got && (got.checks.items.length > 0 ? <CheckRows items={got.checks.items} /> : <div class="px-none">{noChecks(got)}</div>)
          ) : files.items ? (
            files.items.map((one) => <FileRow key={one.path} file={one} on={false} onClick={() => void compareRequest(repo, line, one.path)} />)
          ) : (
            <div class="px-none">
              {files.error ?? t("正在读取…")}
              {files.missing ? (
                <button class="btn bsm" disabled={!!busy.value} onClick={() => void fetchRequest(line).then((ok) => ok && again())}>
                  {busy.value?.label === t("获取") && <i class="spin sm" />}
                  {t("获取")}
                </button>
              ) : (
                files.error && (
                  <button class="btn bsm" onClick={again}>
                    {t("重试")}
                  </button>
                )
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

/** 读不到时的按钮。 */
function fix(notice: ForgeNotice): void {
  const host = spot.value?.host ?? "";
  if (notice.fix === "pick") void openSite("ask", host);
  if (notice.fix === "token") void openSite("edit", host);
  if (notice.fix === "plugins") go(spot.value?.page ? "/manage/plugins" : "/manage/plugins/store");
  if (notice.fix === "retry") refreshRequests();
}

function Notice(props: { notice: ForgeNotice }) {
  const { notice } = props;
  const icon = NOTICES[notice.icon] ?? notice.icon;
  if (notice.banner) {
    return (
      <div class="sbn px-sbn">
        <Icon name={icon} class="warn" />
        <span class="sbt">{notice.title}</span>
        <span class="sbd" title={notice.text}>
          {notice.text}
        </span>
        {notice.button && (
          <button class="btn" onClick={() => fix(notice)}>
            {notice.button}
          </button>
        )}
      </div>
    );
  }
  return (
    <div class="snohost">
      <Icon name={icon} class="big" />
      <b>{notice.title}</b>
      {notice.text && <p>{notice.text}</p>}
      <div class="sbtns">
        {notice.button && (
          <button class="btn pri" onClick={() => fix(notice)}>
            {notice.button}
          </button>
        )}
        {notice.fix !== "pick" && (
          <button class="btn" onClick={() => openUrl(spot.value?.web ?? "")}>
            {t("在浏览器中打开")}
          </button>
        )}
      </div>
    </div>
  );
}

/** 各仓库上次看的那一栏、过滤的字：离开再回来还在。 */
const looks = signal<Record<string, { tab: Tab; filter: string }>>({});

export function RequestsPane(props: { repo: string; request?: string }) {
  const { repo } = props;
  const look = looks.value[repo] ?? { tab: "open" as Tab, filter: "" };
  const set = (next: Partial<typeof look>) => (looks.value = { ...looks.value, [repo]: { ...look, ...next } });
  const { tab, filter } = look;
  const at = spot.value;
  const known = forges() !== null;
  useEffect(() => {
    if (known) showTab(tab);
  }, [repo, tab, known]);
  const picked = props.request ? requestOf(props.request) : null;
  // 从别处点进来的：到它在的那一栏；过滤掉了的清掉过滤，不然看到的是另一个
  const landed = useRef("");
  useEffect(() => {
    if (!picked || landed.current === picked.id) return;
    landed.current = picked.id;
    const its: Tab = picked.kind === "draft" ? "open" : picked.kind;
    const there = its === tab && (!filter.trim() || listOf(its, filter)?.rows.some((one) => one.id === picked.id));
    if (!there) set({ tab: its, filter: "" });
  }, [picked?.id, picked?.kind]);
  const pick = (id: string, replace = false) => {
    landed.current = id;
    go(requestUrl(repo, id), replace);
  };
  const list = listOf(tab, filter);
  /** 哪一栏里看着哪一个 */
  const shown = useRef({ at: "", id: "" });
  const box = useRef<HTMLDivElement>(null);
  // 选着的不在画面里：滚过去
  useLayoutEffect(() => {
    box.current?.querySelector(".tt-row.on")?.scrollIntoView({ block: "nearest" });
  }, [props.request, tab, list === null]);
  if (!at || !list) return <div class="empty">{at || !known ? t("正在读取…") : t("远程地址不属于托管平台")}</div>;
  const { rows, notice } = list;
  // 正看着的刚合并、关闭，这一栏里没有它了：详情留着，选了别的才换
  const spotted = `${repo}:${tab}`;
  const seen = shown.current;
  const left =
    seen.id && seen.at === spotted && !filter.trim() && (!props.request || props.request === seen.id) && !rows.some((one) => one.id === seen.id)
      ? requestOf(seen.id)
      : null;
  // 没选的先看当前分支的那一个
  const line =
    rows.find((one) => one.id === props.request) ?? left ?? (narrow.value ? undefined : (rows.find((one) => one.current) ?? rows[0]));
  shown.current = { at: spotted, id: line?.id ?? "" };
  // 窄屏一次一栏：选了一个就只看它
  if (narrow.value && line) return <Detail repo={repo} line={line} />;
  const keys = (event: KeyboardEvent) => {
    if ((event.key !== "ArrowDown" && event.key !== "ArrowUp") || rows.length === 0) return;
    event.preventDefault();
    const next = rows.findIndex((one) => one.id === line?.id) + (event.key === "ArrowDown" ? 1 : -1);
    if (rows[next]) pick(rows[next].id, true);
  };
  const others = spots();
  const create = () => void createRequest();
  const blank = notice && !notice.banner;
  const none = !blank && tab === "open" && !filter.trim() && rows.length === 0 && !list.loading && !line;
  return (
    <div class="tp px-tp">
      <div class="tp-bar">
        <b>{at.heading}</b>
        <span class="seg">
          {TABS.map((one) => (
            <button key={one} class={one === tab ? "on" : ""} onClick={() => set({ tab: one })}>
              {TAB_NAMES[one]()}
              {one === "open" && ` ${forges()?.count() ?? ""}`}
            </button>
          ))}
        </span>
        {others.length > 1 ? (
          <button
            class="tp-what px-remote"
            title={at.shown}
            onClick={(event) =>
              menu(
                event.currentTarget,
                others.map((one) => ({ text: one.remote, desc: one.shown, on: one.remote === at.remote, run: () => pickRemote(one.remote) })),
              )
            }
          >
            <span>{at.shown}</span>
            <Icon name="down" />
          </button>
        ) : (
          <span class="tp-what" title={at.shown}>
            {at.shown}
          </span>
        )}
        <label class="tp-filter">
          <Icon name="search" />
          <input
            type="text"
            aria-label={tf("过滤{request}…", { request: at.request })}
            placeholder={tf("过滤{request}…", { request: at.request })}
            value={filter}
            onInput={(event) => set({ filter: event.currentTarget.value })}
          />
          {filter && (
            <button class="tp-clr" title={t("清除")} onClick={() => set({ filter: "" })}>
              <Icon name="x" />
            </button>
          )}
        </label>
        <button class="ib" title={t("刷新")} disabled={list.busy || link.value.phase !== "live"} onClick={refreshRequests}>
          <Icon name="refresh" class={list.busy ? "px-turn" : ""} />
        </button>
        <button class="btn sm ghost" onClick={create}>
          <Icon name="plus" />
          {t("创建…")}
        </button>
      </div>
      {notice?.banner && <Notice notice={notice} />}
      {blank ? (
        <Notice notice={notice} />
      ) : none ? (
        <div class="snohost">
          <Icon name="pr" class="big" />
          <b>{list.empty}</b>
          <div class="sbtns">
            <button class="btn" onClick={create}>
              <Icon name="plus" />
              {tf("创建{request}…", { request: at.request })}
            </button>
          </div>
        </div>
      ) : (
        <>
          <div class="tt px-tt">
            <div class="tt-hd">
              <span class="c-name">{at.heading}</span>
              <span class="px-c1">{t("作者")}</span>
              {at.checks && <span class="px-c2">{t("检查")}</span>}
              <span class="px-c3">{t("评审")}</span>
              <span class="px-c4">{t("更新时间")}</span>
            </div>
            <div class="tt-rows" ref={box} tabIndex={0} onKeyDown={keys}>
              {list.loading ? <div class="empty">{t("正在读取…")}</div> : rows.length === 0 && <div class="empty">{list.empty}</div>}
              {rows.map((one) => {
                const way = `${one.id} · ${one.source} → ${one.target}`;
                return (
                  <div
                    key={one.id}
                    class={`tt-row ${one.id === line?.id ? "on" : ""}`}
                    onClick={() => pick(one.id, !narrow.value)}
                    onContextMenu={(event) => {
                      if (!narrow.value) pick(one.id, true);
                      menu(event, requestMenu(repo, one));
                    }}
                  >
                    <div class="c-name">
                      <div class="nm">
                        <RequestIcon kind={one.kind} />
                        <span class="tx" title={one.title}>
                          {one.title}
                        </span>
                        {one.kind === "draft" && <span class="tg">{one.state}</span>}
                        {one.current && <span class="tg">{t("当前分支")}</span>}
                      </div>
                      <div class="pt tt-pt-end" title={way}>
                        {way}
                      </div>
                    </div>
                    <div class="px-c1" title={one.author}>
                      <Who name={one.author} />
                      <span class="tx">{one.author}</span>
                    </div>
                    {at.checks && (
                      <div class="px-c2">
                        {one.checks === "none" ? (
                          <span class="mu">—</span>
                        ) : (
                          <>
                            <CheckIcon kind={one.checks} />
                            <span class="tx">{one.checked}</span>
                          </>
                        )}
                      </div>
                    )}
                    <div class="px-c3">
                      <span class={`px-rv ${one.review_tone}`}>{one.review}</span>
                    </div>
                    <div class="px-c4 mu">{stamp(one.updated / 1000)}</div>
                  </div>
                );
              })}
              {list.more && (
                <div class="px-more">
                  {list.paging ? (
                    <>
                      <i class="spin sm" />
                      {t("正在读取…")}
                    </>
                  ) : (
                    <button class="btn bsm" onClick={() => moreOf(tab)}>
                      {t("加载更多")}
                    </button>
                  )}
                </div>
              )}
            </div>
          </div>
          {line && (
            <>
              <div class="px-split" />
              <Detail repo={repo} line={line} />
            </>
          )}
        </>
      )}
    </div>
  );
}

// ---------- 创建 ----------

/** `plugin.forge.draft` 回的：创建框里先填着的，两个分支差多少。 */
interface Draft {
  source: string;
  /** 在远程上叫什么 */
  pushed_as: string;
  sources: string[];
  target: string;
  targets: string[];
  title: string;
  body: string;
  /** 还有几个提交没推送 */
  unpushed: number;
  /** 还没推送过这个分支 */
  fresh: boolean;
}
/** 两个分支下面那一行、按钮（同核心 `DraftLook`）。 */
interface Look {
  text: string;
  added: string;
  removed: string;
  unpushed: string;
  ready: boolean;
  push: boolean;
  button: string;
}
/** 主机给的一个合并请求（同 `forge::Request`），原样交给核心。 */
type Made = { id: string; title: string; source: string; target: string; draft?: boolean };

export function CreateRequest() {
  const open = creating.value;
  return open ? <CreateDialog key={open.source} {...open} onClose={() => (creating.value = null)} /> : null;
}

function BranchPick(props: { label: string; value: string; all: string[]; disabled: boolean; onPick: (name: string) => void }) {
  return (
    <button
      type="button"
      class="btn pickb"
      aria-label={props.label}
      title={props.value || undefined}
      disabled={props.disabled || props.all.length === 0}
      onClick={(event) => {
        const items = props.all.map((name) => ({ text: name, on: name === props.value, run: () => props.onPick(name) }));
        menu(event.currentTarget, items, { max: 440 });
      }}
    >
      <span class={`tx ${props.value ? "" : "none"}`}>{props.value || props.label}</span>
      <Icon name="down" />
    </button>
  );
}

function CreateDialog(props: { repo: string; remote: string; source: string; onClose: () => void }) {
  const { repo, remote, onClose } = props;
  const [ends, setEnds] = useState({ source: props.source, target: "" });
  const [draft, setDraft] = useState<Draft | null>(null);
  const [look, setLook] = useState<Look | null>(null);
  const [title, setTitle] = useState("");
  const [body, setBody] = useState("");
  const [asDraft, setAsDraft] = useState(false);
  const [reading, setReading] = useState(true);
  const [making, setMaking] = useState(false);
  const [bad, setBad] = useState("");
  /** 点了几次「重试」 */
  const [tries, setTries] = useState(0);
  /** 平台说已经有了的那一个 */
  const [had, setHad] = useState<Made | null>(null);
  /** 他改过标题、说明：换了分支也不动它 */
  const edited = useRef({ title: false, body: false });
  const stop = useRef<(() => void) | null>(null);
  const request = spot.value?.request ?? "";
  const live = link.value.phase === "live";
  const take = (now: Draft) => {
    setDraft(now);
    setLook(JSON.parse(forge_draft(JSON.stringify(now))) as Look);
  };

  useEffect(() => {
    const to = live ? connection() : null;
    if (!to) {
      // 读成过的留着；没读成的连上再读
      setReading(false);
      if (!look) setBad(t("主机未连接"));
      return;
    }
    let gone = false;
    setHad(null);
    setReading(true);
    const ask = { repo, remote, source: ends.source, target: ends.target };
    to.call<Draft>("plugin.forge.draft", ask)
      .then(
        (now) => {
          if (gone) return;
          take(now);
          if (!edited.current.title) setTitle(now.title);
          if (!edited.current.body) setBody(now.body);
          setBad("");
        },
        (err) => {
          if (gone) return;
          setLook(null);
          setBad(reason(err));
        },
      )
      .finally(() => !gone && setReading(false));
    return () => {
      gone = true;
    };
  }, [ends.source, ends.target, generation.value, live, tries]);

  const exists = had ?? (draft && look?.ready && !reading ? openRequest(draft.pushed_as, draft.target) : null);
  const show = (id: string) => {
    onClose();
    go(requestUrl(repo, id));
  };
  const create = async () => {
    const live = connection();
    if (making || reading || !live || !draft || !look?.ready || !title.trim()) return;
    setMaking(true);
    setBad("");
    try {
      if (look.push) {
        if (!(await pushForRequest(draft.source, remote, draft.pushed_as, draft.fresh))) return;
        take({ ...draft, unpushed: 0, fresh: false });
      }
      const ask = { repo, remote, source: draft.source, target: draft.target, title: title.trim(), body, draft: asDraft };
      const asked = live.stream("plugin.forge.create", ask, () => undefined);
      stop.current = asked.cancel;
      const made = (await asked.done).head.result as { request: Made };
      addCreated(made.request);
      show(made.request.id);
    } catch (err) {
      const known = err instanceof ApiError && err.code === "conflict" ? (err.details as { request?: Made | null } | undefined)?.request : null;
      if (known) {
        addCreated(known);
        setHad(known);
      } else if (err instanceof ApiError && err.code === "cancelled") {
        // 平台那边可能已经创建好了
        refreshRequests();
      } else {
        setBad(tf("创建失败：{err}", { err: reason(err) }));
      }
    } finally {
      stop.current = null;
      setMaking(false);
    }
  };
  // 正在推送的停推送，正在创建的停创建
  const cancel = () => (stop.current ? stop.current() : cancelBusy());
  const changed = !exists && (edited.current.title || edited.current.body);
  return (
    <Dialog title={tf("创建{request}", { request })} onClose={onClose} width={560} closable={!making} changed={changed} class="mdlg">
      <form
        class="px-form"
        onSubmit={(event) => {
          event.preventDefault();
          if (!exists) void create();
        }}
      >
        <div class="px-way">
          <BranchPick
            label={t("来源")}
            value={ends.source || (draft?.source ?? "")}
            all={draft?.sources ?? []}
            disabled={making}
            onPick={(source) => setEnds({ source, target: ends.target || (draft?.target ?? "") })}
          />
          <Icon name="arrowR" />
          <BranchPick
            label={t("目标")}
            value={ends.target || (draft?.target ?? "")}
            all={draft?.targets ?? []}
            disabled={making}
            onPick={(target) => setEnds({ source: ends.source || (draft?.source ?? ""), target })}
          />
        </div>
        <p class="px-sum">
          {look && !reading ? (
            <>
              {look.text}
              {look.added && <span class="plus"> {look.added}</span>}
              {look.removed && <span class="minus"> {look.removed}</span>}
              {look.unpushed && (
                <>
                  {" · "}
                  <span class="warn">{look.unpushed}</span>
                </>
              )}
            </>
          ) : (
            reading && t("正在读取…")
          )}
        </p>
        {exists ? (
          <>
            <div class="dopts">
              <button type="button" class="dopt" onClick={() => show(exists.id)}>
                <RequestIcon kind={"kind" in exists ? exists.kind : exists.draft ? "draft" : "open"} />
                <span>
                  <b>{exists.title}</b>
                  <small>
                    {exists.id} · {exists.source} → {exists.target}
                  </small>
                </span>
              </button>
            </div>
            <p class="dbody px-only">{tf("{branch} 已有打开的{request}。", { branch: exists.source, request })}</p>
          </>
        ) : (
          <>
            <label class="dfield">
              <span>{t("标题")}</span>
              <input
                class="field"
                ref={autofocus}
                placeholder={t("请输入标题")}
                value={title}
                disabled={making}
                onInput={(event) => {
                  edited.current.title = true;
                  setTitle(event.currentTarget.value);
                }}
              />
            </label>
            <label class="dfield">
              <span>{t("说明")}</span>
              <textarea
                class="field px-carea"
                placeholder={t("支持 Markdown")}
                value={body}
                disabled={making}
                onInput={(event) => {
                  edited.current.body = true;
                  setBody(event.currentTarget.value);
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) void create();
                }}
              />
            </label>
            <Check label={t("创建为草稿")} on={asDraft} onChange={(on) => !making && setAsDraft(on)} />
          </>
        )}
        {bad && (
          <p class="dbad">
            {bad}
            {!look && !reading && live && (
              <button type="button" class="lk" onClick={() => setTries(tries + 1)}>
                {t("重试")}
              </button>
            )}
          </p>
        )}
        <div class="dbtns">
          {!exists && (
            <button
              type="button"
              class="btn bgh px-left"
              disabled={making || reading || !draft || draft.fresh}
              title={draft?.fresh ? t("分支尚未推送") : undefined}
              onClick={() => {
                onClose();
                void openWeb(remote, "new_request", draft?.pushed_as ?? "");
              }}
            >
              {t("在网页上创建")}
            </button>
          )}
          {making ? (
            <button type="button" class="btn" onClick={cancel}>
              {t("取消")}
            </button>
          ) : (
            <Cancel />
          )}
          {exists ? (
            <button type="button" class="btn pri" onClick={() => show(exists.id)}>
              {t("查看")}
            </button>
          ) : (
            <button class="btn pri" disabled={making || reading || !look?.ready || !title.trim()}>
              {making && <i class="spin sm" />}
              {making ? t("正在创建…") : (look?.button ?? t("创建"))}
            </button>
          )}
        </div>
      </form>
    </Dialog>
  );
}
