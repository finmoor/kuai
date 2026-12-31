// 插件给的内容画成 Kuai 的样子（同电脑版）：页面、会话详情里的面板共用。画什么由核心算好（pluginOpen.ts 的
// `ViewBlock`），这里只管样子；面板窄，样式里另收紧。
import { useEffect, useRef, useState } from "preact/hooks";
import { Zoom } from "./attach";
import type { FileView } from "./chat-types";
import { Diff, Markdown } from "./ChatRows";
import { readAll } from "./filesState";
import { openUrl } from "./hostUrl";
import { t, tf } from "./i18n";
import { Icon } from "./icons";
import { openPath } from "./openPath";
import { paint, type Token } from "./paint";
import { PluginForm, typedOf, type Typed } from "./PluginForm";
import { PLUGIN_ICONS } from "./pluginIcons";
import type { OpenView, ViewBlock, ViewButton, ViewGoes, ViewItem, ViewShape } from "./pluginOpen";
import { failedWork, openSession, Progress, settle } from "./pluginWork";
import { generation } from "./state";
import { confirm, copyText, fail, reason } from "./ui";
import "./pluginView.css";

/** 插件的内容里能用的图标（清单见 `fr_core::view::ICONS`）。 */
export function ViewIcon(props: { name: string; class?: string }) {
  return <svg viewBox="0 0 24 24" class={props.class} aria-hidden="true" dangerouslySetInnerHTML={{ __html: PLUGIN_ICONS[props.name] ?? "" }} />;
}

export function StatusDot(props: { status: ViewItem["status"]; title?: string }) {
  if (!props.status) return null;
  if (props.status === "busy") return <i class="spin sm" title={props.title} />;
  const look = { ok: "", warn: "warn", error: "bad" }[props.status];
  return <i class={`sd ${look}`} title={props.title} />;
}

/** 正在执行的：按钮的编号，表格里的加上行的编号。 */
const slot = (action: string, item: string) => `${action}\n${item}`;

/** 页面、面板里的按钮和表单怎么办：先问的先问，执行中不能再点，做完照插件回的办。 */
export function useActions(view: OpenView) {
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const running = async (key: string, work: () => Promise<void>) => {
    setBusy((old) => new Set(old).add(key));
    try {
      await work();
    } finally {
      setBusy((old) => new Set([...old].filter((one) => one !== key)));
    }
  };
  const press = async (button: ViewButton, item = "") => {
    const ask = button.confirm;
    if (ask && !(await confirm({ title: ask.title, body: ask.text, action: ask.button, danger: button.style === "danger" }))) return;
    await running(slot(button.id, item), async () => {
      try {
        const done = await view.act(button.text, button.id, item ? { item } : {});
        if (done) await settle(done, button.text);
      } catch (err) {
        failedWork(button.text, err);
      }
    });
  };
  /** 交一张表单：收下了回 null，不收的回各格的原因。 */
  const submit = async (form: Extract<ViewShape, { kind: "form" }>, typed: Typed): Promise<Record<string, string> | null> => {
    const values = view.collect(form.id, typed);
    let errors: Record<string, string> | null = {};
    await running(slot(form.id, ""), async () => {
      const done = await view.act(form.submit, form.id, { values });
      if (!done) return;
      errors = done.errors && Object.keys(done.errors).length > 0 ? done.errors : null;
      await settle(done, form.submit);
    });
    return errors;
  };
  return { ready: view.ready, busy, press, submit };
}

type Actions = ReturnType<typeof useActions>;

export function ViewButtonOne(props: { button: ViewButton; item?: string; on: Actions; class?: string }) {
  const { button, on, item = "" } = props;
  const busy = on.busy.has(slot(button.id, item));
  const look = { "": "", primary: "pri", danger: "dgr" }[button.style];
  return (
    <button class={`btn ${look} ${props.class ?? ""}`} disabled={!on.ready || busy} aria-busy={busy} onClick={() => void on.press(button, item)}>
      {busy && <i class="spin sm" />}
      {button.text}
    </button>
  );
}

export function goTo(goes: ViewGoes): void {
  if (goes.to === "url") openUrl(goes.url);
  else if (goes.to === "session") openSession(goes.session);
  else openPath(goes.path, { dir: false }).catch((err) => fail(reason(err)));
}

