// 仓库在网址里怎么写。写操作照网址认仓库：一个网址打开过哪个仓库，在这个标签页里就一直是它，
// 名单里加了、去掉了同名的也不换成别的。

export interface Named {
  path: string;
  name: string;
}

const plain = (path: string) => path.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();

/** 重名的带的后缀，照路径算，不随名单变。 */
export function tail(path: string): string {
  let sum = 0x811c9dc5;
  for (const unit of plain(path)) sum = Math.imul(sum ^ unit.codePointAt(0)!, 0x01000193) >>> 0;
  return sum.toString(36).padStart(7, "0");
}

export class Slugs {
  /** 写法 → 路径 */
  private bound: Map<string, string>;
  private save: (list: [string, string][]) => void;

  constructor(saved: [string, string][], save: (list: [string, string][]) => void) {
    this.bound = new Map(saved);
    this.save = save;
  }

  private bind(slug: string, path: string): string {
    if (this.bound.get(slug) !== path) {
      this.bound.set(slug, path);
      this.save([...this.bound]);
    }
    return slug;
  }

  /** 名单里的 `mine`：名字；重名的、名字让别的占着的后面带「~后缀」。 */
  slugOf(all: Named[], mine: Named): string {
    const long = `${mine.name}~${tail(mine.path)}`;
    const own = (slug: string) => plain(this.bound.get(slug) ?? "") === plain(mine.path);
    if (own(mine.name)) return mine.name;
    if (own(long)) return long;
    const alone = all.every((one) => one.name !== mine.name || plain(one.path) === plain(mine.path));
    return this.bind(alone && !this.bound.has(mine.name) ? mine.name : long, mine.path);
  }

  /** 网址里的是哪个仓库；认不准的是 null。 */
  pathOf(all: Named[], slug: string): string | null {
    const old = this.bound.get(slug);
    if (old !== undefined) return old;
    const named = all.filter((one) => one.name === slug);
    const found = named.length > 0 ? named : all.filter((one) => `${one.name}~${tail(one.path)}` === slug);
    if (found.length !== 1) return null;
    this.bind(slug, found[0].path);
    return found[0].path;
  }
}
