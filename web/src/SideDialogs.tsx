// 对话页、右侧栏点开的几个弹窗（同电脑版）：指令、程序自己的记忆、项目记忆、一个 MCP 服务、恢复会话。从哪个会话点开的就管哪个会话
// 的；会话休眠、断线重连时留着，正编辑的不丢。
import { useEffect, useRef, useState } from "preact/hooks";
import type { MemoryPage, MemoryRow, RuleRow, ServerRow } from "./chat-types";
import { Markdown } from "./ChatRows";
import { abouts, askAbout, homely, minds, sideDialog, useTextFile, type TextFile } from "./chatSide";
import { mem_tidy_label, memory_page } from "./core/fr_web";
import { fullPath } from "./filesState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { MoreButton } from "./lay";
import { bookHas, bookMain, bookPlace, bookView, memoryUrl, moreItems, Pane, putToUse, tidyBook, useBook } from "./ManageMemory";
import { openPath } from "./openPath";
import { PastDialog } from "./PastDialog";
import { call, can, go, link, narrow, route } from "./state";
import { Cancel, confirm, Dialog, fail, reason } from "./ui";
import "./sideDialogs.css";

export function SideDialogs() {
  const now = sideDialog.value;
  const close = () => (sideDialog.value = null);
  const here = route.value.page === "session";
  // 离开会话页时收掉
  useEffect(() => void (here || close()), [here]);
  switch (now?.kind) {
    case "rules":
      return <RulesDialog id={now.id} onClose={close} />;
    case "memory":
      return <MemoryDialog id={now.id} onClose={close} />;
    case "mind":
      return <MindDialog key={now.note} {...now} onClose={close} />;
    case "server":
      return <ServerDialog id={now.id} name={now.name} onClose={close} />;
    case "past":
      return <PastDialog session={now.id} program={now.program} cwd={now.cwd} query={now.query} onClose={close} />;
    default:
      return null;
  }
}

/** 没存的先问一句；没改过的直接过。 */
const letGo = (file: TextFile): Promise<boolean> =>
  file.dirty ? confirm({ title: t("放弃修改？"), body: t("未保存的修改将丢失。"), action: t("放弃修改"), danger: true }) : Promise.resolve(true);

/** 编辑框上面的一行：别的程序改了、删了正编辑着的文件；只读的写原因。 */
function Notes(props: { file: TextFile; onForce: () => void }) {
  const { file } = props;
  if (!file.conflict) return file.readonly ? <p class="sdn">{file.readonly}</p> : null;
  const gone = file.conflict === "gone";
  return (
    <div class="fban">
      <Icon name="warn" />
      <span class="why">{gone ? t("磁盘文件已删除，仍有未保存的修改。") : t("其他程序已修改磁盘文件，与未保存的修改冲突。")}</span>
      <button class="btn sm" disabled={gone} onClick={file.reload}>
        {t("重新载入")}
      </button>
      <button class="btn sm" onClick={props.onForce}>
        {t("覆盖保存")}
      </button>
    </div>
  );
}

