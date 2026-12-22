// 网页放到另一个地址下面以后，里面写死的地址改成相对的。只改字，不联网。
//
// 上游的 `/a/b` 在这边是 `<随机的那段>/o/a/b`。放在哪一段下面，浏览器里看的和电脑上直接开的不一样，所以只写
// 相对地址：在 `/a/b` 这一页里，上游的根目录是 `../`。
"use strict";

/** 读一个地址；写坏的是 null。 */
function parse(text, base) {
  try {
    return new URL(text, base);
  } catch {
    return null;
  }
}

/** 上游的路径 `path`（`/a/b?c`）那一页里，上游的根目录怎么写：`/`、`/x` 是 `./`，`/a/b` 是 `../`。 */
function up(path) {
  return "../".repeat(path.split(/[?#]/)[0].split("/").length - 2) || "./";
}

/** 一个地址换成相对的；不是上游的、本来就相对的原样。`root` 是 `up` 给的，`origin` 是上游的来源。 */
function relative(address, root, origin) {
  const text = address.trim();
  const plain = origin.replace(/^https?:/, "");
  for (const start of [origin, plain]) {
    if (text === start) return root;
    if (text.startsWith(`${start}/`)) return root + text.slice(start.length + 1);
  }
  return text.startsWith("/") && !text.startsWith("//") ? root + text.slice(1) : address;
}

/** `srcset`：逗号隔开的几个地址。 */
const set = (text, root, origin) =>
  text
    .split(/,\s+/)
    .map((one) => one.trim().replace(/^\S+/, (address) => relative(address, root, origin)))
    .join(", ");

function css(text, root, origin) {
  return text
    .replace(/(\burl\(\s*)(["']?)([^"')\s]+)\2/gi, (_, open, quote, address) => `${open}${quote}${relative(address, root, origin)}${quote}`)
    .replace(/(@import\s+)(["'])([^"']+)\2/gi, (_, open, quote, address) => `${open}${quote}${relative(address, root, origin)}${quote}`);
}

/** 脚本里只改模块的导入：别的由插进网页的 `patch` 在用的时候改。 */
function js(text, root) {
  return text.replace(/(\bfrom\s*|\bimport\s*\(?\s*)(["'])\/(?!\/)/g, (_, open, quote) => `${open}${quote}${root}`);
}

/**
 * 插进网页最前面的一段。它的源码原样写进网页，网页是什么编码不一定，所以里面只能有 ASCII，说明都写在这里：
 *
 * - `fix`：脚本里现拼的地址（`fetch("/api")`、`new WebSocket(…)`、后来放上去的图片）用到的时候改过来。
 * - `document.cookie`：网页在沙盒里没有 Cookie，都由插件收着（`cookies.js`）。给它脚本能看的那几个，它写的
 *   交给插件。
 * - `localStorage`、`sessionStorage`：沙盒里一碰就报错，换成只在内存里的，刷新就没了。
 * - 沙盒里不让改地址（`pushState`）：不管它，页面照样能用。
 */
function patch(root, origin, cookies) {
  const run = (root, origin, cookies) => {
    const base = new URL(root, location.href);
    const fix = (address) => {
      let url;
      try {
        url = new URL(address, document.baseURI);
      } catch {
        return address;
      }
      const from = `${url.protocol.replace(/^ws/, "http")}//${url.host}`;
      if (from === base.origin && url.pathname.startsWith(base.pathname)) return address;
      if (from !== base.origin && from !== origin) return address;
      const moved = new URL(base.pathname + url.pathname.slice(1) + url.search + url.hash, base);
      if (/^ws/.test(url.protocol)) moved.protocol = base.protocol.replace(/^http/, "ws");
      return moved.href;
    };

    const { fetch } = window;
    window.fetch = (what, more) => fetch(what instanceof Request ? new Request(fix(what.url), what) : fix(what), more);
    const { open } = XMLHttpRequest.prototype;
    XMLHttpRequest.prototype.open = function (method, address, ...rest) {
      return open.call(this, method, fix(address), ...rest);
    };
    for (const name of ["WebSocket", "EventSource", "Worker"]) {
      const Kind = window[name];
      if (Kind) window[name] = new Proxy(Kind, { construct: (_, [address, ...rest]) => new Kind(fix(address), ...rest) });
    }
    for (const name of ["pushState", "replaceState"]) {
      const move = history[name];
      history[name] = function (state, title, address) {
        try {
          return move.call(this, state, title, address == null ? address : fix(address));
        } catch {}
      };
    }

    const jar = new Map(cookies);
    Object.defineProperty(document, "cookie", {
      configurable: true,
      get: () => [...jar].map((pair) => pair.join("=")).join("; "),
      set(text) {
        const found = /^\s*([^=;]+)=([^;]*)/.exec(text);
        if (!found) return;
        const gone = /;\s*max-age=(0|-)/i.test(text) || Date.parse(/;\s*expires=([^;]+)/i.exec(text)?.[1] ?? "") < Date.now();
        if (gone) jar.delete(found[1]);
        else jar.set(found[1], found[2]);
        fetch(new URL("../cookie", base), { method: "POST", body: text, keepalive: true }).catch(() => {});
      },
    });
    for (const name of ["localStorage", "sessionStorage"]) {
      try {
        window[name].length;
      } catch {
        const all = new Map();
        const shelf = {
          getItem: (key) => all.get(String(key)) ?? null,
          setItem: (key, value) => void all.set(String(key), String(value)),
          removeItem: (key) => void all.delete(String(key)),
          clear: () => all.clear(),
          key: (at) => [...all.keys()][at] ?? null,
        };
        const value = new Proxy(shelf, {
          get: (_, key) => (key === "length" ? all.size : (shelf[key] ?? all.get(String(key)))),
          set: (_, key, value) => (all.set(String(key), String(value)), true),
        });
        Object.defineProperty(window, name, { configurable: true, value });
      }
    }

    const names = ["src", "href", "action", "poster"];
    const mend = (node) => {
      if (node.nodeType !== 1) return;
      for (const one of [node, ...node.querySelectorAll("[src],[href],[action],[poster]")]) {
        for (const name of names) {
          const now = one.getAttribute(name);
          if (now && /^(\/(?!\/)|https?:)/i.test(now) && fix(now) !== now) one.setAttribute(name, fix(now));
        }
      }
    };
    new MutationObserver((all) => {
      for (const one of all) one.type === "attributes" ? mend(one.target) : one.addedNodes.forEach(mend);
    }).observe(document, { subtree: true, childList: true, attributes: true, attributeFilter: names });
  };
  // 放在 <script> 里：不能提前收尾，不能有 ASCII 以外的字
  const say = (value) => JSON.stringify(value).replace(/[<\u007f-\uffff]/g, (c) => `\\u${c.charCodeAt(0).toString(16).padStart(4, "0")}`);
  return `<script>(${run})(${say(root)},${say(origin)},${say(cookies)})</script>`;
}

/** 一页。`path` 是它在上游的路径，`cookies` 是脚本能看的那几个：`[[名字, 值]]`。 */
function html(text, path, origin, cookies = []) {
  const here = up(path);
  // 写了 <base> 的，别的地址从它那里算起
  const href = /<base\b[^>]*\shref\s*=\s*["']?([^"'>\s]+)/i.exec(text)?.[1];
  const base = href && parse(href, origin + path);
  const root = base ? up(base.pathname) : here;
  const fixed = text
    .replace(/<base\b[^>]*>/gi, (tag) => tag.replace(/(\shref\s*=\s*["']?)([^"'>\s]+)/i, (_, open, address) => `${open}\0${relative(address, here, origin)}`))
    .replace(/(\s(?:src|href|action|formaction|poster|data-src)\s*=\s*)(?:(["'])(.*?)\2|([^\s"'>]+))/gis, (_, open, quote = "", quoted, bare) => {
      return `${open}${quote}${relative(quoted ?? bare, root, origin)}${quote}`;
    })
    .replaceAll("\0", "")
    .replace(/(\ssrcset\s*=\s*)(["'])(.*?)\2/gis, (_, open, quote, all) => `${open}${quote}${set(all, root, origin)}${quote}`)
    .replace(/(<style\b[^>]*>)(.*?)(<\/style>)/gis, (_, open, inside, close) => open + css(inside, root, origin) + close)
    .replace(/(<script\b[^>]*\stype\s*=\s*["']?module["']?[^>]*>)(.*?)(<\/script>)/gis, (_, open, inside, close) => open + js(inside, root) + close)
    .replace(/(<meta\b[^>]*http-equiv\s*=\s*["']?refresh["']?[^>]*url=)([^"'>\s]+)/gi, (_, open, address) => open + relative(address, root, origin))
    // 改过的内容校验和对不上；网页自己写的 CSP 不许插进来的那段
    .replace(/<meta\b[^>]*http-equiv\s*=\s*["']?content-security-policy["']?[^>]*>/gi, "")
    .replace(/\sintegrity\s*=\s*(["']).*?\1/gi, "");
  const head = /<head\b[^>]*>/i.exec(fixed) ?? /<html\b[^>]*>/i.exec(fixed) ?? /^\s*<!doctype[^>]*>/i.exec(fixed);
  const at = head ? head.index + head[0].length : 0;
  return fixed.slice(0, at) + patch(here, origin, cookies) + fixed.slice(at);
}

module.exports = { css, html, js, parse, relative, up };
