// 压缩包里有什么：一棵树。名字、链接在这里查一遍，走不到压缩包外面。
"use strict";

/** 找一次最多跟这么多个链接：指来指去的不会转不出来，套着套着变多的也停得下。 */
const LINKS = 1000;
/** 链接里再有链接，最多这么多层。 */
const DEEP = 40;

/** 名字里的字：UTF-8；不是的照国标认（Windows 上旧的压缩软件写的中文）。 */
function text(bytes) {
  for (const encoding of ["utf-8", "gb18030"]) {
    try {
      return new TextDecoder(encoding, { fatal: true }).decode(bytes);
    } catch {
      // 换下一种
    }
  }
  return bytes.toString("latin1");
}

/** 路径 → 一段段名字，`.`、空的去掉。带 `..`、控制字符的不要，回 null。 */
function parts(path) {
  const names = path.split("/").filter((name) => name && name !== ".");
  return names.some((name) => name === ".." || /[\u0000-\u001f\u007f]/.test(name)) ? null : names;
}

class Tree {
  constructor() {
    this.root = { name: "", mtime: 0, mode: 0, children: new Map() };
  }

  /**
   * 放进一项。`node`：`dir` 是目录；`link` 是链接指向哪；别的（`size`、`mtime`、`mode` 和读它要的）原样留着。
   * 同一个名字有两份的，后面的算数，和解压出来一样。
   */
  put(path, { dir, ...node }) {
    const names = parts(path);
    if (!names?.length) return;
    const name = names.pop();
    let at = this.root;
    for (const step of names) {
      let next = at.children.get(step);
      if (!next?.children) {
        // 没单独写着的目录
        next = { name: step, mtime: node.mtime, mode: 0, children: new Map(), parent: at };
        at.children.set(step, next);
      }
      at = next;
    }
    const children = dir ? (at.children.get(name)?.children ?? new Map()) : undefined;
    const made = { ...node, name, parent: at, ...(children ? { children, size: 0 } : {}) };
    for (const child of children?.values() ?? []) child.parent = made;
    at.children.set(name, made);
  }

  /** 走到 `path`。`last`：最后一段是链接时跟过去。没有是 undefined。 */
  find(path, last = true) {
    return this.#walk(this.root, path, last, 0, { left: LINKS });
  }

  /** 链接最后指向的；不在压缩包里的是 undefined。不是链接的是它自己。 */
  real(node) {
    return this.#follow(node, 0, { left: LINKS });
  }

  /** `links`：这一次还能跟几个链接。 */
  #follow(node, deep, links) {
    if (node.link === undefined) return node;
    links.left -= 1;
    // 指到绝对路径的是压缩包外面
    if (links.left < 0 || deep >= DEEP || node.link.startsWith("/")) return undefined;
    return this.#walk(node.hard ? this.root : node.parent, node.link, true, deep + 1, links);
  }

  #walk(from, path, last, deep, links) {
    const names = path.split("/").filter((name) => name && name !== ".");
    let at = from;
    for (const [n, name] of names.entries()) {
      at = name === ".." ? at.parent : at.children?.get(name);
      if (at && (last || n + 1 < names.length)) at = this.#follow(at, deep, links);
      if (!at) return undefined;
    }
    return at;
  }
}

module.exports = { Tree, text };
