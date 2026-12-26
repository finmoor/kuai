// 对话里的一行行：话、过程、回答、改动、出错。排成什么样由核心定（ChatRow），这里只管画。
import { Fragment } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import type { ChatRow, DiffLine, FileView, ImageRef, LineView, StepDetail, StepIcon, StepView } from "./chat-types";
import { fetchImage } from "./attach";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { markdown } from "./md";
import { generation } from "./state";
import { clock, copyText, menu, type MenuEntry } from "./ui";

const STEP_ICON: Record<StepIcon, string> = {
  file_text: "file",
  search: "search",
  folder_search: "folderSearch",
  globe: "globe",
  wrench: "wrench",
  file_plus: "filePlus",
  file_minus: "fileMinus",
  arrow_right_left: "swap",
  pencil: "pen",
  terminal: "prompt",
  list_todo: "list",
  brain: "brain",
  bot: "bot",
  plug: "plug",
  shield_alert: "shield",
  circle: "circle",
};

/** 对一行能做的事。 */
export interface RowActions {
  /** 取附图时带上：哪个对话（`{ id }`、外部的是 `{ ref }`） */
  of: object;
  /** 记着哪些行点开了（重画时不丢） */
  open: Set<string>;
  toggle(key: string): void;
  /** 看大图：这几张里从第几张看起 */
  zoom: (images: ImageRef[], at: number) => void;
  /** 对着一条回复的插件命令，一条都没有的不给 */
  more?: (item: string) => MenuEntry[];
}

/** `item`：是对话里的哪一条（右键认它）。 */
export function Markdown(props: { text: string; class?: string; item?: string }) {
  return <div class={`md ${props.class ?? ""}`} data-item={props.item} dangerouslySetInnerHTML={{ __html: markdown(props.text) }} />;
}

function Counts(props: { added: number; removed: number }) {
  return (
    <>
      {props.added > 0 && <span class="plus">+{props.added}</span>}
      {props.removed > 0 && <span class="minus">−{props.removed}</span>}
    </>
  );
}

function Line(props: { line: LineView; open?: boolean; onClick?: () => void }) {
  const { line } = props;
  const body = (
    <>
      {line.busy ? <i class="spin sm" /> : <Icon name={STEP_ICON[line.icon]} />}
      {line.verb && <span class="vb">{line.verb}</span>}
      <span class={`tg ${line.mono ? "mono" : ""} ${line.path ? "path" : ""}`} title={line.target}>
        {line.path ? <bdi>{line.target}</bdi> : line.target}
      </span>
      <Counts added={line.added} removed={line.removed} />
      {line.note && <span class="nt">{line.note}</span>}
      {line.chip && <span class="chip">{line.chip}</span>}
      {props.onClick && <Icon name={props.open ? "down" : "right"} class="cv" />}
    </>
  );
  const waiting = line.waiting ? "wt" : "";
  return props.onClick ? (
    <button class={`ln ${waiting}`} aria-expanded={props.open} onClick={props.onClick}>
      {body}
    </button>
  ) : (
    <div class={`ln ${waiting}`}>{body}</div>
  );
}

/** 改文件的对比（同电脑版 `diff_view`）：每行前面旧、新文件里的行号和加减号，加的、删的铺底色。 */
export function Diff(props: { lines: DiffLine[]; more: number }) {
  return (
    <div class="dbox">
      {props.lines.map((line, index) => {
        if (line.kind === "gap") return null;
        if (line.kind === "hunk") {
          return (
            <div key={index} class="dl hk">
              {line.text}
            </div>
          );
        }
        const mark = line.kind === "add" ? "ad" : line.kind === "remove" ? "rm" : "";
        const sign = line.kind === "add" ? "+" : line.kind === "remove" ? "-" : "";
        return (
          <div key={index} class={`dl ${mark}`}>
            <span class="ln2">{line.old > 0 ? line.old : ""}</span>
            <span class="ln2">{line.new > 0 ? line.new : ""}</span>
            <span class="sg">{sign}</span>
            <span class="tx">{line.text}</span>
          </div>
        );
      })}
      {props.more > 0 && <div class="dmr">{tf("{n} 行未显示", { n: props.more })}</div>}
    </div>
  );
}

/** 一个文件：一行，点开是对比。 */
export function FileRow(props: { file: FileView; id: string; actions: Pick<RowActions, "open" | "toggle"> }) {
  const { file, id, actions } = props;
  const open = actions.open.has(id);
  const can = file.lines.length > 0;
  return (
    <>
      <button class="fr" disabled={!can} aria-expanded={open} onClick={() => actions.toggle(id)}>
        <Icon name={can ? (open ? "down" : "right") : "circle"} class="cv" />
        <Icon name={STEP_ICON[file.icon]} />
        <span class="p mono" title={file.path}>
          {file.path}
        </span>
        <span class="sp" />
        <Counts added={file.added} removed={file.removed} />
      </button>
      {open && can && <Diff lines={file.lines} more={file.more} />}
    </>
  );
}

