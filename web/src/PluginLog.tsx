// 一个插件的日志（`plugin.log`，同电脑版 plugin_log.rs）：和它收发的消息、它写到标准错误输出的。开着时新的跟着
// 来，停在最底下的跟着滚。一条只给前面一段，点「共 N KB」再要长的。
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import { Disconnected } from "./conn";
import { human_size } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { call, connection, generation, link } from "./state";
import { Dialog, menuAt, reason } from "./ui";
import "./pluginLog.css";

/** 同 fr-core 的 `LogLine` */
interface LogLine {
  seq: number;
  at: number;
  kind: "sent" | "received" | "stderr" | "kuai";
  text: string;
  /** 截断了的：整条多少字节 */
  size?: number;
}

/** 开着的时候最多留几条，多了去掉最早的 */
const MOST = 5000;
/** 点开以后一条最多画多少字节；复制的是全部 */
const WHOLE = 64 * 1024;
const ALL = Number.MAX_SAFE_INTEGER;

/** 每条前面的记号、叫什么（同 fr-core 的 `LogKind`） */
const MARKS: Record<LogLine["kind"], [string, () => string]> = {
  sent: ["→", () => t("发给插件")],
  received: ["←", () => t("插件发来")],
  stderr: ["!", () => t("标准错误输出")],
  kuai: ["·", () => "Kuai"],
};

function clockOf(at: number): string {
  return new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });
}

function written(line: LogLine): string {
  return `${clockOf(line.at)} ${MARKS[line.kind][0]} ${line.text}`;
}

export function PluginLogDialog(props: { name: string; onClose: () => void }) {
  const { name } = props;
  // 还没来第一块的是 null
  const [lines, setLines] = useState<LogLine[] | null>(null);
  // 点开过的那几条
  const [whole, setWhole] = useState<Record<number, string>>({});
  const [error, setError] = useState("");
  const live = link.value.phase === "live";

  useEffect(() => {
    const conn = connection();
    if (!conn || !live) return;
    let gone = false;
    let first = true;
    const stream = conn.stream("plugin.log", { name, follow: true }, (head) => {
      if (gone) return;
      const fresh = (head.result as { lines?: LogLine[] } | undefined)?.lines ?? [];
      const anew = first;
      first = false;
      setError("");
      setLines((old) => [...(anew ? [] : (old ?? [])), ...fresh].slice(-MOST));
    });
    stream.done.catch((err: unknown) => {
      if (!gone && !(err instanceof Disconnected)) setError(tf("读取失败：{err}", { err: reason(err) }));
    });
    return () => {
      gone = true;
      stream.cancel();
    };
  }, [name, live, generation.value]);

  // 停在最底下的跟着滚：里面长高了（来了新的、点开了、画到的行量出了真高）就再到底
  const box = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  const tail = useRef(true);
  const some = (lines?.length ?? 0) > 0;
  useLayoutEffect(() => {
    const [outer, list] = [box.current, inner.current];
    if (!outer || !list) return;
    const down = () => {
      if (tail.current) outer.scrollTop = outer.scrollHeight;
    };
    down();
    const watch = new ResizeObserver(down);
    watch.observe(list);
    return () => watch.disconnect();
  }, [some]);

  /** 第 `seq` 条要全文，最多 `cut` 字节；没了、没要到是 null。 */
  const ask = async (seq: number, cut: number): Promise<string | null> => {
    try {
      const got = (await call("plugin.log", { name, cut })) as { lines: LogLine[] };
      return got.lines.find((line) => line.seq === seq)?.text ?? null;
    } catch (err) {
      setError(tf("读取失败：{err}", { err: reason(err) }));
      return null;
    }
  };
  const unfold = async (seq: number) => {
    const text = await ask(seq, WHOLE);
    if (text !== null) setWhole((old) => ({ ...old, [seq]: text }));
  };
  const copy = async (line: LogLine) => {
    const text = line.size ? await ask(line.seq, ALL) : null;
    await navigator.clipboard?.writeText(text ?? line.text);
  };

  return (
    <Dialog title={tf("日志 · {name}", { name })} onClose={props.onClose} width={860}>
      <div
        ref={box}
        class="plog"
        onScroll={(event) => {
          const { scrollTop, scrollHeight, clientHeight } = event.currentTarget;
          tail.current = scrollHeight - scrollTop - clientHeight < 8;
        }}
      >
        {some ? (
          <div ref={inner}>
            {lines?.map((line) => {
              const [mark, label] = MARKS[line.kind];
              const more = whole[line.seq];
              return (
                <div
                  key={line.seq}
                  class={`plog-r ${line.kind}`}
                  onContextMenu={(event) => {
                    // 选了字的用浏览器自己的菜单
                    if (String(window.getSelection())) return;
                    event.preventDefault();
                    menuAt(event.clientX, event.clientY, [{ text: t("复制"), run: () => void copy(line) }]);
                  }}
                >
                  <time>{clockOf(line.at)}</time>
                  <i title={label()}>{mark}</i>
                  <span>{more ?? line.text}</span>
                  {line.size !== undefined &&
                    line.size > 0 &&
                    // 点开过了：剩下的靠复制
                    (more === undefined ? (
                      <button onClick={() => void unfold(line.seq)}>{tf("共 {size}", { size: human_size(line.size) })}</button>
                    ) : (
                      <em>{tf("共 {size}", { size: human_size(line.size) })}</em>
                    ))}
                </div>
              );
            })}
          </div>
        ) : (
          !error && <div class="plog-no">{lines ? t("尚无记录：插件还未运行过") : t("正在读取…")}</div>
        )}
      </div>
      <div class="dbtns">
        {error && <span class="plog-bad">{error}</span>}
        <button class="btn" disabled={!some} onClick={() => void navigator.clipboard?.writeText((lines ?? []).map(written).join("\n"))}>
          <Icon name="copy" />
          {t("复制全部")}
        </button>
        <button class="btn" onClick={props.onClose}>
          {t("关闭")}
        </button>
      </div>
    </Dialog>
  );
}
