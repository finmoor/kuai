// 对话里的一行行（同电脑版 fr-chat 的 render.rs）：话、过程、回答、改动、出错。排成什么样由核心定（ChatRow），这里只管画。
import { type ComponentChildren, Fragment } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import type { ChatRow, DiffLine, FileView, ImageRef, LineView, StepDetail, StepIcon, StepView, TodoView } from "./chat-types";
import { fetchImage } from "./attach";
import { bothStamp } from "./gitTime";
import { fileIconOf, Icon } from "./icons";
import { t, tf, tk } from "./i18n";
import { markdown } from "./md";
import { openNumber } from "./numbers";
import { generation } from "./state";
import { clock, copyText, menu, type MenuEntry, Switch } from "./ui";

/** 一轮改了很多文件时先列几个 */
const CHANGES_FIRST = 8;

/** 改文件的一行开头写什么：看核心给的图标。 */
const EDIT_VERB: Partial<Record<StepIcon, string>> = { file_plus: tk("新建"), file_minus: tk("删除"), arrow_right_left: tk("移动") };

/** 对一行能做的事。 */
export interface RowActions {
  /** 取附图时带上：哪个对话（`{ id }`、外部的是 `{ ref }`） */
  of: object;
  /** 记着哪些行点开了（重画时不丢） */
  open: Set<string>;
  toggle(key: string): void;
  /** 看大图：这几张里从第几张看起 */
  zoom: (images: ImageRef[], at: number) => void;
  /** 排着队的马上交给程序；`pushing`：点过了，还没回来 */
  push?: () => void;
  pushing?: boolean;
  /** 「重置后继续」 */
  goOn?: (on: boolean) => void;
  /** 看子任务的完整对话 */
  sub: (id: string, name: string) => void;
  /** 看写下的那条项目记忆 */
  note: (name: string, project: string) => void;
  /** 对着一条回复的插件命令，一条都没有的不给 */
  more?: (item: string) => MenuEntry[];
}

/** `item`：是对话里的哪一条（右键认它）。 */
export function Markdown(props: { text: string; class?: string; item?: string }) {
  return <div class={`md ${props.class ?? ""}`} data-item={props.item} dangerouslySetInnerHTML={{ __html: markdown(props.text) }} />;
}

export function Counts(props: { added: number; removed: number }) {
  if (props.added === 0 && props.removed === 0) return null;
  return (
    <span class="pmn">
      {props.added > 0 && <span class="plus">+{props.added}</span>}
      {props.removed > 0 && <span class="minus">−{props.removed}</span>}
    </span>
  );
}

/** 一条路径（同电脑版 `path_text`）：目录淡、放不下时省略，文件名一直看得全。 */
export function PathText(props: { path: string }) {
  const at = Math.max(props.path.lastIndexOf("/"), props.path.lastIndexOf("\\")) + 1;
  return (
    <span class="ptx" title={props.path}>
      {at > 0 && <span class="d">{props.path.slice(0, at)}</span>}
      <span class="f">{props.path.slice(at)}</span>
    </span>
  );
}

/** 一步的那一行（同电脑版 `draw_line`）：做什么、对着什么、加减几行，没有图标，整行次要的颜色；能点开的最后一个
 *  箭头。 */
