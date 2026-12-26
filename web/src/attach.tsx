// 输入框的附件（同电脑版 fr-chat 的 attach.rs）：对话里图片随消息发（8 MB 以内的 PNG、JPEG、GIF、WebP），
// 别的文件先传到主机，消息后面接上它们在主机上的路径；终端的首条消息，图片也这样传。
import type { ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import type { Attached, ImageRef } from "./chat-types";
import type { Conn } from "./conn";
import { human_size, with_paths } from "./core/fr_web";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { losable } from "./leave";
import { call, connection } from "./state";

/** 附着的一个：选的、贴的、拖来的文件（`file`），或撤回时放回来的已读好的图（`image`）。`url` 是缩略图。 */
export interface Draft {
  name: string;
  url?: string;
  file?: File;
  image?: Attached;
}

const IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];
/** 一张图最大这么多（同电脑版 `IMAGE_MAX`） */
const IMAGE_MAX = 8 * 1024 * 1024;
const CHUNK = 1 << 20;

const isImage = (file: File) => IMAGE_TYPES.includes(file.type);

export function toDrafts(files: Iterable<File>): Draft[] {
  return Array.from(files).map((file) => ({ name: file.name, file, url: file.type.startsWith("image/") ? URL.createObjectURL(file) : undefined }));
}

export function dropDraft(draft: Draft): void {
  if (draft.file && draft.url) URL.revokeObjectURL(draft.url);
}

function readImage(file: File): Promise<Attached> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result);
      resolve({ mime: file.type, name: file.name, data: url.slice(url.indexOf(",") + 1), url });
    };
    reader.onerror = () => reject(new Error(tf("无法读取图片：{name}", { name: file.name })));
    reader.readAsDataURL(file);
  });
}

/** 传到第几个（从 0 起）、哪个、传了多少（终端底下的进度）。 */
export type Progress = (index: number, file: File, sent: number) => void;

/** 把文件传到主机（`fs.upload`，放进它的收件目录），返回主机上的路径。`stop` 取消了的在下一块前停下、
 *  删掉传了一半的，抛错。 */
export async function upload(files: File[], progress?: Progress, stop?: AbortSignal): Promise<string[]> {
  const live = connection();
  if (!live) throw new Error(t("主机未连接"));
  uploading += files.length;
  let left = files.length;
  try {
    return await uploadAll(live, files, () => (left--, uploading--), progress, stop);
  } finally {
    uploading -= left;
  }
}

/** 正在传的有几个 */
let uploading = 0;
losable("transfers", () => uploading);

async function uploadAll(live: Conn, files: File[], one: () => void, progress?: Progress, stop?: AbortSignal): Promise<string[]> {
  const paths: string[] = [];
  for (const [index, file] of files.entries()) {
    let id = "";
    let at = 0;
    try {
      do {
        progress?.(index, file, at);
        if (stop?.aborted) throw new Error(t("已取消上传。"));
        const chunk = new Uint8Array(await file.slice(at, at + CHUNK).arrayBuffer());
        at += chunk.length;
        const done = at >= file.size;
        const reply = await live.call<{ upload: string; path?: string }>("fs.upload", id ? { upload: id, done } : { name: file.name, done }, chunk);
        id = done ? "" : reply.upload;
        if (done && reply.path) paths.push(reply.path);
      } while (at < file.size);
      one();
    } catch (err) {
      if (id) void call("fs.upload", { upload: id, abort: true }).catch(() => undefined);
      throw err;
    }
  }
  return paths;
}

/** 正在传哪个文件、传到哪了。 */
function uploadNote(index: number, count: number, file: File, sent: number): string {
  const what = count > 1 ? tf("正在上传 {name}（{n}/{count}）", { name: file.name, n: index + 1, count }) : tf("正在上传 {name}", { name: file.name });
  return what + (file.size > 0 ? tf("：{sent} / {total}", { sent: human_size(sent), total: human_size(file.size) }) : "");
}

/** 发出去之前：对话里图片读成要发的，别的传上去；终端（`chat` 为假）全传上去。返回要发的图和接好路径的话。 */
export async function prepare(
  drafts: Draft[],
  text: string,
  chat: boolean,
  note?: (text: string) => void,
  stop?: AbortSignal,
): Promise<{ images: { mime: string; data: string; name: string }[]; text: string }> {
  const images: { mime: string; data: string; name: string }[] = [];
  const files: File[] = [];
  for (const draft of drafts) {
    if (draft.image && chat) {
      images.push({ mime: draft.image.mime, data: draft.image.data, name: draft.image.name });
    } else if (draft.file && chat && isImage(draft.file)) {
      if (draft.file.size > IMAGE_MAX) throw new Error(tf("图片过大：{name}", { name: draft.name }));
      const image = await readImage(draft.file);
      images.push({ mime: image.mime, data: image.data, name: image.name });
    } else if (draft.file) {
      files.push(draft.file);
    } else if (draft.image) {
      const bytes = Uint8Array.from(atob(draft.image.data), (c) => c.charCodeAt(0));
      files.push(new File([bytes], draft.image.name, { type: draft.image.mime }));
    }
  }
  const paths = files.length > 0 ? await upload(files, (index, file, sent) => note?.(uploadNote(index, files.length, file, sent)), stop) : [];
  return { images, text: with_paths(text, paths) };
}

