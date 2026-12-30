// 新建会话（同电脑版 session_new.rs）：从上到下是预设、仓库或目录、位置、运行环境，都直接摆着选；最下面是首条
// 消息。顶栏右边选开成对话还是终端。选项由核心算（预设、仓库、命令怎么拼）；上次选的记在这个浏览器里。
import { effect, signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { AttachStrip, dropDraft, keepFresh, prepare, toDrafts, Zoom, type Draft } from "./attach";
import type { CommandView, ImageRef, ModelView, ModeView } from "./chat-types";
import { AddButton, ModeChip, ModeKept, Trigger, typeMark } from "./chatPick";
import { effort_name, fit_tabs } from "./core/fr_web";
import { DirBrowser } from "./DirBrowser";
import { Back } from "./Head";
import { loadStatuses, recognizeDir, statusOf } from "./gitState";
import { Icon } from "./icons";
import { t, tf, tk } from "./i18n";
import { losable } from "./leave";
import { PresetIcon, type IconView } from "./ManagePresets";
import { EffortSection, ModelList, PickHead, PickRow, TIER_STANDARD as STANDARD, TierSection } from "./pick";
import { pickRunner, RunnerIcon, RunnerSection, type Boxes, type RunnerLook, type RunnerMark } from "./Runner";
import { Opening, opened } from "./Chat";
import { showTerminal, termPrefs } from "./termPrefs";
import { call, can, core, go, hostName, keyed, listed, listedKeys, open, see, termSize, tick, type Call, type Tool } from "./state";
import type { Filling } from "./taskParts";
import { Choice } from "./sessionParts";
import { TokenMenuView, useTokenMenu } from "./tokenMenu";
import "./newSession.css";
import { autofocus, Dialog, fail, menu as popMenu, Popup, reason } from "./ui";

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
  /** 在哪几组里（`SpaceView.key`） */
  spaces: string[];
  /** 在仓库列表里；假的是开过会话的别的目录 */
  listed: boolean;
}

/** 仓库的一组。`key` 空的是全部，`-` 是未加入工作区，别的是工作区的 id */
interface SpaceView {
  key: string;
  name: string;
  count: number;
}

interface NewForm {
  presets: PresetView[];
  repos: RepoView[];
  spaces: SpaceView[];
  /** 主机的「默认运行」 */
  default: string;
}

interface TierRow {
  id: string;
  name: string;
  detail: string;
  usable: boolean;
}

