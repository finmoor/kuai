// 新建会话（同电脑版 session_new.rs）：K 提着选中的仓库，别的排在两边（belt.tsx）；下面是名称、目录、位置，最下面是首条
// 消息，预设和模型在它底下的弹层里选。顶栏中间是工作区，右边选开成对话还是终端。选项由核心算（预设、仓库、命令怎么拼、
// 转台上有哪些）；上次选的记在这个浏览器里。
import { effect, signal } from "@preact/signals";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { AttachStrip, dropDraft, keepFresh, prepare, toDrafts, Zoom, type Draft } from "./attach";
import type { CommandView, ImageRef, ModeView } from "./chat-types";
import { AddButton, ModeChip, ModeKept, typeMark } from "./chatPick";
import { BeltView, Chip, type Tile } from "./belt";
import { belt_faces, belt_tiles, worktree_same_path as same_dir } from "./core/fr_web";
import { SlideStrip } from "./deck";
import { DirBrowser } from "./DirBrowser";
import { Back } from "./Head";
import { loadStatuses, recognizeDir, statusOf } from "./gitState";
import { Icon } from "./icons";
import { t, tf, tk } from "./i18n";
import { losable } from "./leave";
import type { IconView } from "./ManagePresets";
import { type AiNow, AiPanel, type AiSeat, AiText, type Asked, type Models, NEW_RULE, PickDrop, settled, useModels } from "./pick";
import { weekUsed } from "./Quota";
import { ItemPick, type PickOffer } from "./repoPick";
import { pickRunner, RunnerDetail, RunnerDrop, type Boxes, type RunnerLook, type RunnerMark } from "./Runner";
import { Opening, opened } from "./Chat";
import { showTerminal, termPrefs } from "./termPrefs";
import { call, can, core, generation, go, hostName, keyed, listed, listedKeys, narrow, open, see, termSize, tick, type Call, type Tool } from "./state";
import type { Filling } from "./taskParts";
import { TokenMenuView, useTokenMenu } from "./tokenMenu";
import "./newSession.css";
import { autofocus, fail, menu as popMenu, Popup, reason } from "./ui";

interface PresetView {
  id: string;
  name: string;
  tool: Tool;
  chat: boolean;
  term_model: boolean;
  icon: IconView;
  /** 开成对话时画的图标、写的名字 */
  chat_icon: IconView;
  chat_name: string;
  /** 程序的名字 */
  program: string;
  /** 预设自己选的运行环境 */
  runner: RunnerMark | null;
  /** 命令拆不开、只能在主机上运行的原因 */
  bound: string;
  /** 在运行环境里开不成对话的原因 */
  no_chat: string;
}

interface RepoView {
  path: string;
  name: string;
  /** 在哪几组里（`PickOffer` 的 `key`） */
  spaces: string[];
  /** 在仓库列表里；假的是开过会话的别的目录 */
  listed: boolean;
}

interface NewForm {
  presets: PresetView[];
  repos: RepoView[];
  /** 选仓库的部件要的 */
  offer: PickOffer;
  /** 主机的「默认运行」 */
  default: string;
}

/** 一个预设能选的（核心的 `ModelChoices`）；`source` 原样交给选模型的部件 */
export interface ModelChoices {
  source: object;
  modes: ModeView[];
  mode: string;
  commands: CommandView[];
  /** 主机存了一阵的，正在重问 */
  stale: boolean;
}

export interface Pick {
  model: string;
  effort: string;
  mode: string;
  tier?: string;
}

/** 上次选的。 */
interface Saved {
  preset: string;
  dir: string;
  chatPicks: Record<string, Pick>;
  termPicks: Record<string, Pick>;
  /** 各种运行环境里填的 */
  boxes: Boxes;
  /** 最近用过的仓库、目录，最近的在前 */
  recent: string[];
}

const KEY = keyed("kuai.new");
const NO_PICK: Pick = { model: "", effort: "", mode: "", tier: "" };
/** 仓库照哪一组列 */
const SPACE_KEY = keyed("kuai.new.space");
/** 记几个用过的 */
const RECENT = 40;

