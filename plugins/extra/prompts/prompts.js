// 提示词的数据：增删改、按名称找、要填的几处。不碰协议。
"use strict";

const crypto = require("node:crypto");

/** 要填的一处：`{{语言}}`，带默认值的 `{{语言=中文}}`。`\{{` 是原样的 `{{`；`${{ … }}` 是 GitHub Actions 的，也不算。 */
const BLANK = /\\\{\{|(?<!\$)\{\{\s*([^{}=\n]+?)\s*(?:=\s*([^{}\n]*?)\s*)?\}\}/g;
/** 最多几处：Kuai 的表单一次放得下这么多格 */
const MOST = 20;

const same = (a, b) => a.trim().toLowerCase() === b.trim().toLowerCase();

/** 要填的几处，先出现的在前；同名的填一次。 */
function blanks(text) {
  const found = new Map();
  for (const [, name, value = ""] of text.matchAll(BLANK)) {
    if (name && !found.get(name)) found.set(name, value);
  }
  return [...found].map(([name, value]) => ({ name, value }));
}

/** 填好了的样子；`values` 是名称 → 填的。 */
const fill = (text, values) => text.replace(BLANK, (_, name) => (name ? (values[name] ?? "") : "{{"));

/** 一段现成的文字存成提示词：里面的 `{{…}}` 是它自己的，不是要填的。 */
const literal = (text) => text.replace(BLANK, (one, name) => (name ? `\\${one}` : one));

/** `items`：`[{id, name, text, used}]`，`used` 是插入过几次。 */
class Prompts {
  constructor(items = []) {
    this.items = items.filter((one) => one?.id && one.name && one.text);
  }

  /** 用得多的在前，一样多的照名称。 */
  sorted() {
    return [...this.items].sort((a, b) => b.used - a.used || a.name.localeCompare(b.name));
  }

  find(id) {
    return this.items.find((one) => one.id === id);
  }

  /** 别的提示词已经叫这个名称。 */
  taken(name, id) {
    return this.items.some((one) => one.id !== id && same(one.name, name));
  }

  /** 新加的不带 `id`。 */
  put({ id, name, text }) {
    const was = this.find(id);
    if (was) Object.assign(was, { name: name.trim(), text });
    else this.items.push({ id: crypto.randomUUID(), name: name.trim(), text, used: 0 });
  }

  remove(id) {
    this.items = this.items.filter((one) => one.id !== id);
  }

  /** 输入框里打的 `query` 说的是哪几个：名称一样的只有它，不然是名称里有它的。 */
  match(query) {
    const all = this.sorted();
    const exact = all.filter((one) => same(one.name, query));
    return exact.length ? exact : all.filter((one) => one.name.toLowerCase().includes(query.trim().toLowerCase()));
  }
}

module.exports = { MOST, Prompts, blanks, fill, literal };