export interface ModelChoices {
  models: ModelView[];
  efforts: string[];
  /** 程序不能指定思考深度时写的说明 */
  effort_note: string;
  modes: ModeView[];
  mode: string;
  /** 各模型的速度一节（模型编号 → 行） */
  tier_rows: Record<string, TierRow[]>;
  /** 程序设置里的速度档 */
  tier: string;
  commands: CommandView[];
  /** 主机存了一阵的，正在重问：先照这个列，再带 `wait` 问一次 */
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
/** 选仓库的框上次按哪个工作区筛 */
const WS_KEY = keyed("kuai.new.ws");
const NO_PICK: Pick = { model: "", effort: "", mode: "", tier: "" };
/** 仓库照哪一组列 */
const SPACE_KEY = keyed("kuai.new.space");
/** 全部仓库里先摆几个，一组里的先摆几个；记几个用过的 */
const FIRST = 4;
const FIRST_INSIDE = 8;
const RECENT = 40;
/** 「+3」占多宽 */
const SPACE_MORE = 46;
/** 现有的工作树摆几个，多的在菜单里 */
const TREES = 4;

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

export type Models =
  | { state: "none" }
  | { state: "loading" }
  | { state: "failed"; why: string }
  | { state: "ready"; choices: ModelChoices };

/** 预设能选的模型：读着、读到了、没读到。`wanted` 为假（这个预设不能选模型）时不读；`reload` 变了重新读（不用缓存）。 */
export function useModels(preset: string, chat: boolean, wanted: boolean, reload = 0): Models {
  const host = core();
  const [models, setModels] = useState<Models>({ state: "none" });
  useEffect(() => {
    if (!host || !wanted) {
      setModels({ state: "none" });
      return;
    }
    let gone = false;
    setModels({ state: "loading" });
    const ask = async (refresh: boolean, wait: boolean): Promise<ModelChoices> => {
      const source = JSON.parse(host.models(preset, chat, refresh, wait)) as
        | { kind: "ready"; choices: ModelChoices }
        | { kind: "ask"; call: Call };
      if (source.kind === "ready") return source.choices;
      const result = await call(source.call.method, source.call.params);
      return JSON.parse(host.models_from(preset, chat, JSON.stringify(result))) as ModelChoices;
    };
    const show = (choices: ModelChoices) => !gone && setModels({ state: "ready", choices });
    ask(reload > 0, false).then(
      (choices) => {
        show(choices);
        // 主机给的是存着的：等它重问完换上，没问成照旧
        if (choices.stale && !gone) ask(false, true).then(show, () => {});
      },
      (err) => !gone && setModels({ state: "failed", why: reason(err) }),
    );
    return () => {
      gone = true;
    };
  }, [host, preset, chat, wanted, reload]);
  return models;
}

/**
 * 对话现在选的（同电脑版 `chat_model_in`、`chat_effort_in`、`chat_tier_in`、`chat_mode_in`）和要发的。还没读到
 * 程序有哪些时照记着的发：空着的主机当成没选，权限模式会变成「完全访问」。
 */
function chatState(choices: ModelChoices | null, pick: Pick) {
  if (!choices) {
    return { model: null, effort: "", tier: "", mode: pick.mode, send: { model: pick.model, effort: pick.effort, tier: pick.tier ?? "", mode: pick.mode } };
  }
  const model =
    choices.models.find((one) => one.id === pick.model) ?? choices.models.find((one) => one.default) ?? choices.models[0] ?? null;
  const effort = model && model.efforts.includes(pick.effort) ? pick.effort : "";
  const rows = model ? (choices.tier_rows[model.id] ?? []) : [];
  // 这个模型自己的速度档（标准以外的）
  const own = rows.filter((row) => row.usable && row.id !== STANDARD).map((row) => row.id);
  const has = (id: string) => id !== "" && (id === STANDARD || own.includes(id));
  const tier = own.length === 0 ? "" : ([pick.tier ?? "", choices.tier].find(has) ?? STANDARD);
  const mode = choices.modes.some((one) => one.id === pick.mode) ? pick.mode : choices.mode;
  return {
    model,
    effort,
    tier,
    mode,
    send: {
      model: choices.models.some((one) => one.id === pick.model) ? pick.model : "",
      effort,
      tier: own.length > 0 && has(pick.tier ?? "") ? (pick.tier ?? "") : "",
      mode: choices.modes.some((one) => one.id === pick.mode) ? pick.mode : "",
    },
  };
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
  const [dir, setDir] = useState(props.dir ?? saved.dir);
  // 在哪里工作（同电脑版 session_place.rs）：当前目录、新工作树（分支、基于）、已有的工作树；换了仓库回到当前目录
  const [spot, setSpot] = useState<Spot>({ kind: "here" });
  const [branchTyped, setBranchTyped] = useState("");
  const [base, setBase] = useState<"head" | "remote">("head");
  const branchDefault = useMemo(defaultBranch, []);
  useEffect(() => setSpot({ kind: "here" }), [dir]);
  const [chatPicks, setChatPicks] = useState(saved.chatPicks);
  const [termPicks, setTermPicks] = useState(saved.termPicks);
  // 运行环境：没动过是 null，照预设的；`tried` 是按过「开始」几次（没填对的这时才说）
  const [box, setBox] = useState<Filling | null>(null);
  const [tried, setTried] = useState(0);
  // 在「其他…」里选过的：总摆着
  const [extra, setExtra] = useState("");
  const [reload, setReload] = useState(0);
  const text = typed.value;
  const setText = (next: string) => (typed.value = next);
  const [caret, setCaret] = useState(text.length);
  const drafts = attached.value;
  const [zoom, setZoom] = useState<string | null>(null);
  const busy = starting.value;
  const [dialog, setDialog] = useState<"repo" | "dir" | null>(null);
  const area = useRef<HTMLTextAreaElement>(null);
  const files = useRef<HTMLInputElement>(null);

  // 从别处点「新建会话」带来的目录：换位置，写着的字留着
  useEffect(() => {
    if (props.dir !== undefined) setDir(props.dir);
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
    setReload(0);
    setPreset(id);
    area.current?.focus();
  };
  const chooseDir = (path: string) => {
    setDir(path);
    area.current?.focus();
  };
  // 照哪一组列仓库；换一组时选着的不在里面的换成其中第一个（最近用过的），临时会话照旧
  const [kept, setKept] = useState(() => localStorage.getItem(SPACE_KEY) ?? "");
  const space = form ? spaceFor(form, dir, kept) : "";
  const chooseSpace = (key: string) => {
    if (!form) return;
    localStorage.setItem(SPACE_KEY, key);
    setKept(key);
    setExtra("");
    const stays = !dir || form.repos.some((one) => one.path === dir && inSpace(one, key));
    if (stays) area.current?.focus();
    else chooseDir(cardsOf(form.repos, saved.recent, key)[0] ?? "");
  };
  const place = spot.kind === "tree" ? spot.path : dir;
  const env = useMemo(
    () =>
      host && can("runners")
        ? (JSON.parse(host.new_runner(preset, JSON.stringify(box), place, spot.kind === "new")) as RunnerLook)
        : null,
    [host, tick.value, preset, box, place, spot.kind],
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
  const models = useModels(chosen?.id ?? "", asChat, takesModel, reload);
  const choices = models.state === "ready" ? models.choices : null;
  const now = chatState(asChat ? choices : null, pick);

  useEffect(() => area.current?.focus(), [takesText]);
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
  const menu = useTokenMenu({ text, caret, commands: asChat ? (choices?.commands ?? []) : [], cwd: place, off: !asChat });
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
      let where = spot.kind === "tree" ? spot.path : dir;
      if (!where) {
        const ask = JSON.parse(host.dir_ask(preset)) as Call;
        where = (await call<{ path: string }>(ask.method, ask.params)).path;
      }
      const said = takesText ? text.trim() : "";
      const ready = takesText && drafts.length > 0 ? await prepare(drafts, said, asChat) : { text: said, images: [] };
      const worktree = spot.kind === "new" ? { branch: branchTyped.trim() || branchDefault, base } : undefined;
      const request = asChat
        ? { chat: true, preset, ...now.send, text: ready.text, images: ready.images, worktree, runner: box }
        : { chat: false, preset, model: takesModel ? pick.model : "", effort: takesModel ? pick.effort : "", mode: "", tier: "", text: ready.text, images: [], worktree, runner: box };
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
      if (event.defaultPrevented || event.isComposing || dialog || zoom || document.querySelector(".dim")) return;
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

  const placeholder = asChat
    ? choices?.commands.some((one) => one.skill)
      ? t("首条消息 · @ 文件 · $ 技能 · / 命令")
      : t("首条消息 · @ 文件 · / 命令")
    : t("首条消息（可留空，启动后发送）");
  const part = (title: string, body: ComponentChildren) => (
    <section class="ns-part">
      <h4>{title}</h4>
      {body}
    </section>
  );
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
        {part(t("预设"), <PresetChips presets={presets} preset={preset} chat={asChat} inside={inside} onPick={(id) => id !== preset && choosePreset(id)} />)}
        <section class="ns-part">
          <div class="ns-lab">
            <h4>{t("仓库或目录")}</h4>
            {form.spaces.length > 0 && <SpaceTabs spaces={form.spaces} now={space} onPick={chooseSpace} />}
          </div>
          <RepoCards repos={form.repos} recent={saved.recent} space={space} extra={extra} dir={dir} onPick={chooseDir} onOther={() => setDialog("repo")} />
        </section>
        {repo &&
          can("worktree") &&
          part(
            t("位置"),
            <Places
              key={repo.path}
              repo={repo.path}
              spot={spot}
              onSpot={(next) => {
                setSpot(next);
                if (next.kind !== "new") area.current?.focus();
              }}
              typed={branchTyped}
              onTyped={setBranchTyped}
              branchDefault={branchDefault}
              base={base}
              onBase={setBase}
            />,
          )}
        {env?.shown &&
          part(
            t("运行环境|字段"),
            <RunnerSection
              look={env}
              now={box}
              tried={tried}
              onPick={(key) => {
                setTried(0);
                setBox(pickRunner(key, env, saved.boxes));
              }}
              onChange={setBox}
              onLeave={go}
            />,
          )}
        {part(
          takesText ? t("首条消息") : t("终端"),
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
                    }
                    if (event.key === "Enter" && !event.shiftKey) {
                      event.preventDefault();
                      void start();
                    }
                  }}
                />
              ) : (
                <div key="shell" class="ns-shell">
                  {dir ? tf("在 {repo} 中打开终端。", { repo: repo?.name ?? baseName(dir) }) : t("在临时目录中打开终端。")}
                </div>
              )}
            </div>
            <div key="row" class="cfoot">
              {takesText && (
                <AddButton
                  files={asChat && place !== ""}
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
              {chosen && (asChat || takesModel) && (
                <Popup
                  up
                  align="left"
                  class="mpick"
                  button={(isOpen, toggle) => (
                    <Trigger open={isOpen} onClick={toggle}>
                      <PresetIcon icon={asChat ? chosen.chat_icon : chosen.icon} />
                      <span class="mn">{(asChat ? now.model?.name : pick.model) || t("默认模型")}</span>
                      {(asChat ? now.effort : pick.effort) && <span class="ef">{effort_name(asChat ? now.effort : pick.effort)}</span>}
                      {asChat && now.tier && now.tier !== STANDARD && <Icon name="zap" class="zap" />}
                    </Trigger>
                  )}
                >
                  {() => <ModelPick key={`${preset}/${asChat}`} chat={asChat} models={models} pick={pick} now={now} onPick={setPick} onReload={() => setReload((n) => n + 1)} />}
                </Popup>
              )}
              {asChat && choices && <ModeChip modes={choices.modes} mode={now.mode} unset={t("按预设")} onPick={(id) => setPick({ mode: id })} />}
              {asChat && !choices && now.mode && <ModeKept mode={now.mode} />}
              <span class="sp" />
              <button class="csend" title={t("开始（Enter）")} disabled={busy} onClick={() => void start()}>
                {busy ? <span class="spin" /> : <Icon name="up" />}
              </button>
            </div>
          </div>,
        )}
      </div>
      {dialog === "repo" && (
        <RepoPick
          dir={dir}
          onPick={(path) => {
            if (path) setExtra(path);
            setDialog(null);
            chooseDir(path);
          }}
          onOther={() => setDialog("dir")}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "dir" && (
        <DirBrowser
          title={tf("选择 {name} 上的目录", { name: hostName() })}
          start={repo ? "" : dir}
          onPick={(path) => {
            setExtra(path);
            setDialog(null);
            chooseDir(path);
          }}
          onClose={() => setDialog(null)}
        />
      )}
      {zoom && <Zoom url={zoom} onClose={() => setZoom(null)} />}
    </div>
  );
}