/** 编辑框；还在读、读不出时写一句。`onSave`：按了 Ctrl+S。 */
function Editing(props: { file: TextFile; onSave: () => void }) {
  const { file } = props;
  if (file.state !== "ready") {
    return (
      <div class="sde none">
        {file.state === "loading" ? <i class="spin" /> : <span>{file.error}</span>}
      </div>
    );
  }
  return (
    <textarea
      class="sde"
      value={file.text}
      readOnly={!!file.readonly}
      spellcheck={false}
      placeholder={file.exists ? "" : t("尚未创建，保存后新建")}
      onInput={(event) => file.set(event.currentTarget.value)}
      onKeyDown={(event) => {
        if (!(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== "s") return;
        event.preventDefault();
        props.onSave();
      }}
    />
  );
}

function SaveButton(props: { file: TextFile; onSave: () => void }) {
  const { file } = props;
  return (
    <button class="btn pri" disabled={!file.dirty || file.saving || !!file.readonly} title={file.readonly || undefined} onClick={props.onSave}>
      {file.saving && <i class="spin sm" />}
      {t("保存")}
    </button>
  );
}

// ---------- 指令 ----------

function RulesDialog(props: { id: string; onClose: () => void }) {
  const { id, onClose } = props;
  // 各份在哪照打开时的：编辑着的时候不换
  const [rules] = useState<RuleRow[]>(abouts.value[id]?.rules ?? []);
  // 先看已经有的那一份
  const [at, setAt] = useState(() => Math.max(0, rules.findIndex((one) => one.exists)));
  const rule = rules[at];
  const file = useTextFile(rule?.dir ?? "", rule?.name ?? "");
  if (!rule) return null;
  const path = fullPath(rule.dir, rule.name);
  const pick = async (next: number) => {
    if (next !== at && (await letGo(file))) setAt(next);
  };
  const save = async (force = false) => {
    if (!file.dirty || !(await file.save(force))) return;
    void askAbout(id);
    onClose();
  };
  const show = async () => {
    if (!(await letGo(file))) return;
    onClose();
    void openPath(path, { dir: false }).catch((err) => fail(reason(err)));
  };
  return (
    <Dialog title={t("指令")} class="sdd rules" changed={file.dirty} onClose={onClose}>
      <span class="seg">
        {rules.map((one, nth) => (
          <button key={one.scope} class={nth === at ? "on" : ""} aria-pressed={nth === at} onClick={() => void pick(nth)}>
            {one.label}
          </button>
        ))}
      </span>
      <p class="sdn">
        <span>{rule.note}</span>
        <code title={path}>{homely(path)}</code>
      </p>
      <Notes file={file} onForce={() => void save(true)} />
      <Editing file={file} onSave={() => void save()} />
      <div class="dbtns">
        <button class="btn" disabled={!file.exists} onClick={() => void show()}>
          {t("在文件页中打开")}
        </button>
        <span class="sp" />
        <Cancel />
        <SaveButton file={file} onSave={() => void save()} />
      </div>
    </Dialog>
  );
}

// ---------- 项目记忆 ----------

/** 会话所在项目的记忆：和「设置 › 记忆」里的是同一个部件。`note`：先看哪一条，已经删掉的说一声，不看别的。 */
function MindDialog(props: { id: string; name: string; title: string; dir: string; project?: string; note?: string; onClose: () => void }) {
  const { onClose, note } = props;
  const at = props.project ? { key: props.project } : { dir: props.dir };
  const from = props.id ? { id: props.id, title: props.title } : undefined;
  const book = useBook(at);
  const adding = useRef<() => void>(() => undefined);
  const view = book.raw ? bookView(book.raw) : null;
  const off = link.value.phase !== "live";
  // 只在头一次读到时看有没有：开着的时候在这里删掉它，框不关
  const looked = useRef(!note);
  useEffect(() => {
    if (looked.current || !book.raw) return;
    looked.current = true;
    if (bookHas(book.raw, note!)) return;
    onClose();
    fail(t("没有这条记忆"));
  }, [book.raw]);
  const name = view?.project.name || props.name;
  const manage = () => {
    onClose();
    go(memoryUrl(bookPlace(book.raw).key));
  };
  return (
    <Dialog title={name ? tf("{name} 的记忆", { name }) : t("记忆")} class="sdd mind" onClose={onClose}>
      <Pane at={at} book={book} from={from} adding={adding} note={note} />
      <div class="dbtns">
        <button class="btn ghost mem-left" disabled={!view} onClick={manage}>
          {t("在管理页中打开")}
        </button>
        <MoreButton disabled={off || !view} items={() => moreItems(book.raw, onClose)} />
        {view?.edit && (
          <button class="btn" disabled={off || view.busy} onClick={() => tidyBook(book.raw, from)}>
            {mem_tidy_label()}
          </button>
        )}
        {view?.edit && (
          <button class="btn" disabled={off} onClick={() => adding.current()}>
            {t("新建…")}
          </button>
        )}
      </div>
    </Dialog>
  );
}

// ---------- 程序自己的记忆 ----------

/** 头上 `---` 之间的不画。 */
const body = (text: string) => text.replace(/^\uFEFF?---[ \t]*\r?\n(?:[\s\S]*?\r?\n)?---[ \t]*(?:\r?\n|$)/, "");

function MemoryDialog(props: { id: string; onClose: () => void }) {
  const { id, onClose } = props;
  const [page, setPage] = useState<MemoryPage | null>(null);
  const [error, setError] = useState("");
  /** 选着的文件；手机上空着是看列表 */
  const [picked, setPicked] = useState("");
  const [editing, setEditing] = useState(false);
  const load = async () => {
    try {
      const list = await call("chat.memory", { id });
      setPage(JSON.parse(memory_page(JSON.stringify(list))) as MemoryPage);
      setError("");
    } catch (err) {
      setError(reason(err));
    }
  };
  useEffect(() => void load(), [id]);
  const rows = page?.rows ?? [];
  const small = narrow.value;
  const row = rows.find((one) => one.file === picked) ?? (small ? undefined : rows[0]);
  const file = useTextFile(page?.dir ?? "", row?.file ?? "");
  const pick = async (next: string) => {
    if (next === row?.file || !(await letGo(file))) return;
    setPicked(next);
    setEditing(false);
  };
  const save = async (force = false) => {
    if (!file.dirty || !(await file.save(force))) return;
    // 名字、说明可能改了；排的先后变了，还看着它
    setPicked(row!.file);
    setEditing(false);
    void load();
  };
  const remove = async (one: MemoryRow) => {
    const ok = await confirm({ title: t("删除记忆？"), body: tf("将删除「{name}」，此操作无法撤销。", { name: one.name }), action: t("删除"), danger: true });
    if (!ok) return;
    try {
      await call("chat.memory.delete", { id, file: one.file });
      const at = rows.indexOf(one);
      setPicked(small ? "" : (rows[at + 1] ?? rows[at - 1])?.file ?? "");
      setEditing(false);
      void askAbout(id);
    } catch (err) {
      fail(tf("删除失败：{err}", { err: reason(err) }));
    }
    void load();
  };
  /** 正文里指着别的记忆的链接：换过去；别的相对地址打不开 */
  const link = (event: MouseEvent) => {
    const href = (event.target as Element).closest?.("a[href]")?.getAttribute("href") ?? "";
    if (!href || /^[a-z][a-z0-9+.-]*:/i.test(href)) return;
    event.preventDefault();
    let name = href.replace(/^\.\//, "").replace(/[#?].*$/, "");
    try {
      name = decodeURIComponent(name);
    } catch {
      // 写坏的转义照原样找
    }
    if (rows.some((one) => one.file === name)) void pick(name);
  };
  const list = (
    <div class="sdl">
      {rows.map((one) => (
        <button key={one.file} class={`sdr ${one === row ? "on" : ""}`} aria-current={one === row} onClick={() => void pick(one.file)}>
          <span>
            <b title={one.name}>{one.name}</b>
            {one.kind && <i>{one.kind}</i>}
          </span>
          {one.about && <small title={one.about}>{one.about}</small>}
        </button>
      ))}
    </div>
  );
  // 此项目没用 Kuai 的记忆：能改用它的
  const mind = can("memory") ? minds.value[id] : undefined;
  const offer = mind && !bookPlace(mind).on && (
    <p class="sdn">
      <span>{t("以下仅此程序使用。开启后，此项目中的各程序共用一份记忆。")}</span>
      <button class="btn sm" disabled={file.dirty} onClick={() => (onClose(), void putToUse(mind))}>
        {bookMain(mind) ? t("使用") : t("开启…")}
      </button>
    </p>
  );
  const shown = row && (
    <div class="sdv">
      <div class="sdvh">
        {small && (
          <button class="ib" title={t("返回")} onClick={() => void letGo(file).then((ok) => ok && (setPicked(""), setEditing(false)))}>
            <Icon name="left" />
          </button>
        )}
        <h4 title={row.name}>{row.name}</h4>
        {editing ? (
          <>
            <button class="btn" disabled={file.saving} onClick={() => void letGo(file).then((ok) => ok && (file.revert(), setEditing(false)))}>
              {t("取消")}
            </button>
            <SaveButton file={file} onSave={() => void save()} />
          </>
        ) : (
          <>
            <button class="btn" disabled={file.state !== "ready"} onClick={() => setEditing(true)}>
              {t("编辑")}
            </button>
            {!row.index && (
              <button class="btn" onClick={() => void remove(row)}>
                {t("删除")}
              </button>
            )}
          </>
        )}
      </div>
      <code class="sdp" title={fullPath(page!.dir, row.file)}>
        {homely(fullPath(page!.dir, row.file))}
      </code>
      <Notes file={file} onForce={() => void save(true)} />
      {editing || file.state !== "ready" ? (
        <Editing file={file} onSave={() => void save()} />
      ) : (
        <div class="sdb" onClick={link}>
          <Markdown text={body(file.text)} class="sm" />
        </div>
      )}
    </div>
  );
  return (
    <Dialog title={t("记忆")} class="sdd memory" changed={file.dirty} onClose={onClose}>
      {offer}
      {error ? (
        <div class="none">{tf("读取失败：{err}", { err: error })}</div>
      ) : !page ? (
        <div class="none">
          <i class="spin" />
        </div>
      ) : rows.length === 0 ? (
        <div class="none">{t("暂无记忆")}</div>
      ) : (
        <div class="sdm">
          {!(small && row) && list}
          {shown}
        </div>
      )}
    </Dialog>
  );
}

// ---------- MCP 服务 ----------

function ServerDialog(props: { id: string; name: string; onClose: () => void }) {
  const { id, name, onClose } = props;
  const [first] = useState<ServerRow | undefined>(abouts.value[id]?.servers.find((one) => one.name === name));
  const server = abouts.value[id]?.servers.find((one) => one.name === name) ?? first;
  const [busy, setBusy] = useState(false);
  if (!server) return null;
  const again = async () => {
    setBusy(true);
    try {
      await call("chat.mcp.reconnect", { id, name });
      await askAbout(id);
    } catch (err) {
      fail(tf("重新连接失败：{err}", { err: reason(err) }));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog title={server.name} class="sdd server" onClose={onClose}>
      {(server.state || server.again) && (
        <div class="sds">
          {server.state && <i class={`sd ${server.connected ? "ok" : "off"}`} />}
          <span class={server.warn ? "warn" : ""}>{server.connected ? tf("已连接 · {state}", { state: server.state }) : server.state}</span>
          {server.again && (
            <button class="btn sm" disabled={busy} onClick={() => void again()}>
              {busy && <i class="spin sm" />}
              {t("重新连接")}
            </button>
          )}
        </div>
      )}
      <div class="sdf">
        <span>{t("来源|字段")}</span>
        <span>{server.from}</span>
      </div>
    </Dialog>
  );
}
