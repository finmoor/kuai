// 「导出对话」（同电脑版 term_overview/export.rs）：选格式、文件名；内容由主机写好，浏览器下载。
import { signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import { export_formats, export_name, with_extension } from "./core/fr_web";
import { t } from "./i18n";
import { sink } from "./save";
import { call } from "./state";
import { autofocus, Dialog, reason } from "./ui";

interface Format {
  id: string;
  extension: string;
  label: string;
}

const formatsOf = (listed: unknown[]) => JSON.parse(export_formats(JSON.stringify(listed))) as Format[];

/** 正在导出哪一个：会话的编号（归档的是 `archive:` 加编号）、名字 */
const asking = signal<{ term: string; title: string } | null>(null);

export function exportChat(term: string, title: string): void {
  asking.value = { term, title };
}

/** 挂在页面上：有要导出的就画对话框。 */
export function ExportChat() {
  const now = asking.value;
  return now && <ExportDialog key={now.term} {...now} onClose={() => (asking.value = null)} />;
}

function ExportDialog(props: { term: string; title: string; onClose: () => void }) {
  // Markdown 总有；插件带来的问到了再加上
  const [formats, setFormats] = useState(() => formatsOf([]));
  const [picked, setPicked] = useState(0);
  const [name, setName] = useState(() => export_name(props.title, formats[0].extension));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    void call<{ formats: unknown[] }>("chat.formats", {}).then(
      (got) => setFormats(formatsOf(got.formats)),
      () => undefined,
    );
  }, []);
  const left = useRef(false);
  useEffect(() => () => void (left.current = true), []);
  const format = formats[picked];
  const ready = !busy && name.trim() !== "";
  const pick = (index: number) => {
    setName(with_extension(name, format.extension, formats[index].extension));
    setPicked(index);
    setError("");
  };
  const go = async () => {
    if (!ready) return;
    setBusy(true);
    setError("");
    try {
      const done = await call<{ text: string }>("chat.export", { id: props.term, format: format.id });
      if (left.current) return;
      // 取消了留在对话框里
      const out = await sink(name.trim(), true);
      if (!out) return;
      await out.write(new TextEncoder().encode(done.text));
      await out.close();
      props.onClose();
    } catch (err) {
      setError(reason(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog title={t("导出对话")} width={480} onClose={props.onClose}>
      <div class="expc">
        <span>{t("格式")}</span>
        <select class="field" value={String(picked)} onChange={(event) => pick(Number(event.currentTarget.value))}>
          {formats.map((one, index) => (
            <option key={one.id} value={String(index)}>
              {one.label}
            </option>
          ))}
        </select>
        <span>{t("文件名")}</span>
        <input
          class="field"
          type="text"
          autocomplete="off"
          spellcheck={false}
          value={name}
          ref={autofocus}
          onInput={(event) => setName(event.currentTarget.value)}
          onKeyDown={(event) => event.key === "Enter" && !event.isComposing && void go()}
        />
      </div>
      {format.id === "markdown" && <p class="dnote2">{t("较长的命令输出仅保留开头和结尾。")}</p>}
      {error && <p class="dbad">{error}</p>}
      <div class="dbtns">
        <button class="btn" onClick={props.onClose}>
          {t("取消")}
        </button>
        <button class="btn pri" disabled={!ready} onClick={() => void go()}>
          {busy && <i class="spin sm" />}
          {t("导出…")}
        </button>
      </div>
    </Dialog>
  );
}