/** 首条消息、附件写了一半离开：回来还在（附件刷新以后没有了）；起着的时候离开也一样，没起成的不丢 */
const TEXT_KEY = keyed("kuai.new.text");
const typed = signal(sessionStorage.getItem(TEXT_KEY) ?? "");
const attached = signal<Draft[]>([]);
const starting = signal(false);
/** 正在开的是对话：先摆出对话页 */
const begun = signal<{ name: string; text: string; images: ImageRef[]; place: string } | null>(null);
/** 目录写在标题下的名字；没选目录的是临时会话 */
const placeOf = (dir: string) => (dir ? dir.replace(/[\\/]+$/, "").split(/[\\/]/).pop()! : t("临时会话"));

/** 从「新建终端」的菜单里选了预设，照设置要显示成对话：直接开成对话，不先开终端再换（同电脑版 `as_talk`）。 */
export async function beginTalk(dir: string, preset: { id: string; program: string; chat_name: string }): Promise<void> {
  const host = core();
  if (!host || starting.value) return;
  starting.value = true;
  begun.value = { name: preset.program || preset.chat_name, text: "", images: [], place: placeOf(dir) };
  const from = location.pathname + location.search;
  go("/new");
  const page = location.pathname;
  try {
    const { cols, rows } = termSize();
    const what = JSON.parse(host.start(JSON.stringify({ chat: true, preset: preset.id }), dir, await listedKeys(), cols, rows)) as Call;
    const id = await open(what);
    opened(id, (what.params as { agent: string }).agent, "", 0);
    await listed(id);
    // 等的时候去了别的页：不拉过来
    if (location.pathname !== page) return;
    see(id);
    go(`/s/${encodeURIComponent(id)}`, true);
  } catch (err) {
    fail(tf("会话启动失败：{err}", { err: reason(err) }));
    if (location.pathname === page) go(from, true);
  } finally {
    starting.value = false;
    begun.value = null;
  }
}

effect(() => (typed.value ? sessionStorage.setItem(TEXT_KEY, typed.value) : sessionStorage.removeItem(TEXT_KEY)));
losable("attached", () => attached.value.length);

/** 没记过（头一次用）是 null。 */
function load(): Saved | null {
  const blank: Saved = { preset: "", dir: "", chatPicks: {}, termPicks: {}, boxes: {}, recent: [] };
  try {
    const text = localStorage.getItem(KEY);
    return text ? { ...blank, ...(JSON.parse(text) as Partial<Saved>) } : null;
  } catch {
    return null;
  }
}

/** 读预设 `preset` 能选的；null 不读。 */
export function usePreset(preset: string | null, chat: boolean, round: number): Models<ModelChoices> {
  const host = core();
  return useModels<ModelChoices>(
    host && preset !== null ? `${generation.value}\n${chat}\n${preset}` : null,
    (refresh, wait) => JSON.parse(host!.models(preset!, chat, refresh, wait)) as Asked<ModelChoices>,
    (got) => JSON.parse(host!.models_from(preset!, chat, JSON.stringify(got))) as ModelChoices,
    round,
  );
}

