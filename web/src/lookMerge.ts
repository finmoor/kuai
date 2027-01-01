// 设置里各台共用的那几项怎么合（look.ts）：只算，不碰浏览器。

export type Fields = Record<string, unknown>;
/** 账上的那份：一页一部分，只写和默认不一样的 */
export type Shared = Record<string, Fields | undefined>;

/** 一项：在哪一部分、叫什么（两段的是前一项里面的）。 */
export interface Spot {
  part: string;
  path: string[];
}

export const keyOf = (spot: Spot): string => [spot.part, ...spot.path].join("/");

/** 一样不一样。数照近似的比：电脑版存的 1.1 传过来是 1.100000023841858。 */
export function same(a: unknown, b: unknown): boolean {
  if (typeof a === "number" && typeof b === "number") return Math.abs(a - b) < 1e-4;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return a === b;
  const [one, two] = [a as Fields, b as Fields];
  const names = new Set([...Object.keys(one), ...Object.keys(two)]);
  return Array.isArray(a) === Array.isArray(b) && [...names].every((name) => same(one[name], two[name]));
}

export function pick(shared: Shared, { part, path }: Spot): unknown {
  let at: unknown = shared[part];
  for (const step of path) at = at && typeof at === "object" ? (at as Fields)[step] : undefined;
  return at ?? undefined;
}

/** `path` 换成 `value`（没有就是去掉），别的不动：那里有这一端认不出的。 */
export function put(fields: Fields, path: string[], value: unknown): Fields {
  const [head, ...rest] = path;
  const out = { ...fields };
  const now = rest.length ? put((fields[head] as Fields | undefined) ?? {}, rest, value) : value;
  if (now === undefined || (rest.length && Object.keys(now as Fields).length === 0)) delete out[head];
  else out[head] = now;
  return out;
}

/** 合成哪个：上次对过以后这边改了的（`mine` 和 `seen` 里的不一样）照这边，别的照共用的。没对过的（`seen` 是空的）照共用的，
 *  这个浏览器原来自己的不带过去。 */
export function settle(seen: Fields | undefined, key: string, mine: unknown, theirs: unknown): unknown {
  return seen && !same(seen[key], mine) ? mine : theirs;
}
