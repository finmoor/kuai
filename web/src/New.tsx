// 新建会话（同电脑版 session_new.rs）：卡片里写首条消息，底下选开成对话还是终端、程序、模型、思考深度，
// 卡片下面选仓库或目录。选项由核心算（预设、仓库、命令怎么拼）；各程序上次选的记在这个浏览器里。
import { effect, signal } from "@preact/signals";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import { AttachStrip, dropDraft, prepare, toDrafts, Zoom, type Draft } from "./attach";
import type { CommandView, ModelView, ModeView } from "./chat-types";
import { ModeChip, modelHit, ModeKept, SEARCH_FROM, Trigger } from "./chatPick";
import { effort_name } from "./core/fr_web";
import { DirBrowser } from "./DirBrowser";
import { Avatar } from "./Head";
import { recognizeDir, statusOf } from "./gitState";
import { Icon } from "./icons";
import { t, tf, tk } from "./i18n";
import { losable } from "./leave";
import { PresetIcon, type IconView } from "./ManagePresets";
import { pickRunner, RunnerIcon, RunnerPick, type Boxes, type RunnerLook, type RunnerMark } from "./Runner";
import { call, can, core, go, hostName, keyed, listed, listedKeys, open, see, termSize, tick, type Call, type Tool } from "./state";
import type { Filling } from "./taskParts";
import { TokenMenuView, useTokenMenu } from "./tokenMenu";
import { autofocus, Dialog, fail, Popup, reason } from "./ui";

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
  workspace: string;
  /** 在仓库列表里；假的是开过会话的别的目录 */
  listed: boolean;
}

interface NewForm {
  presets: PresetView[];
  repos: RepoView[];
  workspaces: string[];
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
}

export interface Pick {
  model: string;
  effort: string;
  mode: string;
  tier?: string;
}

/** 上次选的。 */
interface Saved {
  chat: boolean;
  preset: string;
  dir: string;
  chatPicks: Record<string, Pick>;
  termPicks: Record<string, Pick>;
  /** 各种运行环境里填的 */
  boxes: Boxes;
}

const KEY = keyed("kuai.new");
/** 选仓库的框上次按哪个工作区筛 */
const WS_KEY = keyed("kuai.new.ws");
const NO_PICK: Pick = { model: "", effort: "", mode: "", tier: "" };
/** 速度的「标准」（同 fr-core `TIER_STANDARD`） */
const STANDARD = "default";

/** 首条消息、附件写了一半离开：回来还在（附件刷新以后没有了）；起着的时候离开也一样，没起成的不丢 */
const TEXT_KEY = keyed("kuai.new.text");
const typed = signal(sessionStorage.getItem(TEXT_KEY) ?? "");
const attached = signal<Draft[]>([]);
const starting = signal(false);
effect(() => (typed.value ? sessionStorage.setItem(TEXT_KEY, typed.value) : sessionStorage.removeItem(TEXT_KEY)));
losable("attached", () => attached.value.length);