function baseName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

/** 预设：点了就换成它。选着运行环境时，命令放不进去的灰着，悬停写原因。 */
function PresetChips(props: { presets: PresetView[]; preset: string; chat: boolean; inside: boolean; onPick: (id: string) => void }) {
  return (
    <div class="ns-chips">
      {props.presets.map((one) => {
        const on = one.id === props.preset;
        const off = props.inside && !on ? one.bound : "";
        return (
          <button key={one.id} class={on ? "on" : ""} aria-pressed={on} disabled={Boolean(off)} title={off || undefined} onClick={() => props.onPick(one.id)}>
            <PresetIcon icon={one.icon} />
            <span>{props.chat && one.chat ? one.chat_name : one.name}</span>
            {one.runner && <RunnerIcon runner={one.runner} />}
          </button>
        );
      })}
      <button class={props.preset ? "" : "on"} aria-pressed={!props.preset} onClick={() => props.onPick("")}>
        <Icon name="term" />
        <span>{t("终端")}</span>
      </button>
      <button class="edit" onClick={() => go("/manage/presets")}>
        {t("编辑预设…")}
      </button>
    </div>
  );
}

const inSpace = (repo: RepoView, key: string): boolean => key === "" || repo.spaces.includes(key);

/** 照哪一组列（同电脑版 `scope::space_for`）：选着的仓库不在 `kept` 里的换成它在的那一组，别的目录是全部。 */
function spaceFor(form: NewForm, dir: string, kept: string): string {
  const key = form.spaces.some((one) => one.key === kept) ? kept : "";
  const repo = form.repos.find((one) => one.path === dir);
  if (!dir || (repo ? inSpace(repo, key) : key === "")) return key;
  return repo?.spaces[0] ?? "";
}