function ListRow(props: { item: ViewItem }) {
  const { item } = props;
  const goes = item.goes;
  const body = (
    <>
      {item.icon ? <ViewIcon name={item.icon} /> : <StatusDot status={item.status} title={item.state} />}
      <span class="nm">{item.text}</span>
      {item.detail && <span class="dt">{item.detail}</span>}
      {item.icon && <StatusDot status={item.status} title={item.state} />}
      {goes && <Icon name={goes.to === "url" ? "ext" : "right"} class="go" />}
    </>
  );
  if (goes?.to === "url") {
    return (
      <a
        class="pv-li"
        href={goes.url}
        target="_blank"
        rel="noopener noreferrer"
        title={item.tip}
        onClick={(event) => (event.preventDefault(), openUrl(goes.url))}
      >
        {body}
      </a>
    );
  }
  if (goes) {
    return (
      <button class="pv-li" title={item.tip} onClick={() => goTo(goes)}>
        {body}
      </button>
    );
  }
  return (
    <div class="pv-li" title={item.tip}>
      {body}
    </div>
  );
}

function Code(props: { text: string; lang: string }) {
  const lines = props.text.replace(/\n$/, "").split("\n");
  const [tokens, setTokens] = useState<Token[][] | null>(null);
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    let left = false;
    if (props.lang) void paint(props.lang, lines).then((got) => !left && setTokens(got));
    else setTokens(null);
    return () => {
      left = true;
    };
  }, [props.text, props.lang]);
  const copy = async () => {
    if (!(await copyText(props.text))) return;
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1500);
  };
  return (
    <div class="pv-code">
      <pre>
        <code>
          {tokens?.length === lines.length
            ? tokens.map((line, index) => (
                <span key={index}>
                  {line.map(([text, kind], at) => (kind ? <span key={at} class={`k-${kind}`}>{text}</span> : text))}
                  {"\n"}
                </span>
              ))
            : props.text}
        </code>
      </pre>
      <button class="ib" title={copied ? t("已复制") : t("复制")} onClick={() => void copy()}>
        <Icon name={copied ? "check" : "copy"} />
      </button>
    </div>
  );
}