/** 输入框上方附着的一排（同电脑版 `attach::strip`）：图片是缩略图（点了看大图），别的是文件名；右上角的 × 去掉。 */
export function AttachStrip(props: { drafts: Draft[]; onRemove: (index: number) => void; onOpen: (url: string) => void }) {
  if (props.drafts.length === 0) return null;
  return (
    <div class="atstrip">
      {props.drafts.map((draft, index) => (
        <div key={index} class="at-one">
          {draft.url ? (
            <button class="at-thumb" title={draft.name} onClick={() => props.onOpen(draft.url!)}>
              <img src={draft.url} alt={draft.name} />
            </button>
          ) : (
            <span class="at-file">
              <Icon name="fileText" />
              <span class="at-n" title={draft.name}>
                {draft.name}
              </span>
            </span>
          )}
          <button class="at-x" title={t("移除")} onClick={() => props.onRemove(index)}>
            <Icon name="x" />
          </button>
        </div>
      ))}
    </div>
  );
}

/** 看大图：盖住整页，点一下或按 Esc 关掉。 */
export function Zoom(props: { url: string; onClose: () => void }) {
  return (
    <Cover onClose={props.onClose}>
      <img src={props.url} alt="" />
    </Cover>
  );
}

function Cover(props: { onClose: () => void; onTurn?: (step: 1 | -1) => void; children: ComponentChildren }) {
  const now = useRef(props);
  now.current = props;
  const down = useRef<number | null>(null);
  // 滑过去的那一下不算点
  const slid = useRef(false);
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      const { onClose, onTurn } = now.current;
      if (event.key === "Escape") onClose();
      else if (onTurn && event.key === "ArrowLeft") onTurn(-1);
      else if (onTurn && event.key === "ArrowRight") onTurn(1);
      else return;
      event.preventDefault();
      event.stopPropagation();
    };
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, []);
  return (
    <div
      class="zoom"
      onClick={() => !slid.current && props.onClose()}
      onTouchStart={(event) => {
        slid.current = false;
        down.current = event.touches.length === 1 ? event.touches[0].clientX : null;
      }}
      onTouchEnd={(event) => {
        const gone = down.current === null ? 0 : event.changedTouches[0].clientX - down.current;
        down.current = null;
        if (Math.abs(gone) < 48) return;
        slid.current = true;
        props.onTurn?.(gone > 0 ? -1 : 1);
      }}
    >
      {props.children}
    </div>
  );
}

/** 对话里的几张图，从第 `at` 张看起；`of` 是取图时带上的（哪个对话）。 */
export interface Shown {
  of: object;
  images: ImageRef[];
  at: number;
}

/** 取对话里的一张图，返回它的地址（用完要 `revokeObjectURL`）。 */
export async function fetchImage(of: object, image: string): Promise<string> {
  const conn = connection();
  if (!conn) throw new Error(t("主机未连接"));
  const { result, payload } = await conn.fetch<{ mime: string }>("chat.image", { ...of, image });
  return URL.createObjectURL(new Blob([payload as BlobPart], { type: result.mime }));
}

/** 看对话里的大图：左右键、两边的箭头、手指滑动换一张。 */
export function Gallery(props: Shown & { onClose: () => void }) {
  const { images } = props;
  const [at, setAt] = useState(props.at);
  // 取来的地址，取不到的是空串
  const [urls, setUrls] = useState<Record<string, string>>({});
  const asked = useRef(new Set<string>());
  const made = useRef<string[]>([]);
  const gone = useRef(false);
  useEffect(
    () => () => {
      gone.current = true;
      made.current.forEach((url) => URL.revokeObjectURL(url));
    },
    [],
  );
  useEffect(() => {
    // 前后两张先取着
    for (const image of [images[at], images[at + 1], images[at - 1]]) {
      if (!image || asked.current.has(image.id)) continue;
      asked.current.add(image.id);
      const put = (url: string) => setUrls((old) => ({ ...old, [image.id]: url }));
      void fetchImage(props.of, image.id).then(
        (url) => {
          if (gone.current) return URL.revokeObjectURL(url);
          made.current.push(url);
          put(url);
        },
        () => !gone.current && put(""),
      );
    }
  }, [at]);
  const turn = (step: 1 | -1) => setAt((at) => Math.min(Math.max(at + step, 0), images.length - 1));
  const arrow = (step: 1 | -1) => (
    <button
      class={`zoom-go ${step > 0 ? "next" : "prev"}`}
      title={step > 0 ? t("下一张") : t("上一张")}
      onClick={(event) => {
        event.stopPropagation();
        turn(step);
      }}
    >
      <Icon name={step > 0 ? "right" : "left"} />
    </button>
  );
  const url = urls[images[at].id];
  return (
    <Cover onClose={props.onClose} onTurn={turn}>
      {url ? <img src={url} alt={images[at].name} /> : url === "" ? <span class="zoom-no">{t("图片无法显示")}</span> : <i class="spin" />}
      {at > 0 && arrow(-1)}
      {at + 1 < images.length && arrow(1)}
      {images.length > 1 && (
        <span class="zoom-at">
          {at + 1} / {images.length}
        </span>
      )}
    </Cover>
  );
}
