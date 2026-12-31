import assert from "node:assert/strict";
import test from "node:test";
import { Slugs, tail } from "../src/repoSlug.ts";

const at = (path: string, name = path.split("/").pop()!) => ({ path, name });
const fresh = () => new Slugs([], () => {});

test("打开着的网址一直是那个仓库，加了、去掉了同名的也一样", () => {
  const slugs = fresh();
  const [one, two] = [at("/a/inventory"), at("/b/inventory")];
  assert.equal(slugs.pathOf([one], "inventory"), one.path);
  assert.equal(slugs.pathOf([one, two], "inventory"), one.path);
  assert.equal(slugs.pathOf([two], "inventory"), one.path);
  // 后来的那个写法不同，两个都找得回
  const other = slugs.slugOf([two], two);
  assert.notEqual(other, "inventory");
  assert.equal(slugs.pathOf([two], other), two.path);
});

test("重名的带照路径算的后缀，名字恰好像序号的不串", () => {
  const all = [at("/a/portal"), at("/b/portal")];
  const slugs = fresh();
  const first = slugs.slugOf(all, all[0]);
  assert.equal(first, `portal~${tail("/a/portal")}`);
  const more = [at("/c/portal~1"), ...all];
  assert.equal(slugs.pathOf(more, first), "/a/portal");
  assert.equal(slugs.pathOf(more, "portal~1"), "/c/portal~1");
  // 换一个标签页，同一个网址还是它；只写名字的认不准
  assert.equal(fresh().pathOf(more, first), "/a/portal");
  assert.equal(fresh().pathOf(more, "portal"), null);
});

test("改了名的换新写法，存下来的读得回", () => {
  let saved: [string, string][] = [];
  const slugs = new Slugs([], (list) => (saved = list));
  assert.equal(slugs.slugOf([at("/a/web")], at("/a/web")), "web");
  const renamed = at("/a/web", "shop");
  assert.equal(slugs.slugOf([renamed], renamed), "shop");
  const again = new Slugs(saved, () => {});
  assert.equal(again.pathOf([], "shop"), "/a/web");
  assert.equal(again.pathOf([at("/b/web")], "web"), "/a/web");
});

test("同一个目录的两种写法算一个", () => {
  const slugs = fresh();
  const all = [at("C:\\src\\web", "web")];
  assert.equal(slugs.slugOf(all, all[0]), "web");
  assert.equal(slugs.slugOf(all, at("c:/src/web")), "web");
  assert.equal(tail("C:\\src\\web\\"), tail("c:/src/web"));
});