const IMAGE_TYPE: Record<string, string> = { svg: "image/svg+xml", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp", avif: "image/avif", bmp: "image/bmp", ico: "image/x-icon" };

/** 主机上的一张图：点开看大图。 */
function Picture(props: { path: string; alt: string }) {
  const [url, setUrl] = useState("");
  const [error, setError] = useState("");
  const [big, setBig] = useState(false);
  const made = useRef("");
  useEffect(
    () => () => {
      if (made.current) URL.revokeObjectURL(made.current);
      made.current = "";
      setUrl("");
    },
    [props.path],
  );
  useEffect(() => {
    // 重连以后：没读到的再读，读到了的不动
    if (made.current) return;
    let left = false;
    setError("");
    const cut = Math.max(props.path.lastIndexOf("/"), props.path.lastIndexOf("\\"));
    const [dir, name] = [props.path.slice(0, cut) || "/", props.path.slice(cut + 1)];
    readAll(/^[A-Za-z]:$/.test(dir) ? `${dir}\\` : dir, name, Number.MAX_SAFE_INTEGER).then(
      (bytes) => {
        if (left) return;
        const end = name.slice(name.lastIndexOf(".") + 1).toLowerCase();
        made.current = URL.createObjectURL(new Blob([bytes as Uint8Array<ArrayBuffer>], { type: IMAGE_TYPE[end] ?? "image/png" }));
        setUrl(made.current);
      },
      (err) => !left && setError(reason(err)),
    );
    return () => {
      left = true;
    };
  }, [props.path, generation.value]);
  return (
    <figure class="pv-img">
      {error ? (
        <div class="pv-none">{tf("读取失败：{err}", { err: error })}</div>
      ) : (
        url && (
          <button title={t("放大")} onClick={() => setBig(true)}>
            <img src={url} alt={props.alt} onError={() => setError(t("图片无法显示"))} />
          </button>
        )
      )}
      {props.alt && <figcaption>{props.alt}</figcaption>}
      {big && <Zoom url={url} onClose={() => setBig(false)} />}
    </figure>
  );
}

/** 一张表单：只有一格的，按钮接在右边。他改过的几格留着，内容更新了也不冲掉；交成了清空。 */
function FormBlock(props: { form: Extract<ViewShape, { kind: "form" }>; on: Actions; panel?: boolean }) {
  const { form, on } = props;
  const [touched, setTouched] = useState<Typed>({});
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [bad, setBad] = useState("");
  const shown = { ...typedOf(form.cells), ...touched };
  const busy = on.busy.has(slot(form.id, ""));
  const send = async () => {
    if (!on.ready || busy) return;
    setErrors({});
    const sent = shown;
    try {
      const refused = await on.submit(form, sent);
      if (refused) setErrors(refused);
      // 交着的时候又改过的留着
      else setTouched((now) => Object.fromEntries(Object.entries(now).filter(([id, value]) => value !== sent[id])));
      setBad("");
    } catch (err) {
      setBad(reason(err));
    }
  };
  // 各格的原因写在那一格下面；对不上哪一格的写在按钮旁边
  const known = new Set(form.cells.map((cell) => cell.id));
  const rest = Object.entries(errors).find(([id]) => !known.has(id))?.[1];
  return (
    <form
      class={`pv-form ${form.single && !props.panel ? "one" : ""}`}
      onSubmit={(event) => {
        event.preventDefault();
        void send();
      }}
    >
      <PluginForm
        cells={form.cells}
        typed={shown}
        errors={errors}
        stack={props.panel}
        refs
        onChange={(next) => {
          const changed = form.cells.filter((cell) => next[cell.id] !== shown[cell.id]).map((cell) => cell.id);
          setTouched({ ...touched, ...Object.fromEntries(changed.map((id) => [id, next[id]])) });
          setErrors(Object.fromEntries(Object.entries(errors).filter(([id]) => !changed.includes(id))));
          setBad("");
        }}
      />
      <div class="pv-send">
        <button type="submit" class="btn pri h30" disabled={!on.ready || busy} aria-busy={busy}>
          {busy && <i class="spin sm" />}
          {form.submit}
        </button>
        {(bad || rest) && <span class="pv-bad">{bad || rest}</span>}
      </div>
    </form>
  );
}

function Group(props: { block: Extract<ViewShape, { kind: "group" }>; on: Actions; panel?: boolean }) {
  const { block } = props;
  // 他自己收起、展开过的照他的
  const [own, setOwn] = useState<boolean | null>(null);
  const open = own ?? block.open;
  return (
    <section class="pv-group">
      <button aria-expanded={open} onClick={() => setOwn(!open)}>
        <Icon name={open ? "down" : "right"} />
        {block.title}
      </button>
      {open && (
        <div>
          <Blocks blocks={block.blocks} on={props.on} panel={props.panel} />
        </div>
      )}
    </section>
  );
}

function Table(props: { table: Extract<ViewShape, { kind: "table" }>; on: Actions }) {
  const { columns, rows, ops, none } = props.table;
  return (
    <div class="pv-table">
      <table>
        <thead>
          <tr>
            {columns.map((column, index) => (
              <th key={index} class={column.align}>
                {column.name}
              </th>
            ))}
            {ops && <th />}
          </tr>
        </thead>
        <tbody>
          {rows.map((row, index) => (
            <tr key={row.id || index}>
              {columns.map((column, at) => (
                <td key={at} class={column.align}>
                  <span title={row.cells[at]}>{row.cells[at]}</span>
                </td>
              ))}
              {ops && (
                <td class="ops">
                  {row.buttons.map((button) => (
                    <ViewButtonOne key={button.id} button={button} item={row.id} on={props.on} class={button.style ? "h24" : "h24 ghost"} />
                  ))}
                </td>
              )}
            </tr>
          ))}
          {none && (
            <tr>
              <td class="none" colSpan={columns.length || 1}>
                {none}
              </td>
            </tr>
          )}
        </tbody>
      </table>
    </div>
  );
}

/** 一个文件的改动。 */
export function DiffFile(props: { file: FileView }) {
  const { file } = props;
  return (
    <div class="pv-diff">
      <header>
        <Icon name="file" />
        <span title={file.path}>{file.path || t("改动")}</span>
        {file.added > 0 && <em class="plus">+{file.added}</em>}
        {file.removed > 0 && <em class="minus">−{file.removed}</em>}
      </header>
      {file.lines.length > 0 && <Diff lines={file.lines} more={file.more} />}
    </div>
  );
}

function Block(props: { block: ViewBlock; on: Actions; panel?: boolean }) {
  const { block, on, panel } = props;
  switch (block.kind) {
    case "text":
      return <Markdown text={block.text} class="sm" />;
    case "plain":
      return <p class="pv-plain">{block.text}</p>;
    case "code":
      return <Code text={block.text} lang={block.lang} />;
    case "diff":
      return (
        <>
          {block.files.map((file, index) => (
            <DiffFile key={`${file.path}:${index}`} file={file} />
          ))}
        </>
      );
    case "image":
      return <Picture path={block.path} alt={block.alt} />;
    case "table":
      return <Table table={block} on={on} />;
    case "pairs":
      return (
        <div class="pv-pairs">
          {block.pairs.map((pair, index) => (
            <div key={index}>
              <span title={pair.name}>{pair.name}</span>
              <b title={pair.value}>{pair.value}</b>
            </div>
          ))}
        </div>
      );
    case "items":
      return (
        <div class="pv-list">
          {block.items.map((item) => (
            <ListRow key={item.key} item={item} />
          ))}
          {block.none && <div class="pv-li none">{block.none}</div>}
        </div>
      );
    case "form":
      return <FormBlock form={block} on={on} panel={panel} />;
    case "buttons":
      return (
        <div class="pv-row">
          {block.buttons.map((button) => (
            <ViewButtonOne key={button.id} button={button} on={on} class="sm" />
          ))}
        </div>
      );
    case "progress":
      return <Progress progress={block.progress} />;
    case "group":
      return <Group block={block} on={on} panel={panel} />;
  }
}

/** `panel`：在会话详情里，窄。 */
export function Blocks(props: { blocks: ViewBlock[]; on: Actions; panel?: boolean }) {
  return (
    <>
      {props.blocks.map((block) => (
        <Block key={block.key} block={block} on={props.on} panel={props.panel} />
      ))}
    </>
  );
}

/** 左栏（树）：`pick` 是点了一项。 */
export function SideTree(props: { items: ViewItem[]; at: string; pick: (id: string) => void }) {
  // 收着的
  const [shut, setShut] = useState<ReadonlySet<string>>(new Set());
  const here = useRef<HTMLButtonElement>(null);
  useEffect(() => here.current?.scrollIntoView({ block: "nearest" }), [props.at]);
  const row = (item: ViewItem, depth: number): preact.ComponentChildren => {
    const closed = shut.has(item.key);
    const on = Boolean(item.id) && item.id === props.at;
    return (
      <div key={item.key} class="pv-node">
        {item.head && (
          <div class="gh2">
            <span class="ght">{item.head}</span>
          </div>
        )}
        <div class={`tr ${on ? "on" : ""}`} style={{ paddingLeft: `${10 + depth * 20}px` }}>
          <button
            class={`tfold ${item.children.length > 0 ? "" : "none"}`}
            tabIndex={item.children.length > 0 ? 0 : -1}
            aria-label={closed ? t("展开") : t("收起")}
            onClick={() => {
              const next = new Set(shut);
              if (!next.delete(item.key)) next.add(item.key);
              setShut(next);
            }}
          >
            {item.children.length > 0 && <Icon name={closed ? "right" : "down"} class="cv" />}
          </button>
          <button ref={on ? here : undefined} class="pv-it" aria-current={on} title={item.tip} disabled={!item.id} onClick={() => props.pick(item.id)}>
            {item.icon && <ViewIcon name={item.icon} />}
            <span class="nm">{item.text}</span>
            {item.detail && <span class="n">{item.detail}</span>}
            <StatusDot status={item.status} title={item.state} />
          </button>
        </div>
        {!closed && item.children.map((child) => row(child, depth + 1))}
      </div>
    );
  };
  return <>{props.items.map((item) => row(item, 0))}</>;
}
