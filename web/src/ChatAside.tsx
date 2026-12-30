// 旁问（`/btw`）：答案在输入框上方的一张卡片里（同电脑版 `chat/aside.rs`）。主对话等确认时收成一行。
import { useState } from "preact/hooks";
import type { AsideBox } from "./chat-types";
import { Markdown } from "./ChatRows";
import { t } from "./i18n";
import { Icon } from "./icons";
import { copyText } from "./ui";

/** `asking`：主对话在等的确认，没有是空的。`onMore`：往输入框里填一段；`act`：收起、交给子任务。 */
export function Aside(props: { box: AsideBox; asking: string; onMore: (text: string) => void; act: (act: "close" | "fork") => void }) {
  const { word, rows, fork } = props.box;
  /** 翻到哪一条，对着哪个「最新的」翻的：又问了一条就回到最新 */
  const [seen, setSeen] = useState({ id: "", last: "" });
  const [over, setOver] = useState("");
  const [copied, setCopied] = useState(false);
  const last = rows.length - 1;
  const found = seen.last === rows[last]!.id ? rows.findIndex((row) => row.id === seen.id) : -1;
  const at = found < 0 ? last : found;
  const row = rows[at]!;
  const turn = (to: number) => setSeen({ id: rows[to]!.id, last: rows[last]!.id });
  if (props.asking && over !== props.asking)
    return (
      <button class="casd tuck" onClick={() => setOver(props.asking)}>
        <code>{word}</code>
        <span class="q">{row.ask}</span>
        <Icon name="chevUp" />
      </button>
    );
  return (
    <div class="casd">
      <header>
        <code>{word}</code>
        <span class="q" title={row.ask}>
          {row.ask}
        </span>
        {last > 0 && (
          <span class="turns">
            <button class="ib" title={t("上一条")} disabled={at === 0} onClick={() => turn(at - 1)}>
              <Icon name="left" />
            </button>
            {at + 1}/{rows.length}
            <button class="ib" title={t("下一条")} disabled={at === last} onClick={() => turn(at + 1)}>
              <Icon name="right" />
            </button>
          </span>
        )}
        <button class="ib" title={t("关闭")} onClick={() => props.act("close")}>
          <Icon name="x" />
        </button>
      </header>
      {row.busy ? (
        <div class="ing">
          <i class="spin sm" />
          {t("正在回答")}
        </div>
      ) : row.error ? (
        <div class="ing">
          <Icon name="alert" />
          <span>{row.error}</span>
        </div>
      ) : (
        <div class="a" key={row.id}>
          <Markdown text={row.md} />
        </div>
      )}
      {!row.busy && (
        <footer>
          <button class="btn sm ghost" onClick={() => props.onMore(`${word} `)}>
            {t("追问")}
          </button>
          {fork && at === last && row.md && (
            <button class="btn sm ghost" title={t("由子任务继续，可使用工具")} onClick={() => props.act("fork")}>
              {t("交给子任务")}
            </button>
          )}
          <span class="sp" />
          {row.md && (
            <button
              class="ib"
              title={copied ? t("已复制") : t("复制")}
              onClick={() =>
                void copyText(row.md).then((ok) => {
                  if (!ok) return;
                  setCopied(true);
                  window.setTimeout(() => setCopied(false), 1500);
                })
              }
            >
              <Icon name={copied ? "check" : "copy"} />
            </button>
          )}
        </footer>
      )}
    </div>
  );
}
