// 会话号指的会话在哪里、怎么打开（同电脑版 `go_to_number`）。一个标签页只有看着的这台主机的名单；登录的那台的编号
// 看着它时记进浏览器，到了别的主机也认得。
import { effect } from "@preact/signals";
import { tf } from "./i18n";
import { allServers, core, go, ownCodes, switchHost, via, viaName } from "./state";
import { fail } from "./ui";

/** 登录的那台认得的编号：编号 → 主机（空的是它自己）、叫什么 */
type Codes = Record<string, { chain: string; name: string }>;
const KEPT = "kuai.codes";

effect(() => {
  const own = ownCodes.value;
  if (via || own.length === 0) return;
  const codes: Codes = {};
  for (const server of allServers.value) {
    for (const code of server.codes ?? []) codes[code] ??= { chain: server.id, name: server.name || server.destination };
  }
  for (const code of own) codes[code] = { chain: "", name: "" };
  localStorage.setItem(KEPT, JSON.stringify(codes));
});

function kept(code: string): { chain: string; name: string } | undefined {
  try {
    return (JSON.parse(localStorage.getItem(KEPT) ?? "{}") as Codes)[code];
  } catch {
    return undefined;
  }
}

/** 打开会话号 `number` 指的会话；在别的主机上的换过去。 */
export async function openNumber(number: string): Promise<void> {
  const [code, term = ""] = number.toLowerCase().split("-");
  const page = `/s/${term.replace(/^t0+(?=\d)/, "t")}`;
  const known = via ? kept(code) : undefined;
  if (known && known.chain !== via) return switchHost(known.chain, known.name, page);
  const found = core()?.locate_number(number);
  if (!found) return fail(tf("未找到编号为 {code} 的主机", { code }));
  const { server } = JSON.parse(found) as { server: string };
  if (!server) return go(page);
  const listed = allServers.value.find((one) => one.id === server);
  const name = listed?.name || listed?.destination || viaName();
  return switchHost(via ? `${via}>${server}` : server, name, page);
}
