// 离开这一页（刷新、换主机、关标签页）会丢的东西：没保存的修改、填着的对话框、没传完的文件、没发的附件。各处
// 自己登记，离开前问一句。
import { t, tf } from "./i18n";
import { confirm } from "./ui";

type Kind = "edits" | "forms" | "transfers" | "attached";

const counts = new Map<() => number, Kind>();

/** 登记一处：`count` 是现在有几个会丢的。返回的函数取消登记。 */
export function losable(kind: Kind, count: () => number): () => void {
  counts.set(count, kind);
  return () => void counts.delete(count);
}

/** 各样写一行；没有会丢的是空的。 */
function losing(): string[] {
  const n = { edits: 0, forms: 0, transfers: 0, attached: 0 };
  for (const [count, kind] of counts) n[kind] += count();
  const lines: string[] = [];
  if (n.edits) lines.push(tf("未保存的文件：{n} 个", { n: n.edits }));
  if (n.forms) lines.push(tf("未保存的表单：{n} 个", { n: n.forms }));
  if (n.transfers) lines.push(tf("未完成的传输：{n} 个", { n: n.transfers }));
  if (n.attached) lines.push(tf("未发送的附件：{n} 个", { n: n.attached }));
  return lines;
}

/** 已经问过、要走了：浏览器自己的那句不再出 */
let going = false;

window.addEventListener("beforeunload", (event) => {
  if (going || losing().length === 0) return;
  event.preventDefault();
  event.returnValue = "";
});

/** 要换页了：有会丢的先问。可以走是真。 */
export async function leaving(title: string, action: string): Promise<boolean> {
  const lines = losing();
  if (lines.length > 0) {
    const body = `${lines.join("\n")}\n\n${t("继续将丢失以上内容。")}`;
    if (!(await confirm({ title, body, action, danger: true }))) return false;
  }
  going = true;
  // 没走成的，以后照常问
  window.setTimeout(() => (going = false), 5000);
  return true;
}
