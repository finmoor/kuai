// 从密钥来源（插件的 `[[secret]]`）挑一条：只记下是哪一条，用到时由主机去取。
import { useEffect, useRef, useState } from "preact/hooks";
import type { Conn } from "./conn";
import { t, tf } from "./i18n";
import { Icon } from "./icons";
import { call } from "./state";
import { autofocus, Dialog, reason } from "./ui";

interface Entry {
  name: string;
  label?: string;
  detail?: string;
}

/** `conn` 是到装着来源的那台主机的连接，不写的是现在看着的这台。 */
export function SecretPick(props: {
  source: { key: string; name: string };
  conn?: Conn;
  chosen: string;
  onPick: (name: string) => void;
  onClose: () => void;
}) {
  const { source } = props;
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<{ items?: Entry[]; error?: string }>({});
  const [picked, setPicked] = useState(props.chosen);
  const turn = useRef(0);
  const load = (text: string) => {
    const now = ++turn.current;
    setFound((old) => (old.error ? {} : old));
    const asked = { secret: source.key, query: text };
    const list = props.conn ? props.conn.call<{ items?: Entry[] }>("plugin.secret.list", asked) : call<{ items?: Entry[] }>("plugin.secret.list", asked);
    list.then(
      (got) => now === turn.current && setFound({ items: got.items ?? [] }),
      (err) => now === turn.current && setFound({ error: reason(err) }),
    );
  };
  // 打字时等停一下再问：有的来源（命令行工具）问一次要一两秒
  useEffect(() => {
    const timer = window.setTimeout(() => load(query.trim()), query ? 300 : 0);
    return () => window.clearTimeout(timer);
  }, [query]);
  useEffect(() => () => void (turn.current += 1), []);
  const use = (name: string) => {
    props.onPick(name);
    props.onClose();
  };
  const items = found.items ?? [];
  // 没列出来的也能照名字填
  const typed = query.trim();
  const own = typed && found.items && !items.some((one) => one.name === typed) ? typed : "";
  const row = (name: string, label: string, detail: string) => (
    <button key={name} type="button" class={`spk-row ${picked === name ? "on" : ""}`} title={name} onClick={() => setPicked(name)} onDblClick={() => use(name)}>
      <Icon name="keyRound" />
      <span>
        <b>{label}</b>
        {detail && <small>{detail}</small>}
      </span>
      {picked === name && <Icon name="check" class="tick" />}
    </button>
  );
  return (
    <Dialog title={tf("从 {name} 获取密码", { name: source.name })} onClose={props.onClose} width={460}>
      <label class="gfilter spk-find">
        <Icon name="search" />
        <input
          placeholder={t("搜索条目")}
          value={query}
          ref={autofocus}
          onInput={(event) => setQuery(event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key !== "Enter" || event.isComposing) return;
            event.preventDefault();
            if (picked) use(picked);
          }}
        />
      </label>
      {found.error ? (
        <div class="spk-none">
          <span>{found.error}</span>
          <button type="button" class="btn sm" onClick={() => load(typed)}>
            {t("重试")}
          </button>
        </div>
      ) : !found.items ? (
        <div class="spk-none">
          <i class="spin" />
        </div>
      ) : items.length === 0 && !own ? (
        <div class="spk-none">
          <span>{t("暂无条目")}</span>
        </div>
      ) : (
        <div class="spk-list">
          {items.map((one) => row(one.name, one.label || one.name, one.detail ?? ""))}
          {own && row(own, own, t("按名称使用"))}
        </div>
      )}
      <p class="dnote2">{t("仅保存条目名称，使用时读取密码。")}</p>
      <div class="dbtns">
        <button type="button" class="btn" onClick={props.onClose}>
          {t("取消")}
        </button>
        <button type="button" class="btn pri" disabled={!picked} onClick={() => use(picked)}>
          {t("使用")}
        </button>
      </div>
    </Dialog>
  );
}
