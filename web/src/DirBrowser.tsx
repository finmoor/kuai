// 主机上的目录浏览（同电脑版 fr-ui/src/browser.rs）：打开仓库（可勾几个、可初始化）、选一个目录。
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { Disconnected } from "./conn";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { call, failure, handshake, held, keyed, link, storeOf, via } from "./state";
import { autofocus, Dialog, reason, say } from "./ui";

interface Listing {
  path: string;
  parent: string | null;
  repo: boolean;
  items: { name: string; repo: boolean; hidden?: boolean }[];
  root?: string;
}

/** 上次打开的仓库所在的目录（各台主机分开记）：下次从这里开始。 */
const LAST = "kuai.dir.last";
/** 「显示隐藏目录」（同电脑版记在设置里） */
const HIDDEN = "kuai.dir.hidden";

function parentDir(path: string): string | null {
  const trimmed = path.replace(/[/\\]+$/, "");
  const cut = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  if (cut < 0) return null;
  const parent = trimmed.slice(0, cut);
  // `/data` 的上一级是 `/`，`C:/data` 的上一级是 `C:/`
  return parent === "" || parent.endsWith(":") ? trimmed.slice(0, cut + 1) : parent;
}

function sameDir(a: string, b: string): boolean {
  const trim = (path: string) => path.replace(/[/\\]+$/, "");
  return trim(a) === trim(b);
}

function join(dir: string, name: string): string {
  return dir.endsWith("/") || dir.endsWith("\\") ? dir + name : `${dir}/${name}`;
}