/** 这一组仓库里先摆出来的几个：最近用过的，不够的拿列表里的补。 */
function cardsOf(repos: RepoView[], recent: string[], space: string): string[] {
  const used = recent.filter((path) => repos.some((one) => one.path === path && inSpace(one, space)));
  const rest = repos.filter((one) => one.listed && inSpace(one, space)).map((one) => one.path);
  return [...new Set([...used, ...rest])].slice(0, space ? FIRST_INSIDE : FIRST);
}

/** 各组仓库，和小标题一行、靠右；放不下的收进末尾的「+3」（同电脑版 `fit_row`）。 */
function SpaceTabs(props: { spaces: SpaceView[]; now: string; onPick: (key: string) => void }) {
  const { spaces, now } = props;
  const row = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  const [shown, setShown] = useState<number[] | null>(null);
  useLayoutEffect(() => {
    const el = row.current;
    if (!el) return;
    const widths = [...el.querySelectorAll<HTMLElement>("[data-key]")].map((tab) => tab.getBoundingClientRect().width);
    const on = spaces.findIndex((one) => one.key === now);
    const fits = Array.from(fit_tabs(new Float32Array(widths), on, el.clientWidth, SPACE_MORE, 2));
    const next = fits.length < spaces.length ? fits : null;
    if (JSON.stringify(next) !== JSON.stringify(shown)) setShown(next);
  }, [JSON.stringify(spaces), now, width]);
  useEffect(() => {
    const watch = new ResizeObserver(() => setWidth(row.current?.clientWidth ?? 0));
    watch.observe(row.current!);
    return () => watch.disconnect();
  }, []);
  const folded = spaces.filter((_, at) => shown !== null && !shown.includes(at));
  return (
    <div class="ns-spaces" ref={row}>
      {spaces.map((one) => (
        <button
          key={one.key}
          data-key={one.key}
          class={`${one.key === now ? "on" : ""} ${folded.includes(one) ? "folded" : ""}`}
          aria-pressed={one.key === now}
          tabIndex={folded.includes(one) ? -1 : 0}
          onClick={() => props.onPick(one.key)}
        >
          <span>{one.name}</span>
          <i>{one.count}</i>
        </button>
      ))}
      {folded.length > 0 && (
        <button
          class="more"
          title={t("更多工作区")}
          onClick={(event) =>
            popMenu(event.currentTarget, folded.map((one) => ({ text: one.name, trail: `${one.count}`, run: () => props.onPick(one.key) })), { end: true, min: 200 })
          }
        >
          +{folded.length}
          <Icon name="down" />
        </button>
      )}
    </div>
  );
}

