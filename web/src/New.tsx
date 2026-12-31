// 新建会话（同电脑版 session_new.rs）：从上到下是仓库或目录、位置、运行环境，都直接摆着选；最下面是首条消息，预设和
// 模型在它底下的弹层里选。顶栏右边选开成对话还是终端。选项由核心算（预设、仓库、命令怎么拼）；上次选的记在这个浏览器里。
import { effect, signal } from "@preact/signals";
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { AttachStrip, dropDraft, keepFresh, prepare, toDrafts, Zoom, type Draft } from "./attach";
import type { CommandView, ImageRef, ModeView } from "./chat-types";
import { AddButton, ModeChip, ModeKept, typeMark } from "./chatPick";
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
import { pickRunner, RunnerSection, type Boxes, type RunnerLook, type RunnerMark } from "./Runner";
import { Opening, opened } from "./Chat";
import { showTerminal, termPrefs } from "./termPrefs";
import { call, can, core, generation, go, hostName, keyed, listed, listedKeys, open, see, termSize, tick, type Call, type Tool } from "./state";
import type { Filling } from "./taskParts";
import { Choice } from "./sessionParts";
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
/** 全部仓库里先摆几个，一组里的先摆几个；记几个用过的 */
const FIRST = 4;
const FIRST_INSIDE = 8;
const RECENT = 40;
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
  const [browsing, setBrowsing] = useState(false);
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
    setPreset(id);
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
  const models = usePreset(takesModel ? preset : null, asChat, reload);
  const choices = models.state === "ready" ? models.got : null;
  const now: AiNow = settled(models, NEW_RULE, { seat: preset, model: pick.model, effort: pick.effort, tier: asChat ? (pick.tier ?? "") : "" });
  // 记着的权限模式这一家没有的，照它默认的；还没读到时照记着的发：空着的主机当成没选，会变成「完全访问」
  const kind = !choices || choices.modes.some((one) => one.id === pick.mode) ? pick.mode : "";
  const mode = kind || (choices?.mode ?? "");
  const used = weekUsed();
  const seats = useMemo(() => (host ? (JSON.parse(host.new_seats(chat, inside, used)) as AiSeat[]) : []), [host, tick.value, chat, inside, used]);

  // 弹层里换预设时焦点留在那一排
  useEffect(() => void (document.querySelector(".aipop") ?? area.current?.focus()), [takesText]);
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
        <section class="ns-part">
          <div class="ns-lab">
            <h4>{t("仓库或目录")}</h4>
            {form.offer.tabs.length > 0 && (
              <SlideStrip chips label={t("工作区")} now={space} onPick={chooseSpace} items={form.offer.tabs.map((one) => ({ key: one.key, text: one.name, count: one.count }))} />
            )}
          </div>
          <RepoCards repos={form.repos} recent={saved.recent} space={space} extra={extra} dir={dir} onPick={chooseDir}>
            <Popup
              float
              align="right"
              class="aipop rp"
              button={(open, toggle) => (
                <button aria-haspopup="dialog" aria-expanded={open} onClick={toggle}>
                  <b>{t("其他…")}</b>
                  <small>{form.offer.items.length > 0 ? tf("共 {n} 个仓库", { n: form.offer.items.length }) : t("选择目录")}</small>
                </button>
              )}
            >
              {(close) => (
                <ItemPick
                  one
                  none={{ text: t("不选仓库"), note: t("临时目录") }}
                  offer={form.offer}
                  group={space}
                  chosen={dir ? [dir] : []}
                  onChange={([path = ""]) => {
                    close();
                    if (path) setExtra(path);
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
          </RepoCards>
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
          </div>,
        )}
      </div>
      {browsing && (
        <DirBrowser
          title={tf("选择 {name} 上的目录", { name: hostName() })}
          start={repo ? "" : dir}
          onPick={(path) => {
            setExtra(path);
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

function baseName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

const inSpace = (repo: RepoView, key: string): boolean => key === "" || repo.spaces.includes(key);

/** 照哪一组列（同电脑版 `scope::space_for`）：选着的仓库不在 `kept` 里的换成它在的那一组，别的目录是全部。 */
function spaceFor(form: NewForm, dir: string, kept: string): string {
  const key = form.offer.tabs.some((one) => one.key === kept) ? kept : "";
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

/** 仓库或目录：这一组里先摆的几个；选着的、在「其他…」里选过的总在里面。然后是临时会话、「其他…」（`children`）。 */
function RepoCards(props: { repos: RepoView[]; recent: string[]; space: string; extra: string; dir: string; onPick: (dir: string) => void; children: ComponentChildren }) {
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
      {props.children}
    </div>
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