/** 没记过（头一次用）是 null。 */
function load(): Saved | null {
  const blank: Saved = { chat: true, preset: "", dir: "", chatPicks: {}, termPicks: {}, boxes: {} };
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
    (async () => {
      const source = JSON.parse(host.models(preset, chat, reload > 0)) as
        | { kind: "ready"; choices: ModelChoices }
        | { kind: "ask"; call: Call };
      if (source.kind === "ready") return source.choices;
      const result = await call(source.call.method, source.call.params);
      return JSON.parse(host.models_from(preset, chat, JSON.stringify(result))) as ModelChoices;
    })().then(
      (choices) => !gone && setModels({ state: "ready", choices }),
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
  const saved: Saved = remembered ?? { chat: true, preset: "", dir: "", chatPicks: {}, termPicks: {}, boxes: {} };
  const [chat, setChat] = useState(saved.chat);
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
  // 运行环境：没动过是 null，照预设的；`boxAsk` 是弹层开着，`tried` 是按过「开始」（没填对的这时才说）
  const [box, setBox] = useState<Filling | null>(null);
  const [boxAsk, setBoxAsk] = useState(false);
  const [tried, setTried] = useState(false);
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
    setTried(false);
    setPreset(id);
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
    el.style.height = "auto";
    const most = 12 * 22.5;
    el.style.height = `${Math.max(3 * 22.5, Math.min(el.scrollHeight, most))}px`;
    el.style.overflowY = el.scrollHeight > most ? "auto" : "hidden";
  }, [text, takesText]);

  const repo = form?.repos.find((one) => one.listed && one.path === dir) ?? null;
  const menu = useTokenMenu({ text, caret, commands: asChat ? (choices?.commands ?? []) : [], cwd: place, off: !asChat });
  const take = (index: number) => {
    const next = menu.take(index);
    if (!next) return;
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
    if (env && (env.problem || env.missing)) {
      setTried(true);
      return setBoxAsk(true);
    }
    starting.value = true;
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
      // 「其他目录…」选的就是仓库：登记进列表，它的分支、改动、Git 页才看得到
      if (dir) void recognizeDir(dir);
      const boxes = box?.key && box.typed ? { ...saved.boxes, [box.key]: box.typed } : saved.boxes;
      const next: Saved = { chat, preset, dir, chatPicks, termPicks, boxes };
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

  if (!form) return <div class="empty" />;

  const placeholder = asChat
    ? choices?.commands.some((one) => one.skill)
      ? t("首条消息 · @ 文件 · $ 技能 · / 命令")
      : t("首条消息 · @ 文件 · / 命令")
    : t("首条消息（可留空，启动后发送）");
  const branch = repo ? statusOf(repo.path)?.branch : "";
  return (
    <div
      class="ns-page"
      onDragOver={(event) => event.preventDefault()}
      onDrop={(event) => {
        event.preventDefault();
        if (event.dataTransfer?.files.length) add(event.dataTransfer.files);
      }}
    >
      <div class="ns-col">
        <h2 class="ns-title">{t("新建会话")}</h2>
        <div class="ns-card">
          {menu.menu && <TokenMenuView menu={menu.menu} below onHover={menu.hover} onPick={take} />}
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
            <div key="shell" class="ns-shell">{repo ? tf("在 {repo} 中打开终端。", { repo: repo.name }) : dir ? tf("在 {repo} 中打开终端。", { repo: baseName(dir) }) : t("在临时目录中打开终端。")}</div>
          )}
          <div key="row" class="ns-row">
            {takesText && (
              <button class="ns-clip" title={t("添加图片或文件")} onClick={() => files.current?.click()}>
                <Icon name="clip" />
              </button>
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
            <span class="ns-seg">
              <button
                class={asChat ? "on" : ""}
                disabled={Boolean(noChat)}
                aria-label={t("对话")}
                title={noChat || undefined}
                onClick={() => setChat(true)}
              >
                <Icon name="msgSquare" />
                <span>{t("对话")}</span>
              </button>
              <button class={asChat ? "" : "on"} aria-label={t("终端")} onClick={() => setChat(false)}>
                <Icon name="term" />
                <span>{t("终端")}</span>
              </button>
            </span>
            <span class="ns-sp" />
            {asChat && choices && (
              <ModeChip below modes={choices.modes} mode={now.mode} unset={t("按预设")} onPick={(id) => setPick({ mode: id })} />
            )}
            {asChat && !choices && now.mode && <ModeKept mode={now.mode} />}
            <Popup
              align="right"
              class="ns-pick3"
              button={(isOpen, toggle) => (
                <Trigger open={isOpen} onClick={toggle}>
                  {chosen && asChat ? (
                    <>
                      <PresetIcon icon={chosen.chat_icon} />
                      <span class="mn" title={now.model?.name ?? chosen.chat_name}>
                        {now.model?.name ?? chosen.chat_name}
                      </span>
                      {now.effort && <span class="mut">{effort_name(now.effort)}</span>}
                      {now.tier && now.tier !== STANDARD && <Icon name="zap" class="zap" />}
                    </>
                  ) : chosen ? (
                    <>
                      <PresetIcon icon={chosen.icon} />
                      <span class="mn" title={chosen.name}>
                        {chosen.name}
                      </span>
                      {chosen.term_model && pick.model && <span class="mut">{pick.model}</span>}
                    </>
                  ) : (
                    <>
                      <Icon name="term" class="ns-ti" />
                      <span>{t("终端")}</span>
                    </>
                  )}
                </Trigger>
              )}
            >
              {(close) => (
                <Pick3
                  presets={presets}
                  preset={preset}
                  chat={asChat}
                  models={models}
                  pick={pick}
                  now={now}
                  takesModel={takesModel}
                  inside={inside}
                  onPreset={(id) => {
                    if (id === preset) return;
                    choosePreset(id);
                    setReload(0);
                  }}
                  onPick={setPick}
                  onReload={() => setReload((n) => n + 1)}
                  onClose={close}
                />
              )}
            </Popup>
            <button class="ns-send" title={t("开始（Enter）")} disabled={busy} onClick={() => void start()}>
              {busy ? <i class="spin sm" /> : <Icon name="up" />}
            </button>
          </div>
        </div>
        {/* 卡片下面：在哪个仓库或目录（同电脑版 `render_where`）：仓库写分支，目录写完整路径，都不选是临时会话 */}
        <div class="ns-where">
          <button class="ns-repo" title={t("仓库或目录")} onClick={() => setDialog("repo")}>
            {dir ? <Avatar name={repo?.name ?? baseName(dir)} kind="repo" /> : <i class="ns-tchip" />}
            {repo ? repo.name : dir ? baseName(dir) : t("临时会话")}
            <Icon name="down" class="cv" />
          </button>
          {repo && can("worktree") ? (
            <PlacePick
              repo={repo.path}
              branch={branch ?? ""}
              spot={spot}
              onSpot={setSpot}
              typed={branchTyped}
              onTyped={setBranchTyped}
              branchDefault={branchDefault}
              base={base}
              onBase={setBase}
            />
          ) : repo ? (
            branch && (
              <span class="ns-tail">
                <Icon name="branch" />
                {branch}
              </span>
            )
          ) : (
            <span class="ns-tail">{dir || t("主机临时目录")}</span>
          )}
          {env?.shown && (
            <RunnerPick
              look={env}
              now={box}
              tried={tried}
              open={boxAsk}
              onOpen={setBoxAsk}
              onPick={(key) => {
                setTried(false);
                setBox(pickRunner(key, env, saved.boxes));
              }}
              onChange={setBox}
              onLeave={go}
            />
          )}
        </div>
      </div>
      {dialog === "repo" && (
        <RepoPick
          dir={dir}
          onPick={(path) => {
            setDir(path);
            setDialog(null);
            area.current?.focus();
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
            setDir(path);
            setDialog(null);
            area.current?.focus();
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

/** 选程序、模型、思考深度的弹层（同电脑版 `pick3`）：三栏。选程序、模型不关，选了思考深度关。 */
function Pick3(props: {
  presets: PresetView[];
  preset: string;
  chat: boolean;
  models: Models;
  pick: Pick;
  now: ReturnType<typeof chatState>;
  takesModel: boolean;
  /** 选了运行环境：命令放不进去的预设不能选 */
  inside: boolean;
  onPreset: (id: string) => void;
  onPick: (change: Partial<Pick>) => void;
  onReload: () => void;
  onClose: () => void;
}) {
  const { models, pick, now } = props;
  const [query, setQuery] = useState("");
  const choices = models.state === "ready" ? models.choices : null;
  const all = choices?.models ?? [];
  const search = all.length > SEARCH_FROM;
  const wanted = search ? query.trim() : "";
  const shown = all.filter((one) => modelHit(wanted, one.id, one.name, one.detail));
  // 换了程序：搜索框清空
  useEffect(() => setQuery(""), [props.preset, props.chat]);

  const empty = (text: string) => <div class="pempty">{text}</div>;
  const check = <Icon name="check" class="pck" />;
  let modelCol;
  let effortCol;
  if (props.chat) {
    if (models.state === "failed") {
      modelCol = (
        <>
          {empty(tf("模型列表读取失败：{err}", { err: models.why }))}
          <button class="ns-reload" onClick={props.onReload}>
            {t("重新读取")}
          </button>
        </>
      );
      effortCol = empty("—");
    } else if (!choices) {
      modelCol = empty(t("正在读取模型列表…"));
      effortCol = empty("—");
    } else {
      const chosen = props.presets.find((one) => one.id === props.preset);
      modelCol = (
        <>
          {all.length === 0 && empty(t("无模型可选"))}
          {all.length > 0 && shown.length === 0 && empty(t("没有匹配的模型"))}
          {shown.map((one) => {
            const on = now.model?.id === one.id;
            return (
              <button key={one.id} class={`prow ${on ? "on" : ""}`} onClick={() => props.onPick({ model: one.id })}>
                {chosen && <PresetIcon icon={chosen.chat_icon} />}
                <span class="pn">{one.name}</span>
                {one.detail && <span class="psub">{one.detail}</span>}
                {on && check}
              </button>
            );
          })}
        </>
      );
      const levels = now.model?.efforts ?? [];
      const rows = now.model ? (choices.tier_rows[now.model.id] ?? []) : [];
      effortCol = (
        <>
          {levels.length === 0 && empty("—")}
          {levels.map((level) => {
            const on = level === now.effort;
            return (
              <button
                key={level}
                class={`prow ${on ? "on" : ""}`}
                onClick={() => {
                  props.onPick({ effort: level });
                  props.onClose();
                }}
              >
                <span class="pn">{effort_name(level)}</span>
                {on && check}
              </button>
            );
          })}
          {/* 速度：选了不关（常和思考深度一起选） */}
          {rows.length > 0 && (
            <div class="ptiers">
              <div class="ptierh">{t("速度")}</div>
              {rows.map((row) => {
                const on = row.id === (now.tier || STANDARD);
                return (
                  <button
                    key={row.id}
                    class={`prow ${on ? "on" : ""}`}
                    disabled={!row.usable}
                    title={row.detail || undefined}
                    onClick={() => props.onPick({ tier: row.id })}
                  >
                    <span class="pn">{row.name}</span>
                    {on && check}
                  </button>
                );
              })}
            </div>
          )}
        </>
      );
    }
  } else if (!props.takesModel) {
    modelCol = empty(t("无模型可选"));
    effortCol = empty("—");
  } else {
    // 终端：模型是命令的参数。上次选的不在列表里（还没读到、主机上没有了）照样列在最前
    const rows: { id: string; name: string }[] = shown.map((one) => ({ id: one.id, name: one.name }));
    if (!wanted && pick.model && !rows.some((one) => one.id === pick.model)) rows.unshift({ id: pick.model, name: "" });
    const model = all.find((one) => one.id === pick.model);
    const levels = model ? model.efforts : (choices?.efforts ?? []);
    modelCol = (
      <>
        {!wanted && (
          <button class={`prow ${!pick.model ? "on" : ""}`} onClick={() => props.onPick({ model: "" })}>
            <span class="pn">{t("默认")}</span>
            {!pick.model && check}
          </button>
        )}
        {wanted && shown.length === 0 && all.length > 0 && empty(t("没有匹配的模型"))}
        {rows.map((one) => {
          const on = one.id === pick.model;
          return (
            <button key={one.id} class={`prow ${on ? "on" : ""}`} onClick={() => props.onPick({ model: one.id })}>
              <span class="pn ns-mono">{one.id}</span>
              {one.name && one.name !== one.id && <span class="psub">{one.name}</span>}
              {on && check}
            </button>
          );
        })}
        {models.state === "loading" && empty(t("正在读取模型列表…"))}
        {models.state === "failed" && empty(tf("模型列表读取失败：{err}", { err: models.why }))}
      </>
    );
    effortCol =
      choices && levels.length === 0 ? (
        empty(choices.effort_note || t("模型名称已含思考深度。"))
      ) : (
        <>
          {(levels.length > 0 ? levels : [""]).map((level) => {
            const on = level === pick.effort;
            return (
              <button
                key={level}
                class={`prow ${on ? "on" : ""}`}
                onClick={() => {
                  props.onPick({ effort: level });
                  props.onClose();
                }}
              >
                <span class="pn">{effort_name(level)}</span>
                {on && check}
              </button>
            );
          })}
        </>
      );
  }

  return (
    <div class="pick ns-p3">
      <div class="pcols">
        <div class="pcol ns-p3a">
          <div class="colh">{t("程序")}</div>
          <div class="plist">
            {props.presets.map((one) => {
              const on = one.id === props.preset;
              const off = props.inside && !on ? one.bound : "";
              return (
                <button key={one.id} class={`prow ${on ? "on" : ""}`} disabled={Boolean(off)} title={off || undefined} onClick={() => props.onPreset(one.id)}>
                  <PresetIcon icon={props.chat && one.chat ? one.chat_icon : one.icon} />
                  <span class="pn ns-cut">{props.chat && one.chat ? one.chat_name : one.name}</span>
                  {one.runner && <RunnerIcon runner={one.runner} />}
                  {!one.chat && <span class="ns-tag">{t("终端")}</span>}
                  {on && check}
                </button>
              );
            })}
            <button class={`prow ${!props.preset ? "on" : ""}`} onClick={() => props.onPreset("")}>
              <Icon name="term" class="ns-ti" />
              <span class="pn">{t("终端")}</span>
              {!props.preset && check}
            </button>
          </div>
        </div>
        <div class="pcol">
          <div class="colh">{t("模型")}</div>
          {search && (
            <div class="psrch">
              <Icon name="search" />
              <input
                ref={autofocus}
                value={query}
                placeholder={t("搜索模型")}
                onInput={(event) => setQuery(event.currentTarget.value)}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && shown[0]) {
                    event.preventDefault();
                    props.onPick({ model: shown[0].id });
                  }
                }}
              />
            </div>
          )}
          <div class="plist" style={{ maxHeight: search ? "330px" : "360px" }}>
            {modelCol}
          </div>
        </div>
        <div class="pcol ns-p3c">
          <div class="colh">{t("思考深度")}</div>
          <div class="plist">{effortCol}</div>
        </div>
      </div>
    </div>
  );
}

interface ReposPage {
  filters: { key: string; name: string; count: number; hue: number | null }[];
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
                {one.hue != null && <i class={`whm whue${one.hue}`} />}
                {one.key === "-" && <i class="whm ns-unb" />}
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
type Spot = { kind: "here" } | { kind: "new" } | { kind: "tree"; path: string; branch: string };

/** 新工作树默认的分支名：`kuai/月日-时分`（同电脑版 `default_branch`）。 */
function defaultBranch(): string {
  const now = new Date();
  const two = (n: number) => String(n).padStart(2, "0");
  return `kuai/${two(now.getMonth() + 1)}${two(now.getDate())}-${two(now.getHours())}${two(now.getMinutes())}`;
}

/** 目录的最后一段（工作树没有分支时写它）。 */
const shortDir = (path: string) => path.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? path;

/** 一个已有的工作树（核心 `manage::WorktreeRow`）。 */
interface TreeRow {
  path: string;
  open: string;
  branch: string;
  state: string;
}

/** 仓库后面的「在哪里工作」（同电脑版 `render_place`）：平时写分支，选了新工作树写「新工作树 分支名」；
 *  点开 380 宽的弹层选当前目录、新工作树（分支、基于、建在哪）、已有的工作树。 */
function PlacePick(props: {
  repo: string;
  branch: string;
  spot: Spot;
  onSpot: (spot: Spot) => void;
  typed: string;
  onTyped: (text: string) => void;
  branchDefault: string;
  base: "head" | "remote";
  onBase: (base: "head" | "remote") => void;
}) {
  const { spot } = props;
  const name = props.typed.trim() || props.branchDefault;
  const content =
    spot.kind === "new" ? (
      <>
        <Icon name="plus" />
        {t("新工作树")}
        <span class="ns-mono">{name}</span>
      </>
    ) : spot.kind === "tree" ? (
      <>
        <Icon name="gitBranch" />
        {spot.branch || shortDir(spot.path)}
      </>
    ) : (
      <>
        <Icon name="gitBranch" />
        {props.branch || t("当前目录")}
      </>
    );
  // 下面放不下（窗口矮）时往上弹
  const [up, setUp] = useState(false);
  return (
    <Popup
      align="left"
      up={up}
      class="pick ns-place"
      button={(open, toggle) => (
        <button
          class={`ns-tail ns-placec ${open ? "open" : ""} ${spot.kind === "new" ? "marked" : ""}`}
          onClick={(event) => {
            setUp(window.innerHeight - event.currentTarget.getBoundingClientRect().bottom < 440);
            toggle();
          }}
        >
          {content}
          <Icon name="down" class="cv" />
        </button>
      )}
    >
      {(close) => <PlaceMenu {...props} close={close} />}
    </Popup>
  );
}

function PlaceMenu(props: Parameters<typeof PlacePick>[0] & { close: () => void }) {
  const { spot } = props;
  const host = core();
  const [trees, setTrees] = useState<TreeRow[]>([]);
  // 打开时读仓库的工作树
  useEffect(() => {
    let gone = false;
    call<{ items: unknown[] }>("worktree.list", { repo: props.repo }).then(
      (got) => {
        if (gone || !host) return;
        const rows = JSON.parse(host.worktree_rows(props.repo, JSON.stringify(got.items ?? []))) as TreeRow[];
        setTrees(rows.filter((row) => row.open));
      },
      () => undefined,
    );
    return () => {
      gone = true;
    };
  }, [props.repo]);
  const name = props.typed.trim() || props.branchDefault;
  const pick = (next: Spot) => {
    props.onSpot(next);
    if (next.kind !== "new") props.close();
  };
  const here = spot.kind === "here";
  const fresh = spot.kind === "new";
  return (
    <div class="ns-placem">
      <div class="colh">{t("位置")}</div>
      <div class="plist">
        <button class={`prow ${here ? "on" : ""}`} onClick={() => pick({ kind: "here" })}>
          <Icon name="gitBranch" class="ns-ti" />
          {t("当前目录")}
          {props.branch && <span class="ns-tag">{props.branch}</span>}
          {here && <Icon name="check" class="pck" />}
        </button>
        <button class={`prow ${fresh ? "on" : ""}`} onClick={() => pick({ kind: "new" })}>
          <Icon name="plus" class="ns-ti" />
          {t("新工作树")}
          {fresh && <Icon name="check" class="pck" />}
        </button>
        {fresh && (
          <div class="ns-newtree">
            <div class="ns-lb">{t("分支")}</div>
            <input
              class="field"
              ref={autofocus}
              value={props.typed}
              placeholder={tf("留空使用 {value}", { value: props.branchDefault })}
              spellcheck={false}
              onInput={(event) => props.onTyped(event.currentTarget.value)}
              onKeyDown={(event) => event.key === "Enter" && props.close()}
            />
            <div class="ns-lb top">{t("基于")}</div>
            {(["head", "remote"] as const).map((one) => (
              <button key={one} class="ns-radio" role="radio" aria-checked={props.base === one} onClick={() => props.onBase(one)}>
                <i class={props.base === one ? "on" : ""} />
                {one === "head" ? t("仓库检出的提交") : t("远程默认分支的最新提交（先获取）")}
              </button>
            ))}
            <div class="ns-pnote">{host?.place_note(props.repo, name)}</div>
          </div>
        )}
      </div>
      {trees.length > 0 && (
        <>
          <div class="colh ns-colt">{t("现有工作树")}</div>
          <div class="plist ns-trees">
            {trees.map((tree) => {
              const on = spot.kind === "tree" && sameDir(spot.path, tree.path);
              const label = tree.branch && !tree.branch.startsWith("（") ? tree.branch : shortDir(tree.path);
              return (
                <button key={tree.path} class={`prow ${on ? "on" : ""}`} title={tree.path} onClick={() => pick({ kind: "tree", path: tree.open, branch: label })}>
                  <Icon name="gitBranch" class="ns-ti" />
                  <span class="ns-cut">{label}</span>
                  {tree.state && <span class="ns-tag">{tree.state}</span>}
                  {on && <Icon name="check" class="pck" />}
                </button>
              );
            })}
          </div>
        </>
      )}
    </div>
  );
}

const sameDir = (a: string, b: string) => a.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase() === b.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
