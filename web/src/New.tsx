// 新建会话：开成对话还是终端、程序（主机上的预设）、模型、仓库或目录、第一句话。
// 选项由核心算（预设、仓库、命令怎么拼）；上次选的记在这个浏览器里。
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "preact/hooks";
import type { Attached, ModelView, ModeView } from "./chat-types";
import { readImages, Thumbs } from "./Chat";
import { stampCall } from "./chatPrefs";
import { effort_name } from "./core/fr_web";
import { Avatar } from "./Head";
import { statusOf } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { toolIcon } from "./Shell";
import { call, core, go, keyed, listed, listedKeys, open, see, termSize, tick, type Call, type Tool } from "./state";
import { autofocus, fail, input, Item, Popup, reason } from "./ui";

interface PresetView {
  id: string;
  name: string;
  tool: Tool;
  chat: boolean;
  term_model: boolean;
}

export interface RepoView {
  path: string;
  name: string;
  workspace: string;
}

interface NewForm {
  presets: PresetView[];
  repos: RepoView[];
  workspaces: string[];
  /** 主机的「默认运行」 */
  default: string;
}

export interface ModelChoices {
  models: ModelView[];
  efforts: string[];
  modes: ModeView[];
  mode: string;
}

export interface Pick {
  model: string;
  effort: string;
  mode: string;
}

/** 上次选的。 */
interface Saved {
  chat: boolean;
  preset: string;
  dir: string;
  chatPicks: Record<string, Pick>;
  termPicks: Record<string, Pick>;
}

const KEY = keyed("kuai.new");
const NO_PICK: Pick = { model: "", effort: "", mode: "" };

/** 没记过（头一次用）是 null。 */
function load(): Saved | null {
  const blank: Saved = { chat: true, preset: "", dir: "", chatPicks: {}, termPicks: {} };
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

/** 预设能选的模型：读着、读到了、没读到。`wanted` 为假（这个预设不能选模型）时不读。 */
export function useModels(preset: string, chat: boolean, wanted: boolean): Models {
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
      const source = JSON.parse(host.models(preset, chat, false)) as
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
  }, [host, preset, chat, wanted]);
  return models;
}