function Detail(props: { detail: StepDetail; id: string; actions: RowActions }) {
  const { detail } = props;
  switch (detail.kind) {
    case "output":
      return (
        <div class="dt box">
          {detail.command && <pre class="cmd">{detail.command}</pre>}
          {detail.output && (
            <pre class="out">
              {detail.note && <span class="nt">{detail.note}</span>}
              {detail.output}
            </pre>
          )}
          {!detail.output && detail.note && <div class="nt">{detail.note}</div>}
          {detail.images.length > 0 && (
            <div class="pics">
              {detail.images.map((image, at) => (
                <Picture key={image.id} of={props.actions.of} image={image} onZoom={() => props.actions.zoom(detail.images, at)} />
              ))}
            </div>
          )}
        </div>
      );
    case "text":
      return <div class="dt think">{detail.text}</div>;
    case "markdown":
      return (
        <div class="dt">
          <Markdown text={detail.md} class="sm" />
        </div>
      );
    case "diff":
      return (
        <div class="dt box files">
          {detail.files.map((file, index) => (
            <FileRow key={file.path} file={file} id={`${props.id}#${index}`} actions={props.actions} />
          ))}
        </div>
      );
    case "agent":
      return (
        <div class="dt sub">
          {detail.note && <div class="nt">{detail.note}</div>}
          {detail.lines.map((line, index) => (
            <Line key={index} line={line} />
          ))}
          {detail.md && <Markdown text={detail.md} class="sm" />}
        </div>
      );
    case "lines":
      return (
        <div class="dt">
          {detail.lines.map((line, index) => (
            <Line key={index} line={line} />
          ))}
        </div>
      );
    case "todos":
      return (
        <div class="dt todos">
          {detail.todos.map((todo, index) => (
            <div key={index} class={`todo ${todo.state}`}>
              <i>{todo.state === "done" && <Icon name="check" />}</i>
              {todo.text}
            </div>
          ))}
        </div>
      );
  }
}

function Step(props: { step: StepView; actions: RowActions }) {
  const { step, actions } = props;
  switch (step.kind) {
    case "say":
      return <Markdown text={step.md} class="say" item={step.key} />;
    case "note":
      return <div class={`note ${step.error ? "err" : step.warn ? "warn" : ""}`}>{step.text}</div>;
    case "line": {
      const open = actions.open.has(step.key);
      return (
        <>
          <Line line={step.line} open={open} onClick={step.detail ? () => actions.toggle(step.key) : undefined} />
          {open && step.detail && <Detail detail={step.detail} id={step.key} actions={actions} />}
        </>
      );
    }
  }
}