function Line(props: { line: LineView; open?: boolean; onClick?: () => void }) {
  const { line } = props;
  const body = (
    <>
      {line.verb && <span class="vb">{line.verb}</span>}
      {line.target && (
        <span class={`tg ${line.mono ? "mono" : ""} ${line.path ? "path" : ""}`} title={line.target}>
          {line.path ? <bdi>{line.target}</bdi> : line.target}
        </span>
      )}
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

/** 几个文件合成一步时里面的一个：一行，点开是对比。 */
function FileRow(props: { file: FileView; id: string; actions: RowActions }) {
  const { file, id, actions } = props;
  const open = actions.open.has(id);
  const can = file.lines.length > 0;
  return (
    <>
      <Line
        line={{ icon: file.icon, busy: false, waiting: false, verb: t(EDIT_VERB[file.icon] ?? tk("修改")), target: file.path, mono: true, path: true, added: file.added, removed: file.removed, note: "", chip: null }}
        open={open}
        onClick={can ? () => actions.toggle(id) : undefined}
      />
      {open && can && (
        <div class="sheet">
          <Diff lines={file.lines} more={file.more} />
        </div>
      )}
    </>
  );
}

/** 待办的每一项（同电脑版 `todo_rows`）：做完的打勾，在做的是筷子，没做的是点，跳过的划掉，没做成的打叉。 */
export function Todos(props: { todos: TodoView[] }) {
  const mark = { done: <Icon name="check" />, failed: <Icon name="x" />, skipped: <Icon name="minus" />, active: <span class="spin" />, pending: null };
  return (
    <>
      {props.todos.map((todo, index) => (
        <div key={index} class={`todo ${todo.state}`}>
          <i>{mark[todo.state]}</i>
          <span>{todo.text}</span>
        </div>
      ))}
    </>
  );
}

/** `name`：那一行写的是什么（子任务：派它做什么）。 */
function Detail(props: { detail: StepDetail; id: string; name: string; actions: RowActions }) {
  const { detail } = props;
  switch (detail.kind) {
    case "output":
      return (
        <div class="sheet">
          {detail.command && <pre class="cmd">{detail.command}</pre>}
          {detail.output && <pre class="out">{detail.output}</pre>}
          {detail.images.length > 0 && (
            <div class="pics">
              {detail.images.map((image, at) => (
                <Picture key={image.id} of={props.actions.of} image={image} onZoom={() => props.actions.zoom(detail.images, at)} />
              ))}
            </div>
          )}
          {detail.note && <div class="nt">{detail.note}</div>}
        </div>
      );
    case "markdown":
      return (
        <div class="sdt">
          <Markdown text={detail.md} class="sm" />
        </div>
      );
    case "diff":
      if (detail.files.length === 1) {
        return (
          <div class="sheet">
            <Diff lines={detail.files[0].lines} more={detail.files[0].more} />
          </div>
        );
      }
      return (
        <div class="sdt sub">
          {detail.files.map((file, index) => (
            <FileRow key={file.path} file={file} id={`${props.id}#${index}`} actions={props.actions} />
          ))}
        </div>
      );
    case "agent":
      return (
        <div class="sdt sub">
          {detail.note && <div class="nt">{detail.note}</div>}
          {detail.lines.map((line, index) => (
            <Line key={index} line={line} />
          ))}
          {detail.sub && (
            <div class="whole">
              <button class="lnk" onClick={() => props.actions.sub(detail.sub, props.name)}>
                {t("查看完整对话")}
              </button>
            </div>
          )}
          {detail.md && <Markdown text={detail.md} class="sm" />}
        </div>
      );
    case "lines":
      return (
        <div class="sdt sub reads">
          {detail.lines.map((line, index) => (
            <Line key={index} line={line} />
          ))}
        </div>
      );
    case "todos":
      return (
        <div class="sheet todos">
          <Todos todos={detail.todos} />
        </div>
      );
  }
}

function Step(props: { step: StepView; actions: RowActions }) {
  const { step, actions } = props;
  switch (step.kind) {
    case "say":
      return <Markdown text={step.md} item={step.key} />;
    case "note":
      return <Note text={step.text} warn={step.warn} error={step.error} />;
    case "run": {
      const open = actions.open.has(step.key);
      return (
        <>
          <Line line={step.line} open={open} onClick={() => actions.toggle(step.key)} />
          {open && <Steps steps={step.steps} first={0} actions={actions} />}
        </>
      );
    }
    case "line": {
      const open = actions.open.has(step.key);
      return (
        <>
          <Line line={step.line} open={open} onClick={step.detail ? () => actions.toggle(step.key) : undefined} />
          {open && step.detail && <Detail detail={step.detail} id={step.key} name={step.line.target} actions={actions} />}
        </>
      );
    }
  }
}

/** 一步、连着的几步合成的一行：互相挨着，和上下的正文隔开。 */
const tool = (step: StepView) => step.kind === "line" || step.kind === "run";

/** 点开的过程：和外面的行一样靠左；中间说的话上下空开。`first`：头一行上面空多少。 */
function Steps(props: { steps: StepView[]; first: number; actions: RowActions }) {
  return (
    <>
      {props.steps.map((step, at) => (
        <div key={step.key} style={{ paddingTop: `${at === 0 ? props.first : tool(step) && tool(props.steps[at - 1]) ? 0 : 12}px` }}>
          <Step step={step} actions={props.actions} />
        </div>
      ))}
    </>
  );
}

/** 提示（换了模型、压缩了对话）；出错的是红色三角加一句，`title` 是原因、原话在下面。 */
function Note(props: { text: string; title?: string; warn?: boolean; error?: boolean }) {
  if (props.error) {
    return (
      <div class="nrow err">
        <Icon name="triangleAlert" />
        <div class="nb">
          <div>{props.title || props.text}</div>
          {props.title && <div class="nd">{props.text}</div>}
        </div>
      </div>
    );
  }
  return (
    <div class={`nrow ${props.warn ? "warn" : ""}`}>
      {props.warn && <Icon name="triangleAlert" />}
      <span class="nb">{props.text}</span>
    </div>
  );
}

/** 对话里能排成一行的：核心给的各种行，加上「显示更早的对话」、列里的提示、进行中的那一行。 */
export type RowKind = ChatRow["kind"] | "older" | "banner" | "working";

/** 一行上面空多少（同电脑版 `top_space`）：一轮和一轮之间宽，一轮里面的过程紧，正文和步骤之间上下一样宽。`before`
 *  是上一行；`said`、`after`：这一步、上一步是一段话。 */
export function topSpace(kind: RowKind, before: RowKind | undefined, said = false, after = false): number {
  const space: Record<RowKind, number> = {
    older: 14,
    banner: 14,
    user: before === undefined || before === "older" ? 6 : 20,
    notice: 18,
    step: said || after ? 12 : 0,
    run: after ? 12 : 0,
    answer: before === "fold" ? 12 : 8,
    plan: before === "fold" ? 12 : 8,
    mail: 20,
    noted: before === "fold" || before === "run" || before === "step" ? 12 : 8,
    sent: before === "fold" || before === "run" || before === "step" ? 12 : 8,
    error: before === "fold" ? 12 : 8,
    limit: before === "fold" ? 12 : 8,
    fold: 18,
    end: 6,
    shots: before === "fold" ? 12 : 6,
    changes: 8,
    queued: 16,
    pending: 16,
    working: 10,
  };
  // 紧挨着用户的话、图的隔开一点
  if (before === "user") return Math.max(space[kind], 18);
  if (before === "shots") return Math.max(space[kind], 12);
  return space[kind];
}

/** 离看得见的地方这么近（像素）就取 */
const NEAR = 300;

/** 过程里的几张图（同电脑版 strip.rs）：全部排在一行里，左右滑着看，默认停在最右（最新的）。倒着排，位置从右边算起：
 *  左边的图陆续取回来、宽度变了，看着的不动。 */
function Shots(props: { of: object; images: ImageRef[]; onZoom: (at: number) => void }) {
  const { images } = props;
  const strip = useRef<HTMLDivElement>(null);
  const [more, setMore] = useState({ left: false, right: false });
  /** 哪一边还有图。最右是 0，往左是负的 */
  const check = () => {
    const el = strip.current;
    if (!el) return;
    const [left, right] = [el.scrollWidth - el.clientWidth + el.scrollLeft > 1, el.scrollLeft < -1];
    setMore((now) => (now.left === left && now.right === right ? now : { left, right }));
  };
  useEffect(() => {
    const watch = new ResizeObserver(check);
    watch.observe(strip.current!);
    return () => watch.disconnect();
  }, []);
  useEffect(check, [images.length]);
  const slide = (side: 1 | -1) => strip.current?.scrollBy({ left: side * strip.current.clientWidth * 0.8, behavior: "smooth" });
  return (
    <div class="shots">
      <div class="strip" ref={strip} onScroll={check} onLoadCapture={check}>
        {images.map((image, at) => <Picture key={image.id} lazy of={props.of} image={image} onZoom={() => props.onZoom(at)} />).reverse()}
      </div>
      {more.left && (
        <button class="back" title={t("更早的图")} onClick={() => slide(-1)}>
          <Icon name="left" />
        </button>
      )}
      {more.right && (
        <button class="fore" title={t("更新的图")} onClick={() => slide(1)}>
          <Icon name="right" />
        </button>
      )}
    </div>
  );
}

/** 用户的话上面附的图。按第几张认：新建对话时先画手上的，主机给了编号再换上，中间不空着。 */
function Pictures(props: { of: object; images: ImageRef[]; onZoom: (at: number) => void }) {
  if (props.images.length === 0) return null;
  return (
    <div class="pics">
      {props.images.map((image, at) => (
        <Picture key={at} of={props.of} image={image} onZoom={() => props.onZoom(at)} />
      ))}
    </div>
  );
}

/** 话里附的一张图：取来以后显示缩略图，点开看大图；换了一张的，取来以前还是原来的。`lazy`：在能滑的一行里，滑到附近才取。 */
function Picture(props: { of: object; image: ImageRef; lazy?: boolean; onZoom: () => void }) {
  const blank = useRef<HTMLSpanElement>(null);
  const [near, setNear] = useState(!props.lazy);
  useEffect(() => {
    const el = blank.current;
    if (near || !el) return;
    const watch = new IntersectionObserver((seen) => seen.some((one) => one.isIntersecting) && setNear(true), {
      root: el.closest(".strip"),
      rootMargin: `0px ${NEAR}px`,
    });
    watch.observe(el);
    return () => watch.disconnect();
  }, [near]);
  const [url, setUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  const [size, setSize] = useState("");
  const made = useRef<{ which: string; url: string } | null>(null);
  const which = JSON.stringify([props.of, props.image.id]);
  useEffect(
    () => () => {
      if (made.current) URL.revokeObjectURL(made.current.url);
      made.current = null;
    },
    [],
  );
  useEffect(() => {
    // 重连以后：没读到的再读，读到了的不动
    if (made.current?.which === which || !near) return;
    let gone = false;
    setFailed(false);
    void fetchImage(props.of, props.image.id)
      .then((url) => {
        if (gone) return URL.revokeObjectURL(url);
        if (made.current) URL.revokeObjectURL(made.current.url);
        made.current = { which, url };
        setUrl(url);
      })
      .catch(() => !gone && setFailed(true));
    return () => {
      gone = true;
    };
  }, [which, near, generation.value]);
  if (!url || failed) {
    return (
      <span class="pic ld" ref={blank}>
        {failed ? t("图片无法显示") : near && <i class="spin" />}
      </span>
    );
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
          <Pictures of={actions.of} images={row.images} onZoom={(at) => actions.zoom(row.images, at)} />
          {row.text && (
            <div class="u" data-item={row.key} title={row.at ? bothStamp(Math.floor(row.at / 1000)) : undefined}>
              {row.text}
            </div>
          )}
          {row.undelivered && <div class="undel">{t("未送达")}</div>}
        </div>
      );
    case "mail":
      return (
        <div class="mail" data-item={row.key}>
          <header>
            <Icon name={row.reply ? "corner" : "msgSquare"} />
            {row.number && (
              <button class="lnk" onClick={() => void openNumber(row.number)}>
                {row.number}
              </button>
            )}
            <span class="t" title={row.name}>
              {row.name}
            </span>
            <span class={row.failed ? "e bad" : "e"}>{row.tail}</span>
          </header>
          <Markdown text={row.md} item={row.key} />
        </div>
      );
    case "fold": {
      const open = actions.open.has(row.key) !== row.fresh;
      const can = row.steps.length > 0;
      return (
        <>
          <button class={`fold ${row.failed ? "bad" : ""}`} disabled={!can} aria-expanded={open} onClick={() => actions.toggle(row.key)}>
            {row.label}
            {can && <small>{tf("{n} 步", { n: row.count })}</small>}
            {can && <Icon name={open ? "down" : "right"} class="cv" />}
          </button>
          {open && <Steps steps={row.steps} first={4} actions={actions} />}
        </>
      );
    }
    case "step":
      return <Step step={row.step} actions={actions} />;
    case "run": {
      const open = actions.open.has(row.key);
      return (
        <>
          <Line line={row.line} open={open} onClick={() => actions.toggle(row.key)} />
          {open && <Steps steps={row.steps} first={0} actions={actions} />}
        </>
      );
    }
    case "shots":
      return row.images.length === 1 ? (
        <div class="pics one">
          <Picture of={actions.of} image={row.images[0]} onZoom={() => actions.zoom(row.images, 0)} />
        </div>
      ) : (
        <Shots of={actions.of} images={row.images} onZoom={(at) => actions.zoom(row.images, at)} />
      );
    case "answer":
      return <Markdown text={row.md} item={row.key} />;
    case "noted":
      return (
        <button class="memln" onClick={() => actions.note(row.name, row.project)}>
          <Icon name="brain" />
          <span>{t("已写入记忆")}</span>
          <b>{row.about}</b>
        </button>
      );
    case "sent":
      return (
        <div class="sentall">
          {row.md && <Markdown text={row.md} item={row.key} />}
          {row.images.length > 0 && (
            <div class={`pics ${row.images.length === 1 ? "one" : "fore"}`}>
              {row.images.map((image, at) => (
                <Picture key={image.id} of={actions.of} image={image} onZoom={() => actions.zoom(row.images, at)} />
              ))}
            </div>
          )}
          {row.files.length > 0 && (
            <div class="sentfiles">
              {row.files.map((file, at) => (
                <a key={at} class="sentfile" href={file.link} title={file.name}>
                  <Icon name={fileIconOf(file.name)} />
                  <span>
                    <b>{file.name}</b>
                    {file.note && <small>{file.note}</small>}
                  </span>
                </a>
              ))}
            </div>
          )}
        </div>
      );
    case "plan": {
      const shut = actions.open.has(`${row.key}:shut`);
      return (
        <div class="plan" data-item={row.key}>
          <Line
            line={{ icon: "list_todo", busy: false, waiting: false, verb: t("计划"), target: "", mono: false, path: false, added: 0, removed: 0, note: "", chip: null }}
            open={!shut}
            onClick={() => actions.toggle(`${row.key}:shut`)}
          />
          {!shut && row.md.trim() && <Markdown text={row.md} />}
        </div>
      );
    }
    case "end":
      return (
        <CopyButton
          text={row.text}
          more={actions.more && row.item ? () => actions.more!(row.item) : undefined}
          lead={row.label && <time title={row.at ? bothStamp(Math.floor(row.at / 1000)) : undefined}>{row.label}</time>}
        />
      );
    case "changes": {
      const { files } = row;
      const all = files.length <= CHANGES_FIRST + 1 || actions.open.has(row.key);
      const shown = all ? files : files.slice(0, CHANGES_FIRST);
      return (
        <div class="chg">
          <div class="chh">
            <Icon name="fileDiff" />
            <b>{tf("{n} 个文件", { n: files.length })}</b>
            <Counts added={files.reduce((sum, file) => sum + file.added, 0)} removed={files.reduce((sum, file) => sum + file.removed, 0)} />
          </div>
          {shown.map((file, index) => {
            const id = `${row.key}#${index}`;
            const open = actions.open.has(id);
            return (
              <Fragment key={file.path}>
                <button class="chf" aria-expanded={open} onClick={() => actions.toggle(id)}>
                  <Icon name={open ? "down" : "right"} class="cv" />
                  <PathText path={file.path} />
                  <Counts added={file.added} removed={file.removed} />
                </button>
                {open && file.lines.length > 0 && (
                  <div class="sheet">
                    <Diff lines={file.lines} more={file.more} />
                  </div>
                )}
              </Fragment>
            );
          })}
          {!all && (
            <button class="lnk chr" onClick={() => actions.toggle(row.key)}>
              {tf("其余 {n} 个文件", { n: files.length - shown.length })}
            </button>
          )}
        </div>
      );
    }
    case "notice":
      return <Note text={row.text} warn={row.warn} />;
    case "error":
      return <Note text={row.text} title={row.title} error />;
    case "limit":
      return (
        <div class="nrow err">
          <Icon name="triangleAlert" />
          <div class="nb lim">
            <span>{row.resets != null ? tf("{head} · {time} 重置", { head: row.head, time: clock(row.resets) }) : row.head}</span>
            {row.go_on != null && actions.goOn && (
              <span class="goon">
                {t("重置后继续")}
                <Switch small on={row.go_on} label={t("重置后继续")} onChange={actions.goOn} />
              </span>
            )}
          </div>
        </div>
      );
    case "queued":
      return row.first ? (
        <div class="urow">
          <Pictures of={actions.of} images={row.images} onZoom={(at) => actions.zoom(row.images, at)} />
          {row.text && <div class="u">{row.text}</div>}
        </div>
      ) : (
        <div class="urow">
          <div class="u qd">{row.text}</div>
          <div class="qtag">
            {t("排队中")}
            {row.push && !actions.pushing && (
              <button class="lnk" onClick={actions.push}>
                {t("立即发送")}
              </button>
            )}
          </div>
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

/** 回答下面：复制（没有可复制的不画），有插件的命令时再加一个「⋯」。`lead`：一轮最下面一行左边写的字。 */
export function CopyButton(props: { text: string; more?: () => MenuEntry[]; lead?: ComponentChildren }) {
  const [done, setDone] = useState(false);
  const { more, lead } = props;
  return (
    <div class={lead === undefined ? "cpr" : "cpr tl-end"}>
      {lead}
      {props.text && (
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
      )}
      {more && (
        <button class="cpb" title={t("更多")} aria-haspopup="menu" onClick={(event) => menu(event.currentTarget, more(), { end: true })}>
          <Icon name="more" />
        </button>
      )}
    </div>
  );
}
