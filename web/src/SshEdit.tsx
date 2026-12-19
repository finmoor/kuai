// SSH 页文件栏的「编辑」：读进网页的编辑器（同文件页），存回去前先看主机上那份。读进来、上次存了以后被别处改过
// 或删了的，先提示冲突（同电脑版「编辑」传回前的核对），不悄悄盖掉。
import { signal } from "@preact/signals";
import { useEffect, useRef, useState } from "preact/hooks";
import { file_decode, file_encode, file_opening } from "./core/fr_web";
import { blank, ftick, sizeText, split, toggleWrap, type Decoded, type Doc, type Opening } from "./filesState";
import "./files.css";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { place, wire, type Via } from "./sshWire";
import { confirm, fail, reason } from "./ui";

type EditorModule = typeof import("./Editor");
const editorModule = signal<EditorModule | null>(null);

function loadEditor(): void {
  if (editorModule.value) return;
  import("./Editor").then(
    (loaded) => (editorModule.value = loaded),
    (err) => console.error("editor", err),
  );
}

interface Entry {
  size: number;
  mtime: number;
  dir?: boolean;
}

/** 写回去每块这么大 */
const WRITE = 256 << 10;

function bump(): void {
  ftick.value += 1;
}

export function SshEdit(props: { via: Via; host: string | null; path: string; site: string; onClose: () => void }) {
  void ftick.value;
  const [doc] = useState<Doc>(() => blank("", props.path, true));
  // 主机上那份读进来、存过以后的样子：再存时和它比
  const base = useRef<Entry | null>(null);
  const name = split(props.path)[1];
  const where = place(props.host, props.path);

  const stat = async (): Promise<Entry | null> => {
    const got = await (await wire(props.via)).call<{ entry: Entry | null }>("sftp.stat", where);
    return got.entry;
  };

  const load = async () => {
    doc.state = "loading";
    doc.conflict = false;
    doc.gone = false;
    bump();
    try {
      const conn = await wire(props.via);
      const entry = await stat();
      if (!entry) throw new Error(t("文件不存在"));
      if (entry.dir) throw new Error(tf("{path} 是目录", { path: props.path }));
      const how = JSON.parse(file_opening(props.path)) as Opening;
      doc.stat = { exists: true, size: entry.size, mtime: entry.mtime } as Doc["stat"];
      if (how.kind !== "text") {
        doc.kind = "card";
        doc.label = how.kind === "image" ? t("不支持编辑图片") : how.label;
      } else if (entry.size > how.limit) {
        doc.kind = "card";
        doc.label = t("文件过大");
      } else {
        const opened = await conn.call<{ handle: number }>("sftp.open", where);
        const parts: Uint8Array[] = [];
        try {
          for (;;) {
            const { payload } = await conn.fetch("sftp.read", { handle: opened.handle });
            if (payload.length === 0) break;
            parts.push(payload);
          }
        } finally {
          await conn.call("sftp.close", { handle: opened.handle }).catch(() => undefined);
        }
        const bytes = new Uint8Array(parts.reduce((sum, part) => sum + part.length, 0));
        let at = 0;
        for (const part of parts) {
          bytes.set(part, at);
          at += part.length;
        }
        const decoded = JSON.parse(file_decode(bytes)) as Decoded;
        if (decoded.binary) {
          doc.kind = "card";
          doc.label = t("二进制文件");
        } else {
          doc.kind = "text";
          doc.text = decoded.text;
          doc.encoding = decoded.encoding;
          doc.encodingLabel = decoded.label;
          doc.bom = decoded.bom;
          doc.crlf = decoded.crlf;
          doc.readonly = decoded.readonly;
          doc.dirty = false;
          doc.version += 1;
        }
      }
      base.current = entry;
      doc.state = "ready";
      doc.error = undefined;
    } catch (err) {
      doc.state = "error";
      doc.error = reason(err);
    }
    bump();
  };

  /** 存回去。`force`：主机上那份变没变都换掉。 */
  doc.write = async (force: boolean) => {
    const text = doc.read?.() ?? doc.text;
    doc.saving = true;
    bump();
    try {
      const conn = await wire(props.via);
      if (!force) {
        // 先看主机上那份：读进来、上次存了以后被改过、删了的不悄悄盖掉
        const now = await stat().catch(() => undefined);
        const was = base.current;
        const changed = now === null || (now && was && (now.mtime !== was.mtime || now.size !== was.size));
        if (changed) {
          doc.conflict = true;
          doc.gone = now === null;
          return false;
        }
      }
      const bytes = file_encode(text, doc.encoding, doc.bom, doc.crlf);
      const opened = await conn.call<{ handle: number }>("sftp.open", { ...where, write: true });
      try {
        for (let at = 0; at < bytes.length; at += WRITE) {
          await conn.call("sftp.write", { handle: opened.handle }, bytes.subarray(at, at + WRITE));
        }
      } catch (err) {
        await conn.call("sftp.close", { handle: opened.handle }).catch(() => undefined);
        throw err;
      }
      // 修改时间用现在的；权限照原来的
      await conn.call("sftp.close", { handle: opened.handle, from: { name, size: bytes.length, mtime: 0, mode: 0 } });
      const after = await stat().catch(() => null);
      if (after) {
        base.current = after;
        doc.stat = { exists: true, size: after.size, mtime: after.mtime } as Doc["stat"];
      }
      doc.text = text.includes("\r\n") ? text.replace(/\r\n/g, "\n") : text;
      doc.saved?.(text);
      doc.dirty = (doc.read?.() ?? text) !== text;
      doc.conflict = false;
      doc.gone = false;
      return true;
    } catch (err) {
      fail(tf("保存失败：{err}", { err: reason(err) }));
      return false;
    } finally {
      doc.saving = false;
      bump();
    }
  };

  useEffect(() => {
    loadEditor();
    void load();
  }, []);

  // 有没保存的修改时关页面先问
  useEffect(() => {
    if (!doc.dirty) return;
    const stay = (event: BeforeUnloadEvent) => event.preventDefault();
    window.addEventListener("beforeunload", stay);
    return () => window.removeEventListener("beforeunload", stay);
  }, [doc.dirty]);

  const close = async () => {
    if (doc.dirty) {
      const ok = await confirm({
        title: tf("放弃对 {name} 的修改？", { name }),
        body: t("关闭将丢失未保存的修改。"),
        action: t("放弃修改"),
        danger: true,
      });
      if (!ok) return;
    }
    props.onClose();
  };

  const Editor = editorModule.value?.default;
  return (
    <div class="sedit">
      <div class="pbar">
        <Icon name="file" />
        <span class="enm" title={`${props.site}:${props.path}`}>
          <b>{name}</b>
          <span>{`${props.site}:${props.path}`}</span>
        </span>
        {doc.dirty && <span class="ftag un">{t("未保存")}</span>}
        <span class="sp" />
        {doc.kind === "text" && doc.state === "ready" && (
          <button class="btn pri" disabled={!doc.dirty || doc.saving || !!doc.readonly} onClick={() => void doc.write?.(false)}>
            {doc.saving ? t("正在保存…") : t("保存")}
          </button>
        )}
        <button class="btn" onClick={() => void close()}>
          {t("关闭")}
        </button>
      </div>
      {doc.conflict && (
        <div class="banner fban">
          <Icon name="warn" />
          <span class="why">{doc.gone ? t("主机上的文件已删除，仍有未保存的修改。") : t("主机上的文件已被修改，与未保存的修改冲突。")}</span>
          <span class="bs">
            <button class="btn" disabled={doc.gone} onClick={() => void load()}>
              {t("使用主机上的版本")}
            </button>
            <button class="btn pri" onClick={() => void doc.write?.(true)}>
              {t("覆盖保存")}
            </button>
          </span>
        </div>
      )}
      {doc.readonly && doc.state === "ready" && (
        <div class="banner info fban muted">
          <Icon name="shield" />
          <span class="why">{doc.readonly}</span>
        </div>
      )}
      <div class="ebody">
        {doc.state === "loading" || (doc.state === "ready" && doc.kind === "text" && !Editor) ? (
          <div class="empty in">
            <i class="spin" />
          </div>
        ) : doc.state === "error" ? (
          <div class="empty in bad">{doc.error}</div>
        ) : doc.kind === "text" && Editor ? (
          <Editor doc={doc} />
        ) : (
          <div class="fimg">
            <div class="fcard">
              <Icon name="file" />
              <h3>{name}</h3>
              <p>
                {doc.label}
                {doc.stat ? ` · ${sizeText(doc.stat.size)}` : ""}
              </p>
            </div>
          </div>
        )}
      </div>
      {doc.kind === "text" && doc.state === "ready" && (
        <div class="fstat">
          <span class="sp" />
          <span>{tf("行 {line}，列 {column}", { line: doc.line, column: doc.col })}</span>
          <button onClick={() => toggleWrap(doc)}>{doc.wrap ? t("自动换行：开") : t("自动换行：关")}</button>
          <span>{doc.encodingLabel}</span>
          <span>{doc.crlf ? "CRLF" : "LF"}</span>
          {doc.lang && <span>{doc.lang}</span>}
          {doc.stat && <span>{sizeText(doc.stat.size)}</span>}
        </div>
      )}
    </div>
  );
}