/** 话里附的一张图：取来以后显示缩略图，点开看大图。 */
function Picture(props: { of: object; image: ImageRef; onZoom: () => void }) {
  const [url, setUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [size, setSize] = useState("");
  const made = useRef<string | null>(null);
  const which = JSON.stringify([props.of, props.image.id]);
  useEffect(
    () => () => {
      if (made.current) URL.revokeObjectURL(made.current);
      made.current = null;
      setUrl(null);
    },
    [which],
  );
  useEffect(() => {
    // 重连以后：没读到的再读，读到了的不动
    if (made.current) return;
    let gone = false;
    setFailed(false);
    void fetchImage(props.of, props.image.id)
      .then((url) => {
        if (gone) return URL.revokeObjectURL(url);
        made.current = url;
        setUrl(url);
      })
      .catch(() => !gone && setFailed(true));
    return () => {
      gone = true;
    };
  }, [which, generation.value]);
  if (!url || failed) {
    return <span class="pic ld">{failed ? t("图片无法显示") : <i class="spin sm" />}</span>;
  }
  return (
    <button class="pic" title={size} onClick={props.onZoom}>
      <img
        src={url}
        alt={props.image.name}
        onLoad={(event) => setSize(`${event.currentTarget.naturalWidth} × ${event.currentTarget.naturalHeight}`)}
        onError={() => setFailed(true)}
      />
    </button>
  );
}

export function Row(props: { row: ChatRow; actions: RowActions }) {
  const { row, actions } = props;
  switch (row.kind) {
    case "user":
      return (
        <div class="urow">
          {row.images.length > 0 && (
            <div class="pics">
              {row.images.map((image, at) => (
                <Picture key={image.id} of={actions.of} image={image} onZoom={() => actions.zoom(row.images, at)} />
              ))}
            </div>
          )}
          {row.text && (
            <div class="u" data-item={row.key}>
              {row.text}
            </div>
          )}
          {row.undelivered && <div class="undel">{t("未送达")}</div>}
        </div>
      );
    case "fold": {
      const open = actions.open.has(row.key);
      const can = row.steps.length > 0;
      return (
        <>
          <button
            class={`fold ${row.failed ? "bad" : ""}`}
            disabled={!can}
            aria-expanded={open}
            onClick={() => actions.toggle(row.key)}
          >
            {row.label}
            {can && <Icon name={open ? "down" : "right"} />}
          </button>
          {open && (
            <div class="steps">
              {row.steps.map((step) => (
                <Step key={step.key} step={step} actions={actions} />
              ))}
            </div>
          )}
        </>
      );
    }
    case "step":
      return (
        <div class="steps live">
          <Step step={row.step} actions={actions} />
        </div>
      );
    case "run": {
      const open = actions.open.has(row.key);
      return (
        <div class="steps live">
          <Line line={row.line} open={open} onClick={() => actions.toggle(row.key)} />
          {open && (
            <div class="steps in">
              {row.steps.map((step) => (
                <Step key={step.key} step={step} actions={actions} />
              ))}
            </div>
          )}
        </div>
      );
    }
    case "shots":
      return (
        <div class={`pics shots ${row.images.length === 1 ? "one" : ""}`}>
          {row.hidden > 0 && (
            <button class="pic more" onClick={() => actions.zoom(row.images, row.hidden - 1)}>
              +{row.hidden}
            </button>
          )}
          {row.images.slice(row.hidden).map((image, at) => (
            <Picture key={image.id} of={actions.of} image={image} onZoom={() => actions.zoom(row.images, row.hidden + at)} />
          ))}
        </div>
      );
    case "answer":
      return <Markdown text={row.md} class="a" item={row.key} />;
    case "plan": {
      const shut = actions.open.has(`${row.key}:shut`);
      return (
        <div class="plan" data-item={row.key}>
          <div class="phd">
            <Line
              line={{ icon: "list_todo", busy: false, waiting: false, verb: t("计划"), target: "", mono: false, path: false, added: 0, removed: 0, note: "", chip: null }}
              open={!shut}
              onClick={() => actions.toggle(`${row.key}:shut`)}
            />
          </div>
          {!shut && row.md.trim() && <Markdown text={row.md} class="pb" />}
        </div>
      );
    }
    case "copy":
      return <CopyButton text={row.text} more={actions.more && (() => actions.more!(row.item))} />;
    case "changes": {
      const added = row.files.reduce((sum, file) => sum + file.added, 0);
      const removed = row.files.reduce((sum, file) => sum + file.removed, 0);
      const open = actions.open.has(row.key);
      const single = row.files.length === 1;
      return (
        <div class="chg">
          <button class="chh" aria-expanded={open} onClick={() => actions.toggle(row.key)}>
            <span>{tf("{n} 个文件", { n: row.files.length })}</span>
            <Counts added={added} removed={removed} />
            <span class="sp" />
            <span class="chv">
              <Icon name="fileDiff" />
              {open ? t("收起改动") : t("查看改动")}
            </span>
          </button>
          {open &&
            row.files.map((file, index) => {
              const id = `${row.key}#${index}`;
              const shown = single || actions.open.has(id);
              return (
                <Fragment key={file.path}>
                  <button class={`chf ${single ? "one" : ""}`} disabled={single} onClick={() => actions.toggle(id)}>
                    <Icon name={STEP_ICON[file.icon]} />
                    <span class="p mono" title={file.path}>
                      <bdi>{file.path}</bdi>
                    </span>
                    <Counts added={file.added} removed={file.removed} />
                    {!single && <Icon name={shown ? "down" : "right"} class="cv" />}
                  </button>
                  {shown && file.lines.length > 0 && (
                    <div class="chd">
                      <Diff lines={file.lines} more={file.more} />
                    </div>
                  )}
                </Fragment>
              );
            })}
        </div>
      );
    }
    case "notice":
      return (
        <div class={`nrow ${row.warn ? "warn" : ""}`}>
          {row.warn && <Icon name="triangleAlert" />}
          <span class="nt2">{row.text}</span>
        </div>
      );
    case "error":
      return (
        <div class="nrow err">
          <Icon name="alert" />
          <div class="nb">
            {row.title ? <div>{row.title}</div> : <div>{row.text}</div>}
            {row.title && <div class="nd">{row.text}</div>}
          </div>
        </div>
      );
    case "limit":
      return (
        <div class="nrow lim">
          <Icon name="clock" />
          <span class="nt2">{row.resets != null ? tf("{head} · {time} 重置", { head: row.head, time: clock(row.resets) }) : row.head}</span>
        </div>
      );
    case "queued":
      return row.first ? (
        <div class="urow">
          <div class="u">{row.text}</div>
        </div>
      ) : (
        <div class="urow">
          <div class="u qd">{row.text}</div>
          <div class="qtag">{t("排队中")}</div>
        </div>
      );
    case "pending":
      return (
        <div class="urow pend">
          <div class="u">{row.text}</div>
        </div>
      );
  }
}

/** 回答下面：复制，有插件的命令时再加一个「⋯」。 */
function CopyButton(props: { text: string; more?: () => MenuEntry[] }) {
  const [done, setDone] = useState(false);
  const { more } = props;
  return (
    <div class="cpr">
      <button
        class="cpb"
        title={done ? t("已复制") : t("复制")}
        onClick={() => {
          void copyText(props.text).then((ok) => {
            if (!ok) return;
            setDone(true);
            window.setTimeout(() => setDone(false), 1500);
          });
        }}
      >
        <Icon name={done ? "check" : "copy"} />
      </button>
      {more && (
        <button class="cpb" title={t("更多")} aria-haspopup="menu" onClick={(event) => menu(event.currentTarget, more(), { end: true })}>
          <Icon name="more" />
        </button>
      )}
    </div>
  );
}