/** 仓库或目录：这一组里先摆的几个；选着的、在「其他…」里选过的总在里面。然后是临时会话、「其他…」。 */
function RepoCards(props: { repos: RepoView[]; recent: string[]; space: string; extra: string; dir: string; onPick: (dir: string) => void; onOther: () => void }) {
  const { repos, dir } = props;
  const all = repos.filter((one) => one.listed);
  const paths = cardsOf(repos, props.recent, props.space);
  for (const path of [props.extra, dir]) if (path && !paths.includes(path)) paths.push(path);
  const card = (key: string, name: string, small: string, on: boolean, run: () => void, tip?: string) => (
    <button key={key} class={on ? "on" : ""} aria-pressed={on} title={tip} onClick={run}>
      <b>{name}</b>
      <small>{small}</small>
    </button>
  );
  return (
    <div class="ns-cards">
      {paths.map((path) => {
        const now = all.some((one) => one.path === path) ? statusOf(path) : undefined;
        const small = now?.branch ? `${now.branch} · ${now.changes > 0 ? tf("{n} 个改动", { n: now.changes }) : t("无改动")}` : path;
        return card(path, repos.find((one) => one.path === path)?.name || baseName(path), small, path === dir, () => props.onPick(path), path);
      })}
      {card("~temp", t("临时会话"), t("在临时目录中打开"), dir === "", () => props.onPick(""))}
      {card("~other", t("其他…"), all.length > 0 ? tf("共 {n} 个仓库", { n: all.length }) : t("选择目录"), false, props.onOther)}
    </div>
  );
}

