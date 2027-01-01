// Git 页记着的两个选择，各台共用（look.ts），浏览器里存一份：拉取前自动贮藏、切换分支前先贮藏。
import { type Signal, signal } from "@preact/signals";

const key = (name: string) => `kuai.git.${name}`;
const flag = (name: string) => signal(localStorage.getItem(key(name)) === "1");
const put = (one: Signal<boolean>, name: string, on: boolean) => {
  localStorage.setItem(key(name), on ? "1" : "0");
  one.value = on;
};

/** 拉取菜单里的「拉取前自动贮藏本地修改」 */
export const pullAutostash = flag("pull_autostash");
export const setPullAutostash = (on: boolean): void => put(pullAutostash, "pull_autostash", on);
/** 有改动时切换分支，上次选的是先贮藏 */
export const stashFirst = flag("stash_before_switch");
export const setStashFirst = (on: boolean): void => put(stashFirst, "stash_before_switch", on);
