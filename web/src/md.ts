// Markdown 排成 HTML：marked 排，DOMPurify 滤掉脚本、事件这些。回答是程序写的，当不可信的内容对待。
import DOMPurify from "dompurify";
import { marked } from "marked";

marked.setOptions({ gfm: true, breaks: false });

DOMPurify.addHook("afterSanitizeAttributes", (node) => {
  if (node instanceof HTMLAnchorElement) {
    // 链接都在新标签页开，不把这一页交给对方
    node.target = "_blank";
    node.rel = "noopener noreferrer";
  }
  if (node instanceof HTMLImageElement) {
    // 回答里的外链图不自动加载（会把访问记录漏给外面）
    const source = node.getAttribute("src") ?? "";
    if (!source.startsWith("data:") && !source.startsWith("blob:")) {
      const link = document.createElement("a");
      link.href = source;
      link.textContent = node.alt || source;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      node.replaceWith(link);
    }
  }
});

const cache = new Map<string, string>();

export function markdown(text: string): string {
  const known = cache.get(text);
  if (known !== undefined) return known;
  const html = DOMPurify.sanitize(marked.parse(text, { async: false }), {
    USE_PROFILES: { html: true },
    FORBID_TAGS: ["style", "form", "input", "button", "textarea", "select", "iframe"],
  });
  // 正在写的回答每来几个字就重排一次：只记最近的，免得越攒越多
  if (cache.size > 400) cache.clear();
  cache.set(text, html);
  return html;
}
