// 插件做到一半要人填的（插件的 `host.ask`：验证码、确认证书、选一样）：弹对话框，一个个来。写明是哪个插件
// 在问；标题、说明、要填的几格由插件给。
import { useEffect, useRef, useState } from "preact/hooks";
import { asked_by } from "./core/fr_web";
import { t } from "./i18n";
import { formCells, formSubmit, PluginForm, typedOf, type Typed } from "./PluginForm";
import { askTargets, pluginAsks, sshName, type PluginAsk } from "./state";
import { Dialog, reason } from "./ui";

/** 同一个请求上次填的：填错了再问一遍时，不是密码的留着，插件另给了先填上的照它的。 */
let last: { conn: object; request: number; typed: Typed } | null = null;

/** 各条连接的序号：提问的编号每条连接都从头数，只看编号会把两条的当成同一个。 */
const nths = new WeakMap<object, number>();
let conns = 0;
function nth(conn: object): number {
  if (!nths.has(conn)) nths.set(conn, ++conns);
  return nths.get(conn)!;
}

export function PluginAsks() {
  const now = pluginAsks.value[0];
  return now ? <AskDialog key={`${nth(now.conn)}:${now.id}`} ask={now} /> : null;
}

/** 连远程页的主机时问的：是哪台。还没存下的（「测试连接」）记的就是名称。 */
function hostOf(request: number): string | undefined {
  const id = askTargets.get(request);
  return id ? (sshName(id) ?? id) : undefined;
}

function AskDialog(props: { ask: PluginAsk }) {
  const { conn, id, request, form } = props.ask;
  const fields = form.fields ?? [];
  const [cells] = useState(() => formCells(fields, form.values));
  const [typed, setTyped] = useState<Typed>(() => {
    const fresh = typedOf(cells);
    if (!last || !request || last.conn !== conn || last.request !== request) return fresh;
    const kept = last.typed;
    const given = form.values ?? {};
    return Object.fromEntries(
      cells.map(({ id, kind }) => [id, kind === "secret" || id in given ? fresh[id] : (kept[id] ?? fresh[id])]),
    );
  });
  const [errors, setErrors] = useState(form.errors ?? {});
  const [bad, setBad] = useState("");
  const box = useRef<HTMLFormElement>(null);
  useEffect(() => box.current?.querySelector<HTMLElement>("input, textarea")?.focus(), []);
  const answer = (text: string | null) => {
    pluginAsks.value = pluginAsks.value.filter((one) => one !== props.ask);
    conn.answer(id, text);
  };
  const submit = () => {
    try {
      const values = formSubmit(fields, typed);
      last = { conn, request, typed };
      answer(JSON.stringify(values));
    } catch (err) {
      setBad(reason(err));
    }
  };
  const who = asked_by(hostOf(request), form.plugin);
  return (
    <Dialog title={form.title} onClose={() => answer(null)}>
      <form
        ref={box}
        onSubmit={(event) => {
          event.preventDefault();
          submit();
        }}
      >
        {who && <p class="pask-who">{who}</p>}
        {form.text && <p class="dbody">{form.text}</p>}
        {cells.length > 0 && (
          <PluginForm
            cells={cells}
            typed={typed}
            stack
            errors={errors}
            onChange={(next) => {
              // 改过的那几格，上次说的不对就不作数了
              const changed = cells.filter((cell) => next[cell.id] !== typed[cell.id]).map((cell) => cell.id);
              setTyped(next);
              setBad("");
              setErrors(Object.fromEntries(Object.entries(errors).filter(([key]) => !changed.includes(key))));
            }}
          />
        )}
        {bad && <p class="dbad pask-bad">{bad}</p>}
        <div class="dbtns">
          <button type="button" class="btn" onClick={() => answer(null)}>
            {t("取消")}
          </button>
          <button type="submit" class="btn pri">
            {form.confirm || t("确定")}
          </button>
        </div>
      </form>
    </Dialog>
  );
}