function baseName(path: string): string {
  const trimmed = path.replace(/[/\\]+$/, "");
  return trimmed.slice(Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\")) + 1) || trimmed;
}

/** `dir` 是不是这台主机的主目录。 */
export function isHome(dir: string): boolean {
  const home = handshake()?.home ?? "";
  const norm = (path: string) => {
    const one = path.replace(/\\/g, "/").replace(/\/+$/, "");
    return one.includes(":") ? one.toLowerCase() : one;
  };
  return home !== "" && norm(home) === norm(dir);
}

/** 这台主机的初始目录：经转接连的设在上一台的名单里（登录的这台没有）。读不到是空的。 */
export async function startDir(): Promise<string> {
  if (!via) return "";
  const hops = via.split(">");
  const id = hops.pop() ?? "";
  try {
    const store = (await storeOf(hops.join(">"))) as { servers?: { id: string; start_dir?: string | null }[] };
    return store.servers?.find((one) => one.id === id)?.start_dir?.trim() ?? "";
  } catch {
    return "";
  }
}

/** 等主机连上（同电脑版 channel_for）；不再重连了是失败。 */
function waitLive(): Promise<void> {
  return new Promise((done, fail) => {
    let stop: (() => void) | undefined;
    let over = false;
    const check = () => {
      if (over) return;
      if (link.value.phase === "live") {
        over = true;
        done();
      } else if (held.value) {
        over = true;
        fail(new Error(failure.value ?? t("主机未连接")));
      }
      if (over) stop?.();
    };
    const offLink = link.subscribe(check);
    const offHeld = held.subscribe(check);
    stop = () => {
      offLink();
      offHeld();
    };
    if (over) stop();
  });
}

/** 勾选框。 */
function CheckBox(props: { on: boolean; label?: string; onChange: (on: boolean) => void }) {
  return (
    <button class="dbr-chk" role="checkbox" aria-checked={props.on} onClick={() => props.onChange(!props.on)}>
      <i class={`cx ${props.on ? "on" : ""}`} />
      {props.label && <span>{props.label}</span>}
    </button>
  );
}

type Status = { text: string; bad: boolean } | null;

/** 进目录的结果：进去了、这个目录进不去（可以换一个试）、别的（主机没连上） */
type Went = "ok" | "dir" | "other";

/**
 * 打开仓库（`onRepos` 给仓库的根目录，几个）或者选一个目录（`onPick`）。从哪开始（同电脑版）：打开仓库是
 * 这台主机上次打开的目录、初始目录、主目录；选目录是 `start`、初始目录、主目录。前一个进不去试下一个。
 */
export function DirBrowser(props: {
  title: string;
  start?: string;
  /** 选目录：主按钮上的字 */
  pickLabel?: string;
  onPick?: (dir: string) => void;
  onRepos?: (roots: string[]) => void;
  onClose: () => void;
}) {
  const picking = Boolean(props.onPick);
  const [typed, setTyped] = useState("");
  const [listing, setListing] = useState<Listing | null>(null);
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState<Status>(null);
  const [hidden, setHidden] = useState(() => localStorage.getItem(HIDDEN) === "1");
  const [picked, setPicked] = useState<string[]>([]);
  const [folder, setFolder] = useState<string | null>(null);
  const [asking, setAsking] = useState(false);
  const shown = useRef<Listing | null>(null);
  const showHidden = useRef(hidden);
  /** 进了目录以后下面那一行写的（「已创建「x」」） */
  const notice = useRef<string | null>(null);
  /** 第几次进目录：后进的作数，先发的晚回来不管（同电脑版换掉 task） */
  const seq = useRef(0);
  const alive = useRef(true);
  useEffect(
    () => () => {
      alive.current = false;
    },
    [],
  );

  /** 进一个目录；`then` 进去以后接着做的（主按钮）。`quiet`：这个目录进不去不报错（一开始的几个）。 */
  const go = async (path: string, opts: { then?: (at: Listing) => void; quiet?: boolean } = {}): Promise<Went> => {
    const mine = ++seq.current;
    setFolder(null);
    setBusy(true);
    const connected = link.value.phase === "live";
    setStatus({ text: connected ? t("正在读取…") : t("正在连接主机…"), bad: false });
    let went: Went = "ok";
    let text = "";
    try {
      if (!connected) await waitLive();
      try {
        const got = await call<Listing>("dir.list", { path, hidden: showHidden.current });
        if (mine !== seq.current || !alive.current) return "other";
        shown.current = got;
        setListing(got);
        setTyped(got.path);
        setStatus(notice.current ? { text: notice.current, bad: false } : null);
        notice.current = null;
        setBusy(false);
        opts.then?.(got);
        return "ok";
      } catch (err) {
        if (err instanceof Disconnected) throw err;
        went = "dir";
        text = tf("无法进入 {shown}：{err}", { shown: path || t("主目录"), err: reason(err) });
      }
    } catch (err) {
      went = "other";
      text = reason(err);
    }
    if (mine !== seq.current || !alive.current) return "other";
    setBusy(false);
    notice.current = null;
    if (went === "dir" && opts.quiet && !shown.current) return went;
    // 输入框回到列表正在显示的目录：下面的按钮操作的是它，不是没进去的那个
    if (shown.current) setTyped(shown.current.path);
    setStatus({ text, bad: true });
    return went;
  };

  useEffect(() => {
    // 一开始依次试：前一个是进不去的目录才试下一个，没连上就停在那里报
    const first = (picking ? props.start : localStorage.getItem(keyed(LAST)))?.trim() ?? "";
    void (async () => {
      const tried: string[] = [];
      for (const next of [async () => first, startDir]) {
        const dir = (await next()).trim();
        if (!alive.current) return;
        if (!dir || tried.includes(dir)) continue;
        tried.push(dir);
        if ((await go(dir, { quiet: true })) !== "dir") return;
      }
      await go("");
    })();
  }, []);

  const remember = (dir: string) => localStorage.setItem(keyed(LAST), parentDir(dir) ?? dir);

  /** 用 git 取仓库根目录。不是仓库是 null；打不开的照原话报（不当成不是仓库）。 */
  const locate = async (dir: string): Promise<string | null> => {
    try {
      return (await call<{ root?: string }>("repo.locate", { path: dir })).root ?? null;
    } catch (err) {
      throw new Error(tf("无法打开 {dir}：{err}", { dir, err: reason(err) }));
    }
  };

  const openHere = async (at: Listing) => {
    setBusy(true);
    setStatus({ text: t("正在检查…"), bad: false });
    try {
      const root = await locate(at.path);
      if (!root) {
        setStatus({ text: tf("{dir} 不是 Git 仓库。请进入仓库目录，或选择「初始化仓库…」。", { dir: at.path }), bad: true });
        return;
      }
      setStatus(null);
      remember(root);
      props.onRepos?.([root]);
    } catch (err) {
      setStatus({ text: reason(err), bad: true });
    } finally {
      setBusy(false);
    }
  };

  /** 打开勾的几个：打不开的留一条不自己消失的提示，其余的照常打开；一个都打不开就在这里说。 */
  const openPicked = async () => {
    setBusy(true);
    setStatus({ text: t("正在检查…"), bad: false });
    const roots: string[] = [];
    const errors: string[] = [];
    for (const dir of picked) {
      try {
        const root = await locate(dir);
        if (!root) errors.push(tf("{dir} 不是 Git 仓库", { dir }));
        else if (!roots.includes(root)) roots.push(root);
      } catch (err) {
        errors.push(reason(err));
      }
    }
    setBusy(false);
    if (roots.length === 0) {
      setStatus({ text: errors.join("\n"), bad: true });
      return;
    }
    setStatus(null);
    if (errors.length > 0) say({ text: errors.join("\n"), sticky: true });
    remember(roots[roots.length - 1]);
    setPicked([]);
    props.onRepos?.(roots);
  };

  /** 主按钮要操作的目录：输入框里改过路径（还没按 Enter）是输入框里的，否则是列表正在显示的。 */
  const target = (): string | null => {
    const now = typed.trim();
    if (listing && (now === "" || sameDir(now, listing.path))) return listing.path;
    return now || null;
  };

  /** 主按钮：目录就是列表正在显示的那个，直接做；输入框里改了路径，先前往，进得去再做。 */
  const main = () => {
    if (!picking && picked.length > 0) return void openPicked();
    const dir = target();
    if (!dir) return;
    const then = (at: Listing) => (picking ? props.onPick?.(at.path) : void openHere(at));
    if (listing && listing.path === dir) return then(listing);
    void go(dir, { then });
  };

  /** 「初始化仓库」：失败了留一条提示（同电脑版）。 */
  const init = async () => {
    setAsking(false);
    if (!listing) return;
    const dir = listing.path;
    try {
      const got = await call<{ root?: string }>("repo.init", { dir });
      const root = got.root ?? dir;
      remember(root);
      props.onRepos?.([root]);
    } catch (err) {
      say({ text: tf("初始化仓库失败：{err}", { err: reason(err) }), sticky: true });
    }
  };

  /** 新建文件夹：空的就不建了；名字不对报错留在输入行；建好进去。 */
  const makeFolder = async (name: string) => {
    if (!listing || busy) return;
    const clean = name.trim();
    if (!clean) {
      setFolder(null);
      return;
    }
    if (clean === "." || clean === ".." || /[/\\]/.test(clean)) {
      setStatus({ text: t("文件夹名称不能包含斜杠，也不能是 . 或 .."), bad: true });
      return;
    }
    const dir = listing.path;
    setBusy(true);
    try {
      await call("fs.mkdir", { repo: dir, path: clean });
    } catch (err) {
      setBusy(false);
      setStatus({ text: tf("无法创建文件夹：{err}", { err: reason(err) }), bad: true });
      return;
    }
    notice.current = tf("已创建「{name}」", { name: clean });
    void go(join(dir, clean));
  };

  const setShowHidden = (on: boolean) => {
    setHidden(on);
    showHidden.current = on;
    if (on) localStorage.setItem(HIDDEN, "1");
    else localStorage.removeItem(HIDDEN);
    if (listing) void go(listing.path);
  };

  const toggle = (path: string, on: boolean) =>
    setPicked((now) => (on ? (now.includes(path) ? now : [...now, path]) : now.filter((one) => one !== path)));
  const here = !picking && listing ? listing.items.filter((item) => item.repo).map((item) => join(listing.path, item.name)) : [];
  const allHere = here.every((path) => picked.includes(path));
  const dest = target();
  const typedElsewhere = dest !== null && (!listing || !sameDir(dest, listing.path));
  const kind = !listing ? "unknown" : listing.repo ? "repo" : listing.root ? "inside" : isHome(listing.path) ? "home" : "plain";
  const hint = status
    ? status.text
    : picking
      ? t("点击目录进入")
      : picked.length > 0
        ? tf("已选 {n} 个：{names}", { n: picked.length, names: picked.map(baseName).join(t("、")) })
        : kind === "repo"
          ? t("此目录是 Git 仓库")
          : kind === "inside"
            ? tf("将打开「{name}」的根目录", { name: baseName(listing?.root ?? "") })
            : kind === "unknown"
              ? ""
              : here.length > 0
                ? t("此目录不是 Git 仓库。请进入或勾选标有「仓库」的目录。")
                : t("此目录不是 Git 仓库。请进入仓库目录或新建文件夹。");
  const good = !status && !picking && picked.length === 0 && (kind === "repo" || kind === "inside");
  const [label, enabled] = picking
    ? [props.pickLabel ?? t("选择此目录"), dest !== null]
    : picked.length > 0
      ? [tf("打开 {n} 个仓库", { n: picked.length }), true]
      : kind === "inside" && !typedElsewhere
        ? [tf("打开仓库「{name}」", { name: baseName(listing?.root ?? "") }), true]
        : (kind === "home" || kind === "plain") && !typedElsewhere
          ? [t("打开此仓库"), false]
          : [t("打开此仓库"), dest !== null];
  const canInit = !picking && picked.length === 0 && !typedElsewhere && kind === "plain";
  /** 打开仓库时勾选框占一格，别的行留出同样宽，目录名对齐 */
  const slot = (child?: ComponentChildren) => !picking && <span class="dbr-slot">{child}</span>;
  return (
    <Dialog title={props.title} onClose={props.onClose} width={picking ? 640 : 680} class="mdlg">
      <div class="dbr">
        <div class="dbr-go">
          <label class="field">
            <Icon name="folder" />
            <input
              placeholder={t("主机路径")}
              value={typed}
              spellcheck={false}
              onInput={(event) => setTyped(event.currentTarget.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && !event.isComposing) void go(typed.trim());
              }}
            />
          </label>
          <button class="btn" onClick={() => void go(typed.trim())}>
            {t("前往")}
          </button>
          <button class="ib" title={t("新建文件夹")} disabled={busy || !listing} onClick={() => setFolder("")}>
            <Icon name="folderPlus" />
          </button>
        </div>
        <div class="dbr-list">
          {folder !== null && (
            <div class="dbr-row dbr-new">
              {slot()}
              <Icon name="folderPlus" />
              <input
                placeholder={t("文件夹名称")}
                value={folder}
                disabled={busy}
                ref={autofocus}
                onInput={(event) => setFolder(event.currentTarget.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && !event.isComposing) void makeFolder(folder);
                  if (event.key === "Escape") {
                    event.stopPropagation();
                    setFolder(null);
                  }
                }}
              />
            </div>
          )}
          {listing?.parent && (
            <button class="dbr-row dbr-up" onClick={() => void go(listing.parent ?? "")}>
              {slot()}
              <Icon name="corner" />
              {t("..（上一级）")}
            </button>
          )}
          {listing?.items.map((item) => {
            const path = join(listing.path, item.name);
            return (
              <div key={item.name} class={`dbr-row ${item.hidden ? "hid" : ""} ${picked.includes(path) ? "on" : ""}`}>
                {slot(item.repo && <CheckBox on={picked.includes(path)} onChange={(on) => toggle(path, on)} />)}
                <button class="dbr-in" title={`${item.name}/`} onClick={() => void go(path)}>
                  <Icon name={item.repo ? "folderGit" : "folder"} />
                  <span class="nm">{`${item.name}/`}</span>
                  {item.repo && <span class="dbr-repo">{t("仓库")}</span>}
                </button>
              </div>
            );
          })}
          {listing && listing.items.length === 0 && folder === null && <div class="dbr-none">{t("没有子目录")}</div>}
        </div>
        <div class={`dbr-hint ${status?.bad ? "bad" : good ? "ok" : ""}`} role="status">
          {good && <Icon name="check" />}
          <span>{hint}</span>
        </div>
        <div class="dbr-act">
          <CheckBox label={t("显示隐藏目录")} on={hidden} onChange={setShowHidden} />
          {here.length >= 2 && (
            <CheckBox
              label={t("全选此目录中的仓库")}
              on={allHere}
              onChange={(on) => here.forEach((path) => toggle(path, on))}
            />
          )}
          {!picking && picked.length > 0 && (
            <button class="lnk" onClick={() => setPicked([])}>
              {t("清除选择")}
            </button>
          )}
          <span class="sp" />
          {canInit && (
            <button class="btn" disabled={busy} onClick={() => setAsking(true)}>
              {t("初始化仓库…")}
            </button>
          )}
          <button class="btn" onClick={props.onClose}>
            {t("取消")}
          </button>
          <button class="btn pri" disabled={busy || !enabled} onClick={main}>
            {label}
          </button>
        </div>
      </div>
      {asking && listing && <InitAsk dir={listing.path} onInit={() => void init()} onCancel={() => setAsking(false)} />}
    </Dialog>
  );
}

/** 问在这里初始化仓库吗（同电脑版 open_dir::ask_init）：「取消」是主按钮，回车也是取消。 */
function InitAsk(props: { dir: string; onInit: () => void; onCancel: () => void }) {
  return (
    <Dialog title={t("在此初始化仓库？")} onClose={props.onCancel} width={420} class="mdlg">
      <p class="dbody">{tf("{dir} 不是 Git 仓库。初始化不影响现有文件。", { dir: props.dir })}</p>
      <div class="dbtns">
        <button class="btn" onClick={props.onInit}>
          {t("初始化仓库")}
        </button>
        <button class="btn pri" ref={autofocus} onClick={props.onCancel}>
          {t("取消")}
        </button>
      </div>
    </Dialog>
  );
}
