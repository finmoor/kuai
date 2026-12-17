// 主机上的目录浏览（同电脑版 fr-ui/src/browser.rs）：打开仓库（可勾几个、可初始化）、选一个目录。
import { useEffect, useState } from "preact/hooks";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { call, handshake } from "./state";
import { autofocus, confirm, Dialog } from "./ui";

interface Listing {
  path: string;
  parent: string | null;
  repo: boolean;
  items: { name: string; repo: boolean; hidden?: boolean }[];
  root?: string;
}

/** 上次打开的仓库所在的目录：下次从这里开始。 */
const LAST = "kuai.dir.last";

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

function isHome(dir: string): boolean {
  const home = handshake()?.home ?? "";
  const norm = (path: string) => {
    const one = path.replace(/\\/g, "/").replace(/\/+$/, "");
    return one.includes(":") ? one.toLowerCase() : one;
  };
  return home !== "" && norm(home) === norm(dir);
}

type Status = { text: string; bad: boolean } | null;

/**
 * 打开仓库（`onRepos` 给仓库的根目录，几个）或者选一个目录（`onPick`）。`start` 是一开始去的目录，没给
 * 是上次的、再没有是主目录。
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
  const [hidden, setHidden] = useState(false);
  const [picked, setPicked] = useState<string[]>([]);
  const [folder, setFolder] = useState<string | null>(null);

  /** 进一个目录；`then` 进去以后接着做的（主按钮）。一开始的几个进不去换下一个，不报错。 */
  const go = async (path: string, opts: { hidden?: boolean; fallbacks?: string[]; then?: (at: Listing) => void } = {}) => {
    setFolder(null);
    setBusy(true);
    setStatus({ text: t("正在读取…"), bad: false });
    try {
      const got = await call<Listing>("dir.list", { path, hidden: opts.hidden ?? hidden });
      setListing(got);
      setTyped(got.path);
      setStatus(null);
      opts.then?.(got);
    } catch (err) {
      const next = opts.fallbacks ?? [];
      if (!listing && next.length > 0) {
        void go(next[0], { ...opts, fallbacks: next.slice(1) });
        return;
      }
      setTyped(listing?.path ?? "");
      setStatus({ text: tf("无法进入 {shown}：{err}", { shown: path || t("主目录"), err: String((err as Error).message ?? err) }), bad: true });
    } finally {
      setBusy(false);
    }
  };

  useEffect(() => {
    const first = props.start ?? localStorage.getItem(LAST) ?? "";
    void go(first, { fallbacks: first ? [""] : [] });
  }, []);

  const remember = (dir: string) => localStorage.setItem(LAST, parentDir(dir) ?? dir);

  /** 用 git 取仓库根目录。不是仓库是 null。 */
  const locate = async (dir: string) => (await call<{ root?: string }>("repo.locate", { path: dir })).root ?? null;

  const openHere = async (at: Listing) => {
    setBusy(true);
    setStatus({ text: t("正在检查…"), bad: false });
    try {
      const root = await locate(at.path);
      if (!root) {
        setStatus({ text: tf("{dir} 不是 Git 仓库。请进入仓库目录，或选择「初始化仓库…」。", { dir: at.path }), bad: true });
        return;
      }
      remember(root);
      props.onRepos?.([root]);
    } catch (err) {
      setStatus({ text: tf("无法打开 {dir}：{err}", { dir: at.path, err: String((err as Error).message ?? err) }), bad: true });
    } finally {
      setBusy(false);
    }
  };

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
        errors.push(tf("无法打开 {dir}：{err}", { dir, err: String((err as Error).message ?? err) }));
      }
    }
    setBusy(false);
    if (roots.length === 0) {
      setStatus({ text: errors.join("\n"), bad: true });
      return;
    }
    remember(roots[roots.length - 1]);
    setStatus(errors.length ? { text: errors.join("\n"), bad: true } : null);
    props.onRepos?.(roots);
  };

  /** 主按钮：输入框里改了路径先前往，进得去再做。 */
  const main = () => {
    const target = typed.trim();
    const then = (at: Listing) => (picking ? props.onPick?.(at.path) : void openHere(at));
    if (!picking && picked.length > 0) return void openPicked();
    if (listing && (target === "" || sameDir(target, listing.path))) return then(listing);
    if (target) void go(target, { then });
  };

  const init = async () => {
    if (!listing) return;
    const dir = listing.path;
    const ok = await confirm({
      title: t("在此初始化仓库？"),
      body: tf("{dir} 不是 Git 仓库。初始化不影响现有文件。", { dir }),
      action: t("初始化仓库"),
    });
    if (!ok) return;
    setBusy(true);
    try {
      const got = await call<{ root?: string }>("repo.init", { dir });
      remember(got.root ?? dir);
      props.onRepos?.([got.root ?? dir]);
    } catch (err) {
      setStatus({ text: tf("初始化仓库失败：{err}", { err: String((err as Error).message ?? err) }), bad: true });
    } finally {
      setBusy(false);
    }
  };

  const makeFolder = async (name: string) => {
    if (!listing) return;
    const clean = name.trim();
    if (!clean || clean === "." || clean === ".." || /[/\\]/.test(clean)) {
      setStatus({ text: t("文件夹名称不能包含斜杠，也不能是 . 或 .."), bad: true });
      return;
    }
    try {
      await call("fs.mkdir", { repo: listing.path, path: clean });
      const made = join(listing.path, clean);
      void go(made, { then: () => setStatus({ text: tf("已创建「{name}」", { name: clean }), bad: false }) });
    } catch (err) {
      setStatus({ text: tf("无法创建文件夹：{err}", { err: String((err as Error).message ?? err) }), bad: true });
    }
  };

  const toggle = (path: string) =>
    setPicked((now) => (now.includes(path) ? now.filter((one) => one !== path) : [...now, path]));
  const here = listing ? listing.items.filter((item) => item.repo).map((item) => join(listing.path, item.name)) : [];
  const allHere = here.length > 0 && here.every((path) => picked.includes(path));
  const typedElsewhere = listing !== null && typed.trim() !== "" && !sameDir(typed.trim(), listing.path);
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
    ? [props.pickLabel ?? t("选择此目录"), Boolean(listing || typed.trim())]
    : picked.length > 0
      ? [tf("打开 {n} 个仓库", { n: picked.length }), true]
      : kind === "inside" && !typedElsewhere
        ? [tf("打开仓库「{name}」", { name: baseName(listing?.root ?? "") }), true]
        : (kind === "home" || kind === "plain") && !typedElsewhere
          ? [t("打开此仓库"), false]
          : [t("打开此仓库"), Boolean(listing || typed.trim())];
  const canInit = !picking && picked.length === 0 && !typedElsewhere && kind === "plain";
  return (
    <Dialog title={props.title} onClose={props.onClose} wide>
      <div class="dbr">
        <div class="dbr-go">
          <input
            class="field"
            placeholder={t("主机路径")}
            value={typed}
            onInput={(event) => setTyped(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") void go(typed.trim());
            }}
          />
          <button class="btn" disabled={busy} onClick={() => void go(typed.trim())}>
            {t("前往")}
          </button>
          <button class="ib" title={t("新建文件夹")} disabled={busy || !listing} onClick={() => setFolder("")}>
            <Icon name="folder" />
          </button>
        </div>
        <div class="dbr-list">
          {folder !== null && (
            <div class="dbr-row">
              <Icon name="folder" />
              <input
                class="field"
                placeholder={t("文件夹名称")}
                value={folder}
                ref={autofocus}
                onInput={(event) => setFolder(event.currentTarget.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter") void makeFolder(folder);
                  if (event.key === "Escape") {
                    event.stopPropagation();
                    setFolder(null);
                  }
                }}
              />
            </div>
          )}
          {listing?.parent && (
            <button class="dbr-row" onClick={() => void go(listing.parent ?? "")}>
              <Icon name="up" />
              <span class="nm">{t("..（上一级）")}</span>
            </button>
          )}
          {listing?.items.map((item) => {
            const path = join(listing.path, item.name);
            return (
              <div key={item.name} class={`dbr-row ${item.hidden ? "hid" : ""}`}>
                {!picking && item.repo ? (
                  <input type="checkbox" checked={picked.includes(path)} onChange={() => toggle(path)} />
                ) : (
                  <span class="cbx" />
                )}
                <button class="dbr-in" onClick={() => void go(path)}>
                  <Icon name="folder" />
                  <span class="nm">{item.name}</span>
                  {item.repo && <span class="dbr-repo">{t("仓库")}</span>}
                </button>
              </div>
            );
          })}
          {listing && listing.items.length === 0 && folder === null && <div class="dbr-none">{t("没有子目录")}</div>}
        </div>
        <p class={`dbr-hint ${status?.bad ? "bad" : good ? "ok" : ""}`}>{hint}</p>
        <div class="dbtns dbr-act">
          <label class="chk">
            <input
              type="checkbox"
              checked={hidden}
              onChange={(event) => {
                const on = event.currentTarget.checked;
                setHidden(on);
                if (listing) void go(listing.path, { hidden: on });
              }}
            />
            {t("显示隐藏目录")}
          </label>
          {!picking && here.length > 0 && (
            <button
              class="btn"
              onClick={() =>
                setPicked((now) => (allHere ? now.filter((path) => !here.includes(path)) : [...now, ...here.filter((path) => !now.includes(path))]))
              }
            >
              {t("全选此目录中的仓库")}
            </button>
          )}
          {!picking && picked.length > 0 && (
            <button class="btn" onClick={() => setPicked([])}>
              {t("清除选择")}
            </button>
          )}
          <span class="sp" />
          {canInit && (
            <button class="btn" disabled={busy} onClick={() => void init()}>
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
    </Dialog>
  );
}