export function NewPage(props: { dir?: string }) {
  void tick.value;
  const host = core();
  const form = useMemo(() => (host ? (JSON.parse(host.new_form()) as NewForm) : null), [host, tick.value]);
  const remembered = useMemo(load, []);
  const saved: Saved = remembered ?? { chat: true, preset: "", dir: "", chatPicks: {}, termPicks: {} };
  const [chat, setChat] = useState(saved.chat);
  // 头一次用：先选上第一个能开对话的预设（`null` 是还没定）
  const [picked, setPreset] = useState<string | null>(remembered ? saved.preset : null);
  const preset = picked ?? "";
  const [dir, setDir] = useState(props.dir ?? saved.dir);
  const [pick, setPick] = useState<Pick>(NO_PICK);
  const [text, setText] = useState("");
  const [images, setImages] = useState<Attached[]>([]);
  const [busy, setBusy] = useState(false);
  const area = useRef<HTMLTextAreaElement>(null);

  useEffect(() => area.current?.focus(), []);
  useLayoutEffect(() => {
    const el = area.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 260)}px`;
    el.style.overflowY = el.scrollHeight > 260 ? "auto" : "hidden";
  }, [text]);

  // 头一次用先选主机的「默认运行」；记着的预设删了：对话换成第一个能开对话的，终端换成只开 shell
  const presets = form?.presets ?? [];
  const chosen = presets.find((one) => one.id === preset) ?? null;
  useEffect(() => {
    if (!form || chosen || picked === "") return;
    if (picked === null && form.default) return setPreset(form.default);
    setPreset(chat ? (presets.find((one) => one.chat)?.id ?? "") : "");
  }, [form, picked]);
  // 这个预设开不了对话：改成终端
  const asChat = chat && (chosen?.chat ?? false);

  // 换了预设、换了开法：换成这个预设上次选的模型，重新读能选的
  useEffect(() => {
    const picks = asChat ? saved.chatPicks : saved.termPicks;
    setPick(picks[preset] ?? NO_PICK);
  }, [host, preset, asChat, chosen?.id]);
  const models = useModels(chosen?.id ?? "", asChat, chosen != null && (asChat || chosen.term_model));

  if (!form) return <div class="empty" />;

  const start = async () => {
    if (busy || !host) return;
    setBusy(true);
    try {
      let where = dir;
      if (!where) {
        const ask = JSON.parse(host.dir_ask(preset)) as Call;
        where = (await call<{ path: string }>(ask.method, ask.params)).path;
      }
      const request = {
        chat: asChat,
        preset,
        model: pick.model,
        effort: pick.effort,
        mode: asChat ? pick.mode : "",
        text,
        images: asChat ? images.map(({ mime, data, name }) => ({ mime, data, name })) : [],
      };
      const { cols, rows } = termSize();
      const what = JSON.parse(host.start(JSON.stringify(request), where, await listedKeys(), cols, rows)) as Call;
      const id = await open(stampCall(what));
      const next: Saved = { ...saved, chat, preset, dir };
      if (preset) {
        const picks = { ...(asChat ? next.chatPicks : next.termPicks) };
        if (pick.model || pick.effort || pick.mode) picks[preset] = pick;
        else delete picks[preset];
        if (asChat) next.chatPicks = picks;
        else next.termPicks = picks;
      }
      localStorage.setItem(KEY, JSON.stringify(next));
      await listed(id);
      see(id);
      go(`/s/${encodeURIComponent(id)}`, true);
    } catch (err) {
      fail(reason(err));
      setBusy(false);
    }
  };

  const repo = form.repos.find((one) => one.path === dir) ?? null;
  const icon = chosen ? toolIcon(chosen.tool) : { name: "prompt", class: "" };
  return (
    <div class="newp">
      <h2>{t("新建会话")}</h2>
      <div
        class="comp"
        onDragOver={(event) => event.preventDefault()}
        onDrop={(event) => {
          event.preventDefault();
          if (asChat && event.dataTransfer?.files.length) {
            void readImages(event.dataTransfer.files).then((more) => setImages((now) => [...now, ...more]));
          }
        }}
      >
        {asChat && <Thumbs images={images} onRemove={(index) => setImages(images.filter((_, at) => at !== index))} />}
        <textarea
          ref={area}
          rows={2}
          value={text}
          placeholder={chosen ? t("首条消息（可留空，启动后发送）") : dir ? t("在所选目录中打开终端。") : t("在临时目录中打开终端。")}
          disabled={!chosen}
          onInput={(event) => setText(event.currentTarget.value)}
          onPaste={(event) => {
            const pasted = Array.from(event.clipboardData?.files ?? []);
            if (asChat && pasted.length > 0) {
              event.preventDefault();
              void readImages(pasted).then((more) => setImages((now) => [...now, ...more]));
            }
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
              event.preventDefault();
              void start();
            }
          }}
        />
        <div class="row">
          {asChat && (
            <label class="ib clip" title={t("添加图片或文件")}>
              <Icon name="clip" />
              <input
                type="file"
                accept="image/*"
                multiple
                hidden
                onChange={(event) => {
                  const files = event.currentTarget.files;
                  if (files?.length) void readImages(files).then((more) => setImages((now) => [...now, ...more]));
                  event.currentTarget.value = "";
                }}
              />
            </label>
          )}
          <span class="seg">
            <button class={asChat ? "on" : ""} disabled={!chosen?.chat} onClick={() => setChat(true)}>
              <Icon name="chat" />
              {t("对话")}
            </button>
            <button class={asChat ? "" : "on"} onClick={() => setChat(false)}>
              <Icon name="term" />
              {t("终端")}
            </button>
          </span>
          <span class="sp" />
          <Popup
            align="right"
            button={(isOpen, toggle) => (
              <button class={`chipb ${isOpen ? "on" : ""}`} onClick={toggle}>
                <Icon name={icon.name} class={icon.class} />
                {chosen?.name ?? t("仅 shell")}
                <Icon name="down" class="cv" />
              </button>
            )}
          >
            {(close) => (
              <>
                <h4>{t("程序")}</h4>
                {presets.map((one) => {
                  const mark = toolIcon(one.tool);
                  return (
                    <Item
                      key={one.id}
                      icon={mark.name}
                      text={one.name}
                      on={one.id === preset}
                      onClick={() => {
                        setPreset(one.id);
                        close();
                      }}
                    />
                  );
                })}
                <div class="psep" />
                <Item
                  icon="prompt"
                  text={t("仅 shell")}
                  on={!preset}
                  onClick={() => {
                    setPreset("");
                    setChat(false);
                    close();
                  }}
                />
              </>
            )}
          </Popup>
          <ModelPicker models={models} pick={pick} chat={asChat} onPick={setPick} />
          <button class="send on" title={t("开始（Enter）")} disabled={busy} onClick={() => void start()}>
            {busy ? <i class="spin sm" /> : <Icon name="up" />}
          </button>
        </div>
      </div>
      {/* 卡片下面：在哪个仓库或目录（同电脑版 `render_where`）：仓库写分支，目录写完整路径，都不选是临时会话 */}
      <div class="loc">
        <Popup
          align="left"
          class="repos"
          button={(isOpen, toggle) => (
            <button class={`where ${isOpen ? "on" : ""}`} title={t("仓库或目录")} onClick={toggle}>
              {repo ? <Avatar name={repo.name} kind="repo" /> : dir ? <Icon name="folder" /> : <i class="tchip" />}
              {repo ? repo.name : dir ? (dir.split(/[\\/]/).filter(Boolean).pop() ?? dir) : t("临时会话")}
              <Icon name="down" class="cv" />
            </button>
          )}
        >
          {(close) => (
            <RepoMenu
              repos={form.repos}
              dir={dir}
              noneNote={t("主机临时目录")}
              other
              onPick={(path) => {
                setDir(path);
                close();
              }}
            />
          )}
        </Popup>
        {!repo && <span class="tail">{dir || t("主机临时目录")}</span>}
        {repo && statusOf(repo.path)?.branch && (
          <span class="tail">
            <Icon name="branch" />
            {statusOf(repo.path)?.branch}
          </span>
        )}
      </div>
    </div>
  );
}

/** 选仓库的菜单。`noneNote`：「不选仓库」后面的说明；`other`：能填仓库以外的目录。 */
export function RepoMenu(props: {
  repos: RepoView[];
  dir: string;
  noneNote: string;
  other?: boolean;
  onPick: (dir: string) => void;
}) {
  const [query, setQuery] = useState("");
  const wanted = query.trim().toLowerCase();
  const repos = props.repos.filter(
    (one) => !wanted || one.name.toLowerCase().includes(wanted) || one.path.toLowerCase().includes(wanted),
  );
  const other = async () => {
    const path = await input({
      title: t("在非仓库目录中新建会话"),
      label: t("主机上的目录，例如 /data/project"),
      value: "",
      action: t("确定"),
    });
    if (path) props.onPick(path);
  };
  return (
    <>
      {props.repos.length > 8 && (
        <input
          class="field srch"
          placeholder={t("按仓库名称或路径查找")}
          value={query}
          ref={autofocus}
          onInput={(event) => setQuery(event.currentTarget.value)}
        />
      )}
      <div class="mlist">
        {!wanted && (
          <Item icon="folder" text={t("不选仓库")} note={props.noneNote} on={!props.dir} onClick={() => props.onPick("")} />
        )}
        {repos.map((one) => (
          <button key={one.path} class="mi" title={one.path} onClick={() => props.onPick(one.path)}>
            <Avatar name={one.name} kind="repo" />
            <span class="mt">{one.name}</span>
            <span class="r">{one.workspace}</span>
            {one.path === props.dir && <Icon name="check" class="tick" />}
          </button>
        ))}
        {wanted && repos.length === 0 && <div class="none">{t("没有匹配的仓库")}</div>}
      </div>
      {props.other && (
        <>
          <div class="psep" />
          <Item icon="plus" text={t("其他目录…")} onClick={() => void other()} />
        </>
      )}
    </>
  );
}

export function ModelPicker(props: { models: Models; pick: Pick; chat: boolean; onPick: (pick: Pick) => void }) {
  const { models, pick } = props;
  const [query, setQuery] = useState("");
  if (models.state === "none") return null;
  if (models.state === "loading") {
    return (
      <span class="mdl ld">
        <i class="spin sm" />
        {t("正在读取模型列表…")}
      </span>
    );
  }
  if (models.state === "failed") {
    return (
      <span class="mdl ld" title={tf("模型列表读取失败：{err}", { err: models.why })}>
        <Icon name="warn" />
        {t("默认模型")}
      </span>
    );
  }
  const { choices } = models;
  const model = choices.models.find((one) => one.id === pick.model) ?? null;
  const efforts = model ? model.efforts : choices.efforts;
  const mode = choices.modes.find((one) => one.id === (pick.mode || choices.mode)) ?? null;
  const wanted = query.trim().toLowerCase();
  const list = choices.models.filter(
    (one) => !wanted || one.name.toLowerCase().includes(wanted) || one.id.toLowerCase().includes(wanted),
  );
  const label = [pick.effort && efforts.includes(pick.effort) ? effort_name(pick.effort) : "", mode?.name ?? ""]
    .filter(Boolean)
    .join(" · ");
  return (
    <Popup
      class="models"
      button={(isOpen, toggle) => (
        <button class={`mdl ${isOpen ? "on" : ""}`} onClick={toggle}>
          {model?.name ?? (pick.model || t("默认模型"))}
          {label && <span>{label}</span>}
          <Icon name="down" class="cv" />
        </button>
      )}
    >
      {() => (
        <>
          {choices.models.length > 8 && (
            <input
              class="field srch"
              placeholder={t("搜索模型")}
              value={query}
              ref={autofocus}
              onInput={(event) => setQuery(event.currentTarget.value)}
            />
          )}
          <h4>{t("模型")}</h4>
          <div class="mlist">
            {!wanted && (
              <Item text={t("默认模型")} on={!pick.model} onClick={() => props.onPick({ ...pick, model: "", effort: "" })} />
            )}
            {list.map((one) => (
              <Item
                key={one.id}
                text={one.name}
                note={one.detail}
                on={one.id === pick.model}
                onClick={() =>
                  props.onPick({ ...pick, model: one.id, effort: one.efforts.includes(pick.effort) ? pick.effort : "" })
                }
              />
            ))}
            {wanted && list.length === 0 && <div class="none">{t("没有匹配的模型")}</div>}
          </div>
          {efforts.length > 0 && (
            <>
              <h4>{t("思考深度")}</h4>
              <div class="chips">
                {efforts.map((level) => (
                  <button
                    key={level}
                    class={level === pick.effort ? "on" : ""}
                    onClick={() => props.onPick({ ...pick, effort: level })}
                  >
                    {effort_name(level)}
                  </button>
                ))}
              </div>
            </>
          )}
          {props.chat && choices.modes.length > 0 && (
            <>
              <h4>{t("模式")}</h4>
              {choices.modes.map((one) => (
                <button key={one.id} class="mi two" onClick={() => props.onPick({ ...pick, mode: one.id })}>
                  <span class="mt">
                    <b>{one.name}</b>
                    <small>{one.about}</small>
                  </span>
                  {one.id === (pick.mode || choices.mode) && <Icon name="check" class="tick" />}
                </button>
              ))}
            </>
          )}
        </>
      )}
    </Popup>
  );
}