export function NewPage(props: { dir?: string }) {
  void tick.value;
  const host = core();
  const form = useMemo(() => (host ? (JSON.parse(host.new_form()) as NewForm) : null), [host, tick.value]);
  const remembered = useMemo(load, []);
  const saved: Saved = remembered ?? { preset: "", dir: "", chatPicks: {}, termPicks: {}, boxes: {}, recent: [] };
  // 开成对话还是终端：打开时照设置，换了只管这一次
  const [chat, setChat] = useState(termPrefs.value.sessionShow === "chat");
  // 头一次用：先选主机的「默认运行」（`null` 是还没定）
  const [picked, setPreset] = useState<string | null>(remembered ? saved.preset : null);
  const preset = picked ?? "";
  const [chosenDir, setDir] = useState(props.dir ?? saved.dir);
  /** 同一个仓库写法不同的（斜杠、大小写）照列表里的 */
  const listedPath = (path: string) => (path && form?.repos.find((one) => one.path === path || same_dir(one.path, path))?.path) || path;
  const dir = listedPath(chosenDir);
  // 在哪里工作（同电脑版 session_place.rs）：当前目录、新工作树（分支、基于）；换了仓库回到当前目录
  const [fresh, setFresh] = useState(false);
  const [branchTyped, setBranchTyped] = useState("");
  const [base, setBase] = useState<"head" | "remote">("head");
  const branchDefault = useMemo(defaultBranch, []);
  useEffect(() => setFresh(false), [dir]);
  const [chatPicks, setChatPicks] = useState(saved.chatPicks);
  const [termPicks, setTermPicks] = useState(saved.termPicks);
  // 运行环境：没动过是 null，照预设的；`tried` 是按过「开始」几次（没填对的这时才说）
  const [box, setBox] = useState<Filling | null>(null);
  const [tried, setTried] = useState(0);
  // 带着目录进来的、「其他目录…」选的：总在转台上；带进来的排正中间（`came` 是带进来过几次）
  const [extra, setExtra] = useState<string[]>(() => (chosenDir ? [chosenDir] : []));
  const [came, setCame] = useState(0);
  const [reload, setReload] = useState(0);
  const text = typed.value;
  const setText = (next: string) => (typed.value = next);
  const [caret, setCaret] = useState(text.length);
  const drafts = attached.value;
  const [zoom, setZoom] = useState<string | null>(null);
  const busy = starting.value;
  const [browsing, setBrowsing] = useState(false);
  const area = useRef<HTMLTextAreaElement>(null);
  /** 只开 shell 时写首条消息的地方是一句话 */
  const shell = useRef<HTMLDivElement>(null);
  const focusSay = () => (area.current ?? shell.current)?.focus({ preventScroll: true });
  const files = useRef<HTMLInputElement>(null);

  // 从别处点「新建会话」带来的目录：换位置，写着的字留着
  useEffect(() => {
    const next = props.dir;
    if (next === undefined || next === chosenDir) return;
    setDir(next);
    if (next) setExtra((list) => [...list, next]);
    setCame((n) => n + 1);
  }, [props.dir]);

  // 头一次用先选主机的「默认运行」；记着的预设删了：对话换成第一个能开对话的，终端换成只开 shell
  const presets = form?.presets ?? [];
  const chosen = presets.find((one) => one.id === preset) ?? null;
  useEffect(() => {
    if (!form || chosen || picked === "") return;
    if (picked === null && form.default) return setPreset(form.default);
    setPreset(chat ? (presets.find((one) => one.chat)?.id ?? "") : "");
  }, [form, picked]);
  // 换预设：两边有一个自己定了运行环境的照新的那个，都没有的留着选过的（同 `fr_front::runner::kept`）
  const choosePreset = (id: string) => {
    const next = presets.find((one) => one.id === id);
    if (chosen?.runner || next?.runner) setBox(null);
    setTried(0);
    setPreset(id);
  };
  const chooseDir = (path: string) => {
    setDir(path);
    focusSay();
  };
  // 照哪一组列仓库；换一组时选着的不在里面的换成其中最近用过的，临时会话照旧。窄屏没有顶栏那一排：转台上是全部，
  // 弹层里选组只筛列表
  const [kept, setKept] = useState(() => localStorage.getItem(SPACE_KEY) ?? "");
  const space = form && !narrow.value ? spaceFor(form, dir, kept) : "";
  useEffect(() => {
    // 选了别的组里的：顶栏跟着换过去
    if (form && !narrow.value && form.offer.tabs.length > 0 && space !== kept) setKept(space);
  }, [space]);
  const chooseSpace = (key: string) => {
    if (!form) return;
    localStorage.setItem(SPACE_KEY, key);
    setKept(key);
    if (narrow.value) return;
    if (dir && !form.repos.some((one) => one.path === dir && inSpace(one, key))) setDir(firstIn(form.repos, saved.recent, key));
    // 弹层开着时点的：焦点留给它的搜索框
    if (!document.querySelector(".nb-pop")) focusSay();
  };
  // 转台上的各块（打开、换组、带进目录时选着的排正中间，页面开着时先后不变），列表里的小方块
  const reposJson = useMemo(() => JSON.stringify(form?.repos ?? []), [form]);
  const more = [...new Set(extra.map(listedPath))];
  const turn = `${space}\n${more.join("\n")}\n${came}\n${(form?.repos.length ?? 0) > 0}`;
  const first = useMemo(() => dir, [turn]);
  const tiles = useMemo(() => {
    const recent = [...saved.recent, ...more.filter((one) => !saved.recent.includes(one))];
    return host ? (JSON.parse(belt_tiles(reposJson, recent, space, first, more)) as Tile[]) : [];
  }, [host, reposJson, turn, first]);
  const faces = useMemo(() => (host ? (JSON.parse(belt_faces(reposJson, more)) as Tile[]) : []), [host, reposJson, turn]);
  const face = (path: string): Tile => faces.find((one) => one.path === path) ?? { path, name: placeOf(path), mono: "", top: "", bottom: "", more: [] };
  /** 左右换 `way` 个（首条消息里按方向键）：三个以上是一圈 */
  const step = (way: number) => {
    const at = tiles.findIndex((one) => one.path === dir);
    const to = tiles.length < 3 ? Math.max(0, Math.min(tiles.length - 1, at + way)) : (at + way + tiles.length) % tiles.length;
    if (tiles[to]) setDir(tiles[to].path);
  };
  /** 首条消息空着（或只开 shell）时 ← → 换仓库 */
  const arrows = (event: KeyboardEvent): boolean => {
    const way = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
    if (!way || (takesText && text) || tiles.length < 2 || event.shiftKey || event.ctrlKey || event.altKey || event.metaKey) return false;
    event.preventDefault();
    step(way);
    return true;
  };
  const env = useMemo(
    () => (host && can("runners") ? (JSON.parse(host.new_runner(chosen ? preset : "", JSON.stringify(box), dir, fresh)) as RunnerLook) : null),
    // 记着的预设刚在别处删了：先当只开 shell，上面马上换成别的
    [host, tick.value, chosen?.id, box, dir, fresh],
  );
  const inside = Boolean(env?.key);
  // 这个程序开不了对话（在运行环境里开不了的也是）：开成终端
  const noChat = !chosen?.chat ? t("此程序只能在终端中运行") : inside ? chosen.no_chat : "";
  const asChat = chat && !noChat;
  // 能写首条消息（只开 shell 不能）
  const takesText = chosen != null;
  const pick = (asChat ? chatPicks : termPicks)[preset] ?? NO_PICK;
  const setPick = (change: Partial<Pick>) => {
    if (!preset) return;
    const next = { ...pick, ...change };
    if (asChat) setChatPicks((now) => ({ ...now, [preset]: next }));
    else setTermPicks((now) => ({ ...now, [preset]: next }));
  };
  const takesModel = chosen != null && (asChat || chosen.term_model);
  const models = usePreset(takesModel ? preset : null, asChat, reload);
  const choices = models.state === "ready" ? models.got : null;
  const now: AiNow = settled(models, NEW_RULE, { seat: preset, model: pick.model, effort: pick.effort, tier: asChat ? (pick.tier ?? "") : "" });
  // 记着的权限模式这一家没有的，照它默认的；还没读到时照记着的发：空着的主机当成没选，会变成「完全访问」
  const kind = !choices || choices.modes.some((one) => one.id === pick.mode) ? pick.mode : "";
  const mode = kind || (choices?.mode ?? "");
  const used = weekUsed();
  const seats = useMemo(() => (host ? (JSON.parse(host.new_seats(chat, inside, used)) as AiSeat[]) : []), [host, tick.value, chat, inside, used]);

  // 弹层里换预设时焦点留在那一排
  useEffect(() => void (document.querySelector(".aipop") ?? focusSay()), [takesText]);
  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    // 3～12 行（同电脑版）
    const line = parseFloat(getComputedStyle(el).lineHeight) || 22;
    el.style.height = "auto";
    const most = 12 * line;
    el.style.height = `${Math.max(3 * line, Math.min(el.scrollHeight, most))}px`;
    el.style.overflowY = el.scrollHeight > most ? "auto" : "hidden";
  }, [text, takesText]);

  const repo = form?.repos.find((one) => one.listed && one.path === dir) ?? null;
  const menu = useTokenMenu({ text, caret, commands: asChat ? (choices?.commands ?? []) : [], cwd: dir, off: !asChat });
  const take = (index: number) => {
    const next = menu.take(index);
    if (next) put(next);
  };
  const mark = (sign: "@" | "$") => put(typeMark(text, area.current?.selectionStart ?? text.length, sign));
  /** 换成新的一份字，光标到它说的位置 */
  const put = (next: { text: string; caret: number }) => {
    setText(next.text);
    requestAnimationFrame(() => {
      area.current?.setSelectionRange(next.caret, next.caret);
      setCaret(next.caret);
      area.current?.focus();
    });
  };
  const add = (list: Iterable<File>) => {
    if (!takesText) return;
    const more = toDrafts(list);
    if (more.length > 0) attached.value = [...attached.value, ...more];
  };

  const start = async () => {
    if (busy || !host) return;
    if (env && (env.problem || env.missing)) return setTried((n) => n + 1);
    starting.value = true;
    const shots = asChat && takesText ? keepFresh(drafts) : [];
    begun.value = asChat && chosen ? { name: chosen.program || chosen.chat_name, text: takesText ? text.trim() : "", images: shots, place: placeOf(dir) } : null;
    const page = location.pathname;
    try {
      let where = dir;
      if (!where) {
        const ask = JSON.parse(host.dir_ask(preset)) as Call;
        where = (await call<{ path: string }>(ask.method, ask.params)).path;
      }
      const said = takesText ? text.trim() : "";
      const ready = takesText && drafts.length > 0 ? await prepare(drafts, said, asChat) : { text: said, images: [] };
      const worktree = fresh ? { branch: branchTyped.trim() || branchDefault, base } : undefined;
      const { model, effort, tier } = takesModel ? now : NO_PICK;
      const request = { chat: asChat, preset, model, effort, tier, mode: asChat ? kind : "", text: ready.text, images: asChat ? ready.images : [], worktree, runner: box };
      const { cols, rows } = termSize();
      const what = JSON.parse(host.start(JSON.stringify(request), where, await listedKeys(), cols, rows)) as Call;
      const id = await open(what);
      if (asChat) opened(id, (what.params as { agent: string }).agent, ready.text, shots.length);
      else showTerminal(id);
      // 「其他目录…」选的就是仓库：登记进列表，它的分支、改动、Git 页才看得到
      if (dir) void recognizeDir(dir);
      const boxes = box?.key && box.typed ? { ...saved.boxes, [box.key]: box.typed } : saved.boxes;
      const recent = dir ? [dir, ...saved.recent.filter((one) => one !== dir)].slice(0, RECENT) : saved.recent;
      const next: Saved = { preset, dir, chatPicks, termPicks, boxes, recent };
      localStorage.setItem(KEY, JSON.stringify(next));
      if (takesText) {
        if (typed.value === text) typed.value = "";
        attached.value = attached.value.filter((one) => !drafts.includes(one));
        drafts.forEach(dropDraft);
      }
      await listed(id);
      // 等的时候去了别的页：不拉过来，会话在左栏里
      if (location.pathname !== page) return;
      see(id);
      go(`/s/${encodeURIComponent(id)}`, true);
    } catch (err) {
      fail(tf(asChat ? tk("会话启动失败：{err}") : tk("终端启动失败：{err}"), { err: reason(err) }));
    } finally {
      starting.value = false;
      begun.value = null;
    }
  };

  // 页上的键（同电脑版）：Esc 回上一页；写不了首条消息时回车也开始
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || browsing || zoom || document.querySelector(".dim")) return;
      if (event.key === "Escape" && !document.querySelector(".pop")) {
        event.preventDefault();
        history.back();
      } else if (event.key === "Enter" && !takesText && !(event.target instanceof HTMLElement && event.target.closest("input, textarea, button, .pop"))) {
        event.preventDefault();
        void start();
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  });

  // 各仓库的分支、改动：打开这一页时读一次（名单到了再读）
  const known = (form?.repos.length ?? 0) > 0;
  useEffect(() => {
    if (known) void loadStatuses();
  }, [known]);

  if (!form) return <div class="empty" />;

  const say = asChat
    ? choices?.commands.some((one) => one.skill)
      ? t("首条消息 · @ 文件 · $ 技能 · / 命令")
      : t("首条消息 · @ 文件 · / 命令")
    : t("首条消息（可留空，启动后发送）");
  const placeholder = tiles.length > 1 && !narrow.value ? `${say} · ${t("←→ 换仓库")}` : say;
  const places = repo !== null && can("worktree");
  /** 选了新工作树的：名称下面写建在哪 */
  const tree = fresh && repo ? (host?.tree_path(repo.path, branchTyped.trim() || branchDefault) ?? "") : "";
  const status = repo ? statusOf(repo.path) : undefined;
  const bases = { head: t("仓库检出的提交"), remote: t("远程默认分支的最新提交（先获取）") };
  if (busy && begun.value) return <Opening name={begun.value.name} text={begun.value.text} images={begun.value.images} place={begun.value.place} />;
  return (
    <div
      class="ns"
      onDragOver={(event) => event.preventDefault()}
      onDrop={(event) => {
        event.preventDefault();
        if (event.dataTransfer?.files.length) add(event.dataTransfer.files);
      }}
    >
      <div class="hd phd">
        <Back to="/" />
        <div class="htx">
          <span class="tt">{t("新建会话")}</span>
        </div>
        {!narrow.value && form.offer.tabs.length > 0 && (
          <div class="nb-ws">
            <SlideStrip chips center label={t("工作区")} now={space} onPick={chooseSpace} items={form.offer.tabs.map((one) => ({ key: one.key, text: one.name, count: one.count }))} />
          </div>
        )}
        <div class="seg">
          <button class={asChat ? "on" : ""} aria-pressed={asChat} disabled={Boolean(noChat)} title={noChat || undefined} onClick={() => setChat(true)}>
            {t("对话")}
          </button>
          <button class={asChat ? "" : "on"} aria-pressed={!asChat} onClick={() => setChat(false)}>
            {t("终端")}
          </button>
        </div>
      </div>
      <div class="ns-page">
        <div class="nb-mid">
          <BeltView
            key={narrow.value ? "slim" : "wide"}
            tiles={tiles}
            at={dir}
            slim={narrow.value}
            label={t("仓库或目录")}
            onPick={(path, keys) => {
              setDir(path);
              // 手机上不点一下就弹一次键盘
              if (!keys && !narrow.value) focusSay();
            }}
          />
          <div class="nb-info">
            <Popup
              float
              align="center"
              keep=".nb-ws"
              class="aipop rp nb-pop"
              button={(open, toggle) => (
                <button class={`nb-nm ${open ? "on" : ""}`} aria-haspopup="dialog" aria-expanded={open} aria-label={`${t("仓库或目录")}: ${face(dir).name}`} onClick={toggle}>
                  <span key={dir} class="tx">
                    {face(dir).name}
                  </span>
                  <Icon name="down" />
                </button>
              )}
            >
              {(close) => (
                <ItemPick
                  one
                  none={{ text: t("临时会话"), note: t("临时目录") }}
                  offer={form.offer}
                  group={narrow.value ? kept : space}
                  outer={!narrow.value}
                  everywhere
                  onGroup={chooseSpace}
                  lead={(id) => <Chip tile={face(id)} />}
                  chosen={dir ? [dir] : []}
                  onChange={([path = ""]) => {
                    close();
                    chooseDir(path);
                  }}
                  foot={
                    <button
                      class="btn sm ghost"
                      title={t("在非仓库目录中新建会话")}
                      onClick={() => {
                        close();
                        setBrowsing(true);
                      }}
                    >
                      <Icon name="folder" />
                      {t("其他目录…")}
                    </button>
                  }
                />
              )}
            </Popup>
            {tree ? (
              <small class="nb-sub" title={tree}>
                <bdi>{tree}</bdi>
              </small>
            ) : dir ? (
              <small key={dir} class="nb-sub" title={dir}>
                <bdi>{dir}</bdi>
                {status?.branch && (
                  <>
                    <span>{status.branch}</span>
                    <span>{status.changes > 0 ? tf("{n} 个改动", { n: status.changes }) : t("无改动")}</span>
                  </>
                )}
              </small>
            ) : (
              <small class="nb-sub">{t("在临时目录中打开")}</small>
            )}
          </div>
          {(places || env?.shown) && (
            <div class="nb-at">
              {places && (
                <div class="seg" aria-label={t("位置")}>
                  <button
                    class={fresh ? "" : "on"}
                    aria-pressed={!fresh}
                    onClick={() => {
                      setFresh(false);
                      focusSay();
                    }}
                  >
                    {t("当前目录")}
                  </button>
                  <button class={fresh ? "on" : ""} aria-pressed={fresh} onClick={() => setFresh(true)}>
                    {t("新工作树")}
                  </button>
                </div>
              )}
              {env?.shown && (
                <RunnerDrop
                  look={env}
                  onPick={(key) => {
                    setTried(0);
                    setBox(pickRunner(key, env, saved.boxes));
                  }}
                />
              )}
            </div>
          )}
          {tree && (
            <section class="ns-part nb-new">
              <div class="ns-tree">
                <span>{t("分支")}</span>
                <input
                  ref={autofocus}
                  value={branchTyped}
                  aria-label={t("分支")}
                  placeholder={tf("留空使用 {value}", { value: branchDefault })}
                  spellcheck={false}
                  onInput={(event) => setBranchTyped(event.currentTarget.value)}
                />
                <span>{t("基于")}</span>
                <button
                  class="btn sm ghost"
                  onClick={(event) => popMenu(event.currentTarget, (["head", "remote"] as const).map((one) => ({ text: bases[one], on: base === one, run: () => setBase(one) })), { end: true })}
                >
                  <span>{bases[base]}</span>
                  <Icon name="down" />
                </button>
              </div>
            </section>
          )}
          {env?.shown && <RunnerDetail look={env} now={box} tried={tried} onChange={setBox} onLeave={go} />}
          <section class="ns-part">
            <div class="comp">
              {menu.menu && <TokenMenuView menu={menu.menu} onHover={menu.hover} onPick={take} />}
              <div class="cbody">
                {takesText && (
                  <AttachStrip
                    drafts={drafts}
                    onOpen={setZoom}
                    onRemove={(index) => {
                      dropDraft(drafts[index]);
                      attached.value = drafts.filter((_, at) => at !== index);
                    }}
                  />
                )}
                {/* 带 key：不然换成只开 shell 时 Preact 拿底下那一行的 div 来画这句，重建那一行，弹层被关掉 */}
                {takesText ? (
                  <textarea
                    key="text"
                    ref={area}
                    value={text}
                    aria-label={t("首条消息")}
                    placeholder={placeholder}
                    onInput={(event) => {
                      setText(event.currentTarget.value);
                      setCaret(event.currentTarget.selectionStart ?? 0);
                    }}
                    onKeyUp={(event) => setCaret(event.currentTarget.selectionStart ?? 0)}
                    onClick={(event) => setCaret(event.currentTarget.selectionStart ?? 0)}
                    onPaste={(event) => {
                      const pasted = Array.from(event.clipboardData?.files ?? []);
                      if (pasted.length > 0) {
                        event.preventDefault();
                        add(pasted);
                      }
                    }}
                    onKeyDown={(event) => {
                      if (event.isComposing) return;
                      if (menu.menu) {
                        if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                          event.preventDefault();
                          menu.step(event.key === "ArrowDown" ? 1 : -1);
                          return;
                        }
                        if ((event.key === "Enter" || event.key === "Tab") && menu.menu.items.length > 0) {
                          event.preventDefault();
                          take(menu.menu.selected);
                          return;
                        }
                        if (event.key === "Escape") {
                          event.preventDefault();
                          menu.close();
                          return;
                        }
                      } else if (arrows(event)) return;
                      if (event.key === "Enter" && !event.shiftKey) {
                        event.preventDefault();
                        void start();
                      }
                    }}
                  />
                ) : (
                  <div key="shell" ref={shell} class="ns-shell" tabIndex={0} onKeyDown={(event) => void arrows(event)}>
                    {dir ? tf("在 {repo} 中打开终端。", { repo: face(dir).name }) : t("在临时目录中打开终端。")}
                  </div>
                )}
              </div>
              <div key="row" class="cfoot">
                {takesText && (
                  <AddButton
                    files={asChat && dir !== ""}
                    skills={asChat && (choices?.commands.some((one) => one.skill) ?? false)}
                    onFiles={() => files.current?.click()}
                    onMark={mark}
                  />
                )}
                <input
                  ref={files}
                  type="file"
                  multiple
                  hidden
                  onChange={(event) => {
                    if (event.currentTarget.files) add(event.currentTarget.files);
                    event.currentTarget.value = "";
                  }}
                />
                <PickDrop up label={t("预设")} title={seats.find((one) => one.id === preset)?.name} text={<AiText seat={seats.find((one) => one.id === preset)} now={now} models={models} rule={NEW_RULE} />}>
                  {() => (
                    <AiPanel
                      seats={seats}
                      now={now}
                      models={models}
                      rule={NEW_RULE}
                      onSeat={choosePreset}
                      onPick={(change) => {
                        const { model, effort, tier } = settled(models, NEW_RULE, { ...now, ...change });
                        setPick({ model, effort, tier });
                      }}
                      onReload={() => setReload((n) => n + 1)}
                    />
                  )}
                </PickDrop>
                {asChat && choices && <ModeChip modes={choices.modes} mode={mode} unset={t("按预设")} onPick={(id) => setPick({ mode: id })} />}
                {asChat && !choices && mode && <ModeKept mode={mode} />}
                <span class="sp" />
                <button class="csend" title={t("开始（Enter）")} disabled={busy} onClick={() => void start()}>
                  {busy ? <span class="spin" /> : <Icon name="up" />}
                </button>
              </div>
            </div>
          </section>
        </div>
      </div>
      {browsing && (
        <DirBrowser
          title={tf("选择 {name} 上的目录", { name: hostName() })}
          start={repo ? "" : dir}
          onPick={(path) => {
            setExtra((list) => [...list, path]);
            setBrowsing(false);
            chooseDir(path);
          }}
          onClose={() => setBrowsing(false)}
        />
      )}
      {zoom && <Zoom url={zoom} onClose={() => setZoom(null)} />}
    </div>
  );
}