/** 选模型、思考深度、速度的弹层，选了不关：常几样一起选。 */
function ModelPick(props: {
  chat: boolean;
  models: Models;
  pick: Pick;
  now: ReturnType<typeof chatState>;
  onPick: (change: Partial<Pick>) => void;
  onReload: () => void;
}) {
  const { models, pick, now, onPick } = props;
  const choices = models.state === "ready" ? models.choices : null;
  const failed = models.state === "failed" && <div class="pempty">{tf("模型列表读取失败：{err}", { err: models.why })}</div>;
  const loading = models.state === "loading" && <div class="pempty">{t("正在读取模型列表…")}</div>;
  if (props.chat) {
    const levels = now.model?.efforts ?? [];
    const rows = now.model ? (choices?.tier_rows[now.model.id] ?? []) : [];
    return (
      <>
        <PickHead title={t("模型")} />
        {loading}
        {failed}
        {failed && (
          <button class="lnk ns-reload" onClick={props.onReload}>
            {t("重新读取")}
          </button>
        )}
        {choices && <ModelList models={choices.models} now={now.model?.id ?? ""} none={t("无模型可选")} onPick={(model) => onPick({ model })} />}
        {levels.length > 0 && <EffortSection levels={levels} now={now.effort} onPick={(effort) => onPick({ effort })} />}
        {rows.length > 0 && <TierSection rows={rows} now={now.tier} onPick={(tier) => onPick({ tier })} />}
      </>
    );
  }
  // 终端：模型是命令的参数。上次选的不在列表里（还没读到、主机上没有了）照样列在最前
  const all = (choices?.models ?? []).map((one) => ({ id: one.id, name: one.id, detail: one.name === one.id ? "" : one.name }));
  const row = (id: string, name: string) => (
    <PickRow on={pick.model === id} onClick={() => onPick({ model: id })}>
      {name}
    </PickRow>
  );
  const model = choices?.models.find((one) => one.id === pick.model);
  const levels = model ? model.efforts : (choices?.efforts ?? []);
  return (
    <>
      <PickHead title={t("模型")} />
      <ModelList
        many
        models={all}
        now={pick.model}
        first={
          <>
            {row("", t("默认"))}
            {pick.model && !all.some((one) => one.id === pick.model) && row(pick.model, pick.model)}
          </>
        }
        onPick={(id) => onPick({ model: id })}
      >
        {loading}
        {failed}
      </ModelList>
      {choices && levels.length === 0 && <div class="pempty">{choices.effort_note || t("模型名称已含思考深度。")}</div>}
      {levels.length > 0 && <EffortSection levels={levels} now={pick.effort} onPick={(effort) => onPick({ effort })} />}
    </>
  );
}

