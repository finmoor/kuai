// Markdown 排成 HTML：marked 排，DOMPurify 滤掉脚本、事件这些。回答是程序写的，当不可信的内容对待。
import DOMPurify from "dompurify";
import { marked } from "marked";

marked.use({
  gfm: true,
  breaks: false,
  renderer: {
    // 任务列表的勾选框：`<input>` 会被滤掉，写成字（同手机版）
    checkbox: ({ checked }) => `<span data-check="${checked ? "done" : ""}">${checked ? "☑" : "☐"}</span> `,
  },
});

DOMPurify.addHook("afterSanitizeAttributes", (node) => {
  if (node instanceof HTMLAnchorElement) {
    // 链接都在新标签页开，不把这一页交给对方
    node.target = "_blank";
    node.rel = "noopener noreferrer";
    // 插件加的（`kuai:r:插件/编号:…`）：停在上面写是哪个插件
    const rule = /^kuai:r:([^/:]+)/.exec(node.getAttribute("href") ?? "");
    if (rule) node.title = named(rule[1]);
  }
  if (node instanceof HTMLImageElement) {
    // 回答里的外链图不自动加载（会把访问记录漏给外面）
    const source = node.getAttribute("src") ?? "";
    if (local && source && !/^([a-z][a-z0-9+.-]*:|\/\/)/i.test(source)) {
      // 仓库里的图片（文件页的预览）：地址先收着，由界面读出来再填
      node.setAttribute("data-src", source);
      node.removeAttribute("src");
    } else if (local && /^https?:\/\//i.test(source.trim())) {
      // 仓库里的文件（同电脑版）：网址上的图片照常显示，不带来源页
      node.setAttribute("referrerpolicy", "no-referrer");
    } else if (!source.startsWith("data:") && !source.startsWith("blob:")) {
      const link = document.createElement("a");
      link.href = source;
      link.textContent = node.alt || source;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      node.replaceWith(link);
    }
  }
});

/** 地址里的插件名；写坏的转义原样给。 */
function named(text: string): string {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

// 同 DOMPurify 默认的，多认 `kuai:`（核心把回复里在的路径改写成的链接，点了由对话页处理）
const ALLOWED_URI = /^(?:(?:(?:f|ht)tps?|mailto|tel|callto|sms|cid|xmpp|matrix|kuai):|[^a-z]|[a-z+.\-]+(?:[^a-z+.\-:]|$))/i;

const cache = new Map<string, string>();
/** 正在排的是仓库里的文件：相对地址的图片留着（见上面的钩子） */
let local = false;

function clean(text: string): string {
  return DOMPurify.sanitize(marked.parse(text, { async: false }), {
    USE_PROFILES: { html: true },
    FORBID_TAGS: ["style", "form", "input", "button", "textarea", "select", "iframe", "dialog", "audio", "video", "picture", "source"],
    // 不让内容带样式、用界面的类名：能盖住整个页面。`srcset` 会绕过上面对图片的处理
    FORBID_ATTR: ["style", "class", "id", "srcset", "background"],
    ALLOWED_URI_REGEXP: ALLOWED_URI,
  });
}

/** 仓库里的 Markdown 文件：相对地址的图片变成 `<img data-src>`，别的同 [`markdown`]。 */
export function markdownFile(text: string): string {
  local = true;
  try {
    return clean(text);
  } finally {
    local = false;
  }
}

export function markdown(text: string): string {
  const known = cache.get(text);
  if (known !== undefined) return known;
  const html = clean(text);
  // 正在写的回答每来几个字就重排一次：只记最近的，免得越攒越多
  if (cache.size > 400) cache.clear();
  cache.set(text, html);
  return html;
}