const inSpace = (repo: RepoView, key: string): boolean => key === "" || repo.spaces.includes(key);

/** 照哪一组列（同电脑版 `scope::space_for`）：选着的仓库不在 `kept` 里的换成它在的那一组，别的目录是全部。 */
function spaceFor(form: NewForm, dir: string, kept: string): string {
  const key = form.offer.tabs.some((one) => one.key === kept) ? kept : "";
  const repo = form.repos.find((one) => one.path === dir);
  if (!dir || (repo ? inSpace(repo, key) : key === "")) return key;
  return repo?.spaces[0] ?? "";
}

/** 这一组里最近用过的仓库，没用过的拿列表里头一个。 */
function firstIn(repos: RepoView[], recent: string[], space: string): string {
  const used = recent.find((path) => repos.some((one) => one.path === path && inSpace(one, space)));
  return used ?? repos.find((one) => one.listed && inSpace(one, space))?.path ?? "";
}

/** 新工作树默认的分支名：`kuai/月日-时分`（同电脑版 `default_branch`）。 */
function defaultBranch(): string {
  const now = new Date();
  const two = (n: number) => String(n).padStart(2, "0");
  return `kuai/${two(now.getMonth() + 1)}${two(now.getDate())}-${two(now.getHours())}${two(now.getMinutes())}`;
}
