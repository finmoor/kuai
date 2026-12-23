// 打开网址。主机自己的地址（`http://localhost:3000` 这些）只有浏览器就在那台主机上才打得开，在别处的复制下来、
// 说一声。
import { t } from "./i18n";
import { via } from "./state";
import { fail } from "./ui";

/** 网址指到本机（localhost、127.0.0.1、0.0.0.0、::1，同核心 `term_link::loopback`）。 */
export function loopback(url: string): boolean {
  const found = /^https?:\/\/([^/?#@]*)(?:[/?#]|$)/i.exec(url.trim());
  if (!found) return false;
  const authority = found[1];
  const host = authority.startsWith("[") ? authority.slice(1, authority.indexOf("]")) : authority.replace(/:\d*$/, "");
  return ["localhost", "127.0.0.1", "0.0.0.0", "::1"].includes(host.toLowerCase());
}

/** 主机自己的地址，浏览器又不在那台主机上（看的是别的主机，或者不是从本机地址打开的网页）：打不开。 */
export const away = (url: string) => loopback(url) && (!!via || !loopback(location.href));

/** 在新标签页打开窗口看着的那台主机给的网址。`ssh`：是它上面的一个 SSH 会话里的，指到本机的是那台 SSH 主机。 */
export function openUrl(url: string, ssh = false): void {
  if (ssh && loopback(url)) {
    void navigator.clipboard?.writeText(url);
    fail(t("已复制 SSH 主机上的地址。请在「端口转发」中添加转发后打开。"));
    return;
  }
  if (away(url)) {
    void navigator.clipboard?.writeText(url);
    fail(t("此地址只能在主机上打开，已复制。"));
    return;
  }
  window.open(url, "_blank", "noopener,noreferrer");
}
