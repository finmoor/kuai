// 待办：标题栏里的一个页面，会话、文件、仓库、消息、网址菜单里的「添加待办…」，对话输入框里的 `/todo 买菜`，快速打开里
// 的「打开待办」「清空已完成的待办…」。
"use strict";

const path = require("node:path");

const { askUser, codes, fail, load, pages, save, serve } = require("./kuai.js");
const { List, repoOf, tidy, when } = require("./list.js");

/** 左栏里不是仓库的两项 */
const ALL = "all";
const LOOSE = "loose";

const list = new List(load("list.json", []));
let kept = JSON.stringify(list.items);

/** 存下。存不了的退回原来的样子：报了错的不能过一会儿又冒出来。 */
function store() {
  try {
    save("list.json", list.items);
    kept = JSON.stringify(list.items);
  } catch (err) {
    list.items = JSON.parse(kept);
    throw err;
  }
}

const english = (by) => by?.lang === "en";
const field = (en, more = {}) => ({
  id: "text",
  label: en ? "To-do" : "事项",
  required: true,
  ...more,
});

/** 清空之前问的 */
const clearing = (n, en) => ({
  title: en ? "Clear completed to-dos?" : "清空已完成的待办？",
  text: en ? `${n} will be deleted. This cannot be undone.` : `将删除 ${n} 项，此操作无法撤销。`,
  button: en ? "Clear" : "清空",
});

/** 从哪加的：仓库、会话、文件。 */
function origin(one, en, named) {
  const { kind, name } = one.from ?? {};
  const from = kind === "session" ? `${en ? "Session" : "会话"} · ${name}` : kind === "file" ? name : "";
  return [named ? path.basename(one.repo) : "", from].filter(Boolean).join(" · ") || (en ? "Added manually" : "手动添加");
}

function show(view) {
  const now = Date.now();
  if (list.expire(now)) store();
  const en = english(view.by);
  const repos = list.repos();
  // 选着的仓库没有待办了：回到全部
  if (view.item !== LOOSE && !repos.some(({ repo }) => repo === view.item)) view.item = ALL;
  const mine = list.items.filter((one) => view.item === ALL || one.repo === (view.item === LOOSE ? "" : view.item));
  const left = mine.filter((one) => !one.done);
  const done = mine.filter((one) => one.done).sort((a, b) => b.done - a.done);
  const count = (all) => String(all.filter((one) => !one.done).length);

  const blocks = [{ id: "add", kind: "form", fields: [field(en, { example: en ? "Renew the signing certificate" : "更新签名证书" })], submit: en ? "Add" : "添加" }];
  const heads = [{ name: en ? "To-do" : "事项" }, { name: en ? "From" : "来自" }];
  blocks.push({
    id: "left",
    kind: "group",
    title: en ? "Open" : "未完成",
    blocks: left.length
      ? [
          {
            kind: "table",
            columns: [...heads, { name: en ? "Added" : "添加时间" }],
            rows: left.map((one) => ({
              id: one.id,
              cells: [one.text, origin(one, en, view.item === ALL), when(one.at, now, en)],
              buttons: [
                { id: "done", text: en ? "Complete" : "完成" },
                { id: "edit", text: en ? "Edit" : "修改" },
              ],
            })),
          },
        ]
      : [{ kind: "text", text: en ? "No to-dos" : "暂无待办" }],
  });
  if (done.length) {
    blocks.push({
      id: "done",
      kind: "group",
      title: `${en ? "Completed" : "已完成"} · ${done.length}`,
      open: false,
      blocks: [
        {
          kind: "table",
          columns: [...heads, { name: en ? "Completed" : "完成时间" }],
          rows: done.map((one) => ({
            id: one.id,
            cells: [one.text, origin(one, en, view.item === ALL), when(one.done, now, en)],
            buttons: [
              { id: "undo", text: en ? "Reopen" : "恢复" },
              { id: "drop", text: en ? "Delete" : "删除" },
            ],
          })),
        },
        {
          kind: "buttons",
          buttons: [
            {
              id: "clear",
              text: en ? "Clear completed" : "清空已完成",
              style: "danger",
              confirm: clearing(done.length, en),
            },
          ],
        },
      ],
    });
  }

  const loose = list.items.filter((one) => !one.repo);
  return {
    item: view.item,
    side: repos.length
      ? [
          { id: ALL, text: en ? "All" : "全部", detail: count(list.items) },
          ...(loose.length ? [{ id: LOOSE, text: en ? "No repository" : "未关联仓库", detail: count(loose) }] : []),
          ...repos.map(({ repo, name, left }) => ({ id: repo, text: name, detail: String(left), icon: "folder-git-2", group: en ? "Repositories" : "仓库" })),
        ]
      : [],
    blocks,
  };
}

