// 对话里的一行行：话、过程、回答、改动、出错。排成什么样由核心定（ChatRow），这里只管画。
import { useEffect, useState } from "preact/hooks";
import type { ChatRow, DiffLine, FileView, ImageRef, LineView, StepDetail, StepIcon, StepView } from "./chat-types";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { markdown } from "./md";
import { connection } from "./state";
import { clock } from "./ui";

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
  retry(item: string): void;
  compact(): void;
  cancelResume(): void;
  unqueue(id: string): void;
  /** 会话的编号（取附图用）；只看的对话没有 */
  session: string | null;
  /** 记着哪些行点开了（重画时不丢） */
  open: Set<string>;
  toggle(key: string): void;
}

export function Markdown(props: { text: string; class?: string }) {
  return <div class={`md ${props.class ?? ""}`} dangerouslySetInnerHTML={{ __html: markdown(props.text) }} />;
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
      {line.busy ? <i class="spin sm" /> : <Icon name={STEP_ICON[line.icon]} class={line.waiting ? "wt" : ""} />}
      <span class="vb">{line.verb}</span>
      {line.target && (
        <span class={`tg ${line.mono ? "mono" : ""}`} title={line.target}>
          {line.target}
        </span>
      )}
      <Counts added={line.added} removed={line.removed} />
      {line.note && <span class="nt">{line.note}</span>}
      {line.chip && <span class="chip">{line.chip}</span>}
      {props.onClick && <Icon name={props.open ? "down" : "right"} class="cv" />}
    </>
  );
  return props.onClick ? (
    <button class="ln" aria-expanded={props.open} onClick={props.onClick}>
      {body}
    </button>
  ) : (
    <div class="ln">{body}</div>
  );
}

export function Diff(props: { lines: DiffLine[]; more: number }) {
  return (
    <div class="dbox">
      {props.lines.map((line, index) => {
        if (line.kind === "gap") return <div key={index} class="dl gp" />;
        const mark = line.kind === "add" ? "ad" : line.kind === "remove" ? "rm" : line.kind === "hunk" ? "hk" : "";
        const sign = line.kind === "add" ? "+" : line.kind === "remove" ? "−" : " ";
        return (
          <div key={index} class={`dl ${mark}`}>
            {line.kind !== "hunk" && <span class="ln2">{line.no > 0 ? line.no : ""}</span>}
            {line.kind !== "hunk" && <span class="sg">{sign}</span>}
            <span class="tx">{line.text}</span>
          </div>
        );
      })}
      {props.more > 0 && <div class="dl mr">{tf("{n} 行未显示", { n: props.more })}</div>}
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
        <div class="dt">
          {detail.command && <pre class="cmd">{detail.command}</pre>}
          {detail.output && <pre class="out">{detail.output}</pre>}
          {detail.note && <div class="nt">{detail.note}</div>}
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
        <div class="dt files">
          {detail.files.map((file, index) => (
            <FileRow key={file.path} file={file} id={`${props.id}#${index}`} actions={props.actions} />
          ))}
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
      return <Markdown text={step.md} class="say" />;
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
function Picture(props: { session: string; image: ImageRef; onZoom: (url: string) => void }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    let made: string | null = null;
    let gone = false;
    void connection()
      ?.fetch<{ mime: string }>("chat.image", { id: props.session, image: props.image.id })
      .then(({ result, payload }) => {
        if (gone) return;
        made = URL.createObjectURL(new Blob([payload as BlobPart], { type: result.mime }));
        setUrl(made);
      })
      .catch(() => undefined);
    return () => {
      gone = true;
      if (made) URL.revokeObjectURL(made);
    };
  }, [props.session, props.image.id]);
  if (!url) return <span class="pic ld" title={props.image.name} />;
  return (
    <button class="pic" title={props.image.name} onClick={() => props.onZoom(url)}>
      <img src={url} alt={props.image.name} />
    </button>
  );
}

export function Row(props: { row: ChatRow; actions: RowActions; onZoom: (url: string) => void }) {
  const { row, actions } = props;
  switch (row.kind) {
    case "user":
      return (
        <div class="u">
          {row.images.length > 0 && actions.session && (
            <div class="pics">
              {row.images.map((image) => (
                <Picture key={image.id} session={actions.session!} image={image} onZoom={props.onZoom} />
              ))}
            </div>
          )}
          {row.images.length > 0 && !actions.session && (
            <div class="nt">{tf("{n} 张图片", { n: row.images.length })}</div>
          )}
          {row.text}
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
            {can && <Icon name={open ? "down" : "right"} />}
            {row.label}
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
    case "answer":
      return <Markdown text={row.md} class="a" />;
    case "plan":
      return (
        <div class="plan">
          <div class="ph">
            <Icon name="list" />
            {t("计划")}
          </div>
          <Markdown text={row.md} />
        </div>
      );
    case "copy":
      return <CopyButton text={row.text} />;
    case "changes": {
      const added = row.files.reduce((sum, file) => sum + file.added, 0);
      const removed = row.files.reduce((sum, file) => sum + file.removed, 0);
      return (
        <div class="chg">
          <div class="r">
            <b>{tf("{n} 个文件", { n: row.files.length })}</b>
            <Counts added={added} removed={removed} />
          </div>
          {row.files.map((file, index) => (
            <FileRow key={file.path} file={file} id={`${row.key}#${index}`} actions={actions} />
          ))}
        </div>
      );
    }
    case "notice":
      return <div class={`note ${row.warn ? "warn" : ""}`}>{row.text}</div>;
    case "error":
      return (
        <div class="errc">
          <Icon name="warn" />
          <div class="tx">
            {row.title && <b>{row.title}</b>}
            <span>{row.text}</span>
          </div>
          {row.retry && (
            <button class="btn" onClick={() => actions.retry(row.key)}>
              {t("重新发送")}
            </button>
          )}
          {row.compact && (
            <button class="btn" onClick={actions.compact}>
              {t("压缩对话")}
            </button>
          )}
        </div>
      );
    case "limit":
      return (
        <div class="errc lim">
          <Icon name="clock" />
          <div class="tx">
            <b>
              {row.resume != null
                ? tf("{head} · {time} 自动继续", { head: row.head, time: clock(row.resume) })
                : row.resets != null
                  ? tf("{head} · {time} 重置", { head: row.head, time: clock(row.resets) })
                  : tf("{head} · 重置时间未知，不自动继续", { head: row.head })}
            </b>
          </div>
          {row.resume != null && (
            <button class="btn" onClick={actions.cancelResume}>
              {t("取消")}
            </button>
          )}
        </div>
      );
    case "queued":
      return (
        <div class="u dimd">
          <span class="tag">{t("排队中")}</span>
          {row.text}
          {row.withdraw && (
            <button class="lk" onClick={() => actions.unqueue(row.key)}>
              {t("撤回")}
            </button>
          )}
        </div>
      );
    case "pending":
      return <div class="u dimd">{row.text}</div>;
  }
}

function CopyButton(props: { text: string }) {
  const [done, setDone] = useState(false);
  return (
    <button
      class="cpb"
      title={t("复制")}
      onClick={() => {
        void navigator.clipboard?.writeText(props.text).then(() => {
          setDone(true);
          window.setTimeout(() => setDone(false), 1500);
        });
      }}
    >
      <Icon name={done ? "check" : "copy"} />
    </button>
  );
}