interface ReposPage {
  filters: { key: string; name: string; count: number }[];
  rows: { path: string; name: string; workspaces: { id: string; name: string }[] }[];
}

/** 选仓库的框（同电脑版 `QuickOpen`）：搜索、按工作区筛，第一行「不选仓库」，底下「其他目录…」。 */
function RepoPick(props: { dir: string; onPick: (dir: string) => void; onOther: () => void; onClose: () => void }) {
  void tick.value;
  const host = core();
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState(() => localStorage.getItem(WS_KEY) ?? "");
  const [selected, setSelected] = useState(0);
  const list = useRef<HTMLDivElement>(null);
  const page = host ? (JSON.parse(host.repos_page(filter)) as ReposPage) : { filters: [], rows: [] };
  // 筛的工作区删了：当作全部
  const on = page.filters.some((one) => one.key === filter) ? filter : "";
  const needle = query.trim().toLowerCase();
  const bare = t("不选仓库");
  const rows = [
    ...(!needle || bare.toLowerCase().includes(needle) ? [{ path: "", name: bare, mark: t("临时目录") }] : []),
    ...page.rows
      .filter((one) => !needle || one.name.toLowerCase().includes(needle) || one.path.toLowerCase().includes(needle))
      .map((one) => ({ path: one.path, name: one.name, mark: one.workspaces[0]?.name ?? t("未加入工作区") })),
  ];
  const at = Math.min(selected, Math.max(rows.length - 1, 0));
  useEffect(() => setSelected(0), [needle, on]);
  useEffect(() => {
    list.current?.querySelector(".ns-qrow.on")?.scrollIntoView({ block: "nearest" });
  }, [at]);
  const chips = page.filters.filter((one) => one.key !== "-" || one.count > 0);
  return (
    <Dialog title={t("选择仓库")} width={620} onClose={props.onClose}>
      <div class="ns-quick">
        <input
          class="field"
          ref={autofocus}
          value={query}
          placeholder={t("按仓库名称或路径查找")}
          onInput={(event) => setQuery(event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.isComposing || rows.length === 0) return;
            if (event.key === "ArrowDown" || event.key === "ArrowUp") {
              event.preventDefault();
              setSelected((at + (event.key === "ArrowDown" ? 1 : rows.length - 1)) % rows.length);
            } else if (event.key === "Enter") {
              event.preventDefault();
              props.onPick(rows[at].path);
            }
          }}
        />
        {page.filters.length > 1 && (
          <div class="ns-wsf">
            <span>{t("工作区")}</span>
            {chips.map((one) => (
              <button
                key={one.key}
                class={one.key === on ? "on" : ""}
                onClick={() => {
                  setFilter(one.key);
                  localStorage.setItem(WS_KEY, one.key);
                }}
              >
                {one.name}
                <small>{one.count}</small>
              </button>
            ))}
          </div>
        )}
        <div class="ns-qlist" ref={list}>
          {rows.map((one, index) => (
            <button
              key={one.path}
              class={`ns-qrow ${index === at ? "on" : ""}`}
              title={one.path || undefined}
              onClick={() => props.onPick(one.path)}
            >
              <Icon name={one.path ? "folderGit" : "msgSquare"} />
              <span class="ns-qt">
                <span>{one.name}</span>
                {one.path && <small>{one.path}</small>}
              </span>
              <span class="ns-qm">{one.mark}</span>
            </button>
          ))}
          {rows.length === 0 && <div class="pempty">{t("没有匹配的仓库")}</div>}
        </div>
        <div class="ns-qfoot">
          <button class="btn ghost" title={t("在非仓库目录中新建会话")} onClick={props.onOther}>
            <Icon name="folder" />
            {t("其他目录…")}
          </button>
        </div>
      </div>
    </Dialog>
  );
}

/** 会话开在哪：仓库的目录、新工作树、已有的工作树的目录。 */
type Spot = { kind: "here" } | { kind: "new" } | { kind: "tree"; path: string };

