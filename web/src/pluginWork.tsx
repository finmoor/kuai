// 叫插件做一件事（菜单里的命令、页面里的按钮和表单）：做得久的在右下角出一张卡片，写做到哪了、能取消；做完照它回
// 的复制、打开网址、跳过去、提示一句。
import { signal } from "@preact/signals";
import { outcome_note, plugin_progress } from "./core/fr_web";
import { ApiError, type Conn, Disconnected } from "./conn";
import { appendDraft } from "./chatDrafts";
import { away, openUrl } from "./hostUrl";
import { t, tf } from "./i18n";
import { openPath } from "./openPath";
import { call, connection, go, pluginAsks, pluginUrl, route, rowOf } from "./state";
import { showsTalk } from "./termPrefs";
import { fail, reason, say } from "./ui";

/** 插件回的（同核心 `plugins::Outcome`）。 */
export interface Outcome {
  message?: string;
  url?: string;
  copy?: string;
  /** 往这个会话的输入框里插一段字 */
  insert?: { session: string; text: string };
  open?: { session?: string; file?: string; page?: string };
  /** 表单不收：字段的编号 → 原因 */
  errors?: Record<string, string>;
}

/** 做到哪了（同公用层 `ViewProgress`）；`percent` 是 null 的不知道一共多少。 */
export interface ViewProgress {
  text: string;
  count: string;
  percent: number | null;
}

interface Work {
  id: number;
  name: string;
  plugin: string;
  /** 发出去的请求：插件问人时照它对上 */
  conn: Conn;
  request: number;
  progress: ViewProgress | null;
  stop: () => void;
}

const works = signal<Work[]>([]);
let seq = 0;
/** 做了这么久（毫秒）还没完的才出卡片 */
const SLOW = 800;

/** 卡片、提示的标题：菜单、按钮上表示还要填的「…」不带。 */
const titled = (name: string) => name.replace(/…$/, "");

/** 「name」没做成。 */
export const failedWork = (name: string, err: unknown) =>
  say({ title: tf("「{name}」失败", { name: titled(name) }), text: reason(err) });

/** 叫插件 `plugin` 做 `name`：回它的结果；取消了的是 null，出错的抛出。 */
export async function pluginWork<T>(work: { name: string; plugin: string }, method: string, params: object): Promise<T | null> {
  const live = connection();
  if (!live) throw new Disconnected();
  const id = ++seq;
  let progress: ViewProgress | null = null;
  let shown = false;
  const stream = live.stream(method, { ...params, progress: true }, (head) => {
    progress = JSON.parse(plugin_progress(JSON.stringify((head.result as { progress: unknown }).progress))) as ViewProgress;
    if (shown) draw();
  });
  const draw = () => {
    shown = true;
    const card: Work = { id, name: titled(work.name), plugin: work.plugin, conn: live, request: stream.id, progress, stop: stream.cancel };
    const rest = works.value.filter((one) => one.id !== id);
    works.value = [...rest, card].sort((a, b) => a.id - b.id);
  };
  const timer = window.setTimeout(draw, SLOW);
  try {
    return (await stream.done).head.result as T;
  } catch (err) {
    if (err instanceof ApiError && err.code === "cancelled") return null;
    throw err;
  } finally {
    window.clearTimeout(timer);
    if (shown) works.value = works.value.filter((one) => one.id !== id);
  }
}

/** 一条进度：左边写在做什么，右边写几分之几，下面是条；不知道一共多少的只转。 */
export function Progress(props: { progress: ViewProgress }) {
  const { text, count, percent } = props.progress;
  return (
    <div class="pgoing">
      <div class="pgoing-t">
        {percent === null && <i class="spin sm" />}
        <span title={text}>{text}</span>
        {count && <i class="n">{count}</i>}
      </div>
      {percent !== null && (
        <div class="pgoing-b" role="progressbar" aria-valuenow={Math.round(percent)} aria-valuemin={0} aria-valuemax={100}>
          <i style={{ width: `${percent}%` }} />
        </div>
      )}
    </div>
  );
}

export function PluginWorks() {
  // 正等着人填的：对话框里就能取消，不另出卡片
  const asked = (work: Work) => pluginAsks.value.some((ask) => ask.conn === work.conn && ask.request === work.request);
  const shown = works.value.filter((work) => !asked(work));
  if (shown.length === 0) return null;
  return (
    <div class="pworks">
      {shown.map((work) => (
        <div key={work.id} class="pwork" role="status">
          <header>
            <b title={work.name}>{work.name}</b>
            <small>{work.plugin}</small>
            <button class="btn sm" onClick={work.stop}>
              {t("取消")}
            </button>
          </header>
          <Progress progress={work.progress ?? { text: t("正在执行…"), count: "", percent: null }} />
        </div>
      ))}
    </div>
  );
}

/** 打开插件说的那个会话；已经结束的说一声，不跳过去。 */
export function openSession(id: string): void {
  if (rowOf(id)) go(`/s/${encodeURIComponent(id)}`);
  else fail(t("会话已结束"));
}

/** 往会话的输入框里插一段字：显示着对话的接在草稿后面，别的由 kuaid 插进终端。不在眼前的先切过去（插件另说了
 *  去哪的，`stay`，不切）。 */
async function insertText({ session, text }: { session: string; text: string }, stay: boolean): Promise<void> {
  const row = rowOf(session);
  const at = route.value;
  if (row && !stay && !(at.page === "session" && at.id === session)) openSession(session);
  if (row?.talk && showsTalk(row)) appendDraft(session, text);
  else await call("session.insert", { term: session, text });
}

/** 照插件回的做：`name` 是做了什么（提示的标题）。`errors` 由表单自己写，不归这里。 */
export async function settle(done: Outcome, name: string): Promise<void> {
  const title = titled(name);
  let text = outcome_note(JSON.stringify(done));
  if (done.copy) {
    try {
      await navigator.clipboard.writeText(done.copy);
    } catch {
      // 不在前台、不是安全连接：给个按钮，点了再复制
      const copy = done.copy;
      say({ title, text: done.message ?? "", info: true, action: { label: t("复制"), run: () => void navigator.clipboard?.writeText(copy) } });
      text = "";
    }
  }
  if (done.insert) insertText(done.insert, !!done.open).catch((err) => fail(reason(err)));
  if (done.open?.session) openSession(done.open.session);
  else if (done.open?.file) openPath(done.open.file, { dir: false }).catch((err) => fail(reason(err)));
  else if (done.open?.page) go(pluginUrl(done.open.page));
  if (done.url) {
    const url = done.url;
    if (away(url)) {
      const only = tf("此地址只能在主机上打开：{url}", { url });
      return say({ title, text: text ? `${text}\n${only}` : only, info: true, action: { label: t("复制"), run: () => void navigator.clipboard?.writeText(url) } });
    }
    // 做得久了，浏览器不再当成是点出来的，会拦下新窗口：改成给按钮
    if (navigator.userActivation?.isActive === false) return say({ title, text: text || url, info: true, action: { label: t("打开"), run: () => openUrl(url) } });
    openUrl(url);
  }
  if (text) say({ title, text, info: true });
}