function known(id) {
  const one = list.find(id);
  if (!one) throw fail("此待办已被删除", { code: codes.MISSING, en: "This to-do has been deleted" });
  return one;
}

const board = pages({
  todo: {
    show,
    // 时间写的是「昨天」：隔一阵重写
    every: 60000,
    actions: {
      add: ({ values }, view) => {
        const repo = [ALL, LOOSE].includes(view.item) ? "" : view.item;
        if (list.add({ text: String(values.text ?? ""), repo }, Date.now())) store();
      },
      done: ({ item }) => {
        known(item).done = Date.now();
        store();
      },
      undo: ({ item }) => {
        known(item).done = 0;
        store();
      },
      drop: ({ item }) => {
        if (list.remove((one) => one.id === item)) store();
      },
      async edit({ item, by }) {
        const en = english(by);
        const { text } = await askUser(by, {
          title: en ? "Edit to-do" : "修改待办",
          fields: [field(en)],
          values: { text: known(item).text },
          confirm: en ? "Save" : "保存",
        });
        // 等他填的时候可能被别处删了
        known(item).text = tidy(text);
        store();
      },
      clear: (_, view) => {
        const mine = (one) => view.item === ALL || one.repo === (view.item === LOOSE ? "" : view.item);
        if (list.remove((one) => one.done && mine(one))) store();
      },
    },
  },
});

/** 问一句，记下是从哪加的。从消息、网址加的先填上它；`/todo` 后面写了字的不用问。 */
async function add({ target, by }) {
  const en = english(by);
  const given = target.kind === "input" ? target.text : "";
  const { text } = given
    ? { text: given }
    : await askUser(by, {
        title: en ? "Add to-do" : "添加待办",
        fields: [field(en)],
        values: { text: { message: tidy(target.text ?? ""), link: target.url }[target.kind] ?? "" },
        confirm: en ? "Add" : "添加",
      });
  const file = target.kind === "file";
  const repo = repoOf(file ? path.dirname(target.path) : target.path);
  const line = target.line ? `:${target.line}` : "";
  const from = file
    ? { kind: "file", name: path.relative(repo || path.dirname(target.path), target.path) + line }
    : target.session
      ? { kind: "session", name: target.name }
      : null;
  if (!list.add({ text, repo, from }, Date.now())) return {};
  store();
  await board.refresh();
  return { message: en ? "To-do added" : "已添加待办" };
}

async function clear({ by }) {
  const en = english(by);
  const n = list.items.filter((one) => one.done).length;
  if (!n) return { message: en ? "No completed to-dos" : "没有已完成的待办" };
  const { title, text, button } = clearing(n, en);
  await askUser(by, { title, text, confirm: button });
  list.remove((one) => one.done);
  store();
  await board.refresh();
  return { message: en ? "Completed to-dos cleared" : "已清空" };
}

const commands = { add, note: add, clear, open: () => ({ open: { page: "todo/todo" } }) };
serve({ ...board.methods, "command.run": (asked) => commands[asked.command](asked) }, { on: board.on });