/** 新工作树默认的分支名：`kuai/月日-时分`（同电脑版 `default_branch`）。 */
function defaultBranch(): string {
  const now = new Date();
  const two = (n: number) => String(n).padStart(2, "0");
  return `kuai/${two(now.getMonth() + 1)}${two(now.getDate())}-${two(now.getHours())}${two(now.getMinutes())}`;
}

/** 一个已有的工作树（核心 `manage::WorktreeRow`）。 */
interface TreeRow {
  path: string;
  open: string;
  branch: string;
  state: string;
}

/** 「位置」一节（同电脑版 session_place.rs）：当前目录、新工作树、现有的工作树；选了新工作树的下面填分支、基于
 *  哪个提交，一行小字写建在哪、准备什么。 */
function Places(props: {
  repo: string;
  spot: Spot;
  onSpot: (spot: Spot) => void;
  typed: string;
  onTyped: (text: string) => void;
  branchDefault: string;
  base: "head" | "remote";
  onBase: (base: "head" | "remote") => void;
}) {
  const { spot, repo } = props;
  const host = core();
  const [trees, setTrees] = useState<TreeRow[]>([]);
  useEffect(() => {
    let gone = false;
    call<{ items: unknown[] }>("worktree.list", { repo }).then(
      (got) => {
        if (gone || !host) return;
        const rows = JSON.parse(host.worktree_rows(repo, JSON.stringify(got.items ?? []))) as TreeRow[];
        setTrees(rows.filter((row) => row.open));
      },
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [repo]);
  const fresh = spot.kind === "new";
  const nameOf = (tree: TreeRow) => (tree.branch && !tree.branch.startsWith("（") ? tree.branch : baseName(tree.path));
  const isOn = (tree: TreeRow) => spot.kind === "tree" && sameDir(spot.path, tree.open);
  const choose = (tree: TreeRow) => props.onSpot({ kind: "tree", path: tree.open });
  const shown = trees.filter((tree, at) => at < TREES || isOn(tree));
  const more = trees.filter((tree) => !shown.includes(tree));
  const bases = { head: t("仓库检出的提交"), remote: t("远程默认分支的最新提交（先获取）") };
  return (
    <>
      <div class="ns-choices">
        <Choice name={t("当前目录")} small={statusOf(repo)?.branch || repo} on={spot.kind === "here"} onClick={() => props.onSpot({ kind: "here" })} />
        <Choice name={t("新工作树")} small={t("在单独的目录中修改")} on={fresh} onClick={() => props.onSpot({ kind: "new" })} />
        {shown.map((tree) => (
          <Choice key={tree.path} name={nameOf(tree)} small={tree.state || t("现有工作树")} title={tree.path} on={isOn(tree)} onClick={() => choose(tree)} />
        ))}
      </div>
      {more.length > 0 && (
        <button
          class="btn sm ghost ns-more"
          onClick={(event) => popMenu(event.currentTarget, more.map((tree) => ({ text: nameOf(tree), run: () => choose(tree) })), { min: 220, max: 320 })}
        >
          {tf("其他工作树（{n}）", { n: more.length })}
          <Icon name="down" />
        </button>
      )}
      {fresh && (
        <>
          <div class="ns-tree">
            <span>{t("分支")}</span>
            <input
              ref={autofocus}
              value={props.typed}
              aria-label={t("分支")}
              placeholder={tf("留空使用 {value}", { value: props.branchDefault })}
              spellcheck={false}
              onInput={(event) => props.onTyped(event.currentTarget.value)}
            />
            <span>{t("基于")}</span>
            <button
              class="btn sm ghost"
              onClick={(event) =>
                popMenu(event.currentTarget, (["head", "remote"] as const).map((one) => ({ text: bases[one], on: props.base === one, run: () => props.onBase(one) })), { end: true })
              }
            >
              <span>{bases[props.base]}</span>
              <Icon name="down" />
            </button>
          </div>
          <div class="ns-pnote">{host?.place_note(repo, props.typed.trim() || props.branchDefault)}</div>
        </>
      )}
    </>
  );
}

const sameDir = (a: string, b: string) => a.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase() === b.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
