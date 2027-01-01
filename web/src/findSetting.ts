// 搜索设置（同电脑版，清单在核心 fr_front::find_setting）：设置左栏的搜索框、标题栏的快速打开用同一份；点了到那一页，把那
// 一行滚到看得见、闪一下。
import { setting_every, setting_find } from "./core/fr_web";
import { OWN, SHARED } from "./sections";
import { can, go, handshake, via } from "./state";
import { shared } from "./sync";

export interface Found {
  page: string;
  name: string;
  /** 在哪一页；一整页的是空的 */
  at: string;
  /** 点亮页上写着什么的；一整页的是空的 */
  mark: string;
  /** 别的叫法，不显示 */
  words: string;
  /** 只在这台主机上的 */
  host: boolean;
}

/** 设置自己的几页（Settings.tsx 的 `pages`）。 */
const MINE = ["general", "appearance", "terminal", "chat", "keys", "alerts", "power", "about"];

function scope(): string {
  const sections = [...SHARED.flat(), ...OWN].filter((row) => row.when?.() ?? true).map((row) => row.key);
  const pages = [...MINE, ...(can("pair") ? ["phones"] : []), ...sections];
  return JSON.stringify({ end: "web", pages, here: !via, windows: handshake()?.os === "windows", many: shared() });
}

export const findSettings = (query: string): Found[] => JSON.parse(setting_find(query, scope())) as Found[];
export const everySetting = (): Found[] => JSON.parse(setting_every(scope())) as Found[];

/** 到那一项。 */
export function openSetting(one: Found): void {
  go(`/${MINE.includes(one.page) || one.page === "phones" ? "settings" : "manage"}/${one.page}`);
  light(one.mark);
}

const plain = (text: string | null) => (text ?? "").trim().replace(/…$/, "");
/** 页上写着名称的几种地方 */
const NAMES = ".pf-name > b, .pf-h > span:first-child, .ly-fl, .pf-acts button";
/** 一行到哪为止 */
const ROWS = ".pf-line, .ly-fr, .pf-h, .pf-acts";
let turn = 0;

/** 页上的东西可能还在读：一直找到它画出来，最多十秒。有同名的一行时不亮组名。 */
function light(mark: string): void {
  const mine = ++turn;
  document.querySelector(".found-row")?.classList.remove("found-row");
  if (!mark) return;
  const until = performance.now() + 10_000;
  const look = () => {
    if (mine !== turn || performance.now() > until) return;
    const same = [...document.querySelectorAll<HTMLElement>(NAMES)].filter((one) => plain(one.textContent) === plain(mark));
    const name = same.find((one) => !one.closest(".pf-h")) ?? same[0];
    const row = name?.closest<HTMLElement>(ROWS);
    if (!row) return void requestAnimationFrame(look);
    const box = row.closest(".pf-scroll, .ly-form")?.getBoundingClientRect();
    const at = row.getBoundingClientRect();
    if (box && (at.top < box.top || at.bottom > box.bottom)) row.scrollIntoView({ block: "center" });
    void row.offsetWidth;
    row.classList.add("found-row");
    // 系统关了动画的没有 animationend
    setTimeout(() => mine === turn && row.classList.remove("found-row"), 2200);
  };
  requestAnimationFrame(look);
}
