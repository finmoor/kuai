// 登录页：运行 kuaid 的那个账号的密码，或者一次有效的登录码。地址里带着登录码（`#k=…`）的直接用它登录。
import { useEffect, useRef, useState } from "preact/hooks";
import { login, type Guest, type LoginResult } from "./api";
import { t, tf } from "./i18n";
import { Mark } from "./marks";
import { enter } from "./state";

/** 地址里的登录码：取出来就从地址栏去掉，不留在历史里。 */
function codeInAddress(): string | null {
  const found = /^#k=([\w-]+)$/.exec(location.hash);
  if (!found) return null;
  history.replaceState(history.state, "", location.pathname + location.search);
  return found[1];
}

export function Login(props: { guest: Guest }) {
  const [byCode, setByCode] = useState(false);
  const [secret, setSecret] = useState("");
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const [wait, setWait] = useState(props.guest.wait ?? 0);
  const input = useRef<HTMLInputElement>(null);

  const explain = (result: LoginResult, code: boolean) => {
    if (result.ok) return;
    if ("wait" in result) {
      setWait(result.wait);
      setFailed(null);
    } else if ("left" in result) {
      const what = code ? t("登录码无效或已过期") : t("密码错误");
      setFailed(tf("{what} · 剩余 {n} 次", { what, n: result.left }));
    } else {
      setFailed(result.message || t("无法连接主机"));
    }
  };

  const submit = async (value: string, code: boolean) => {
    if (busy || value === "") return;
    setBusy(true);
    const result = await login(code ? { code: value } : { password: value });
    setBusy(false);
    if (result.ok) return enter();
    setSecret("");
    explain(result, code);
    input.current?.focus();
  };

  useEffect(() => {
    const code = codeInAddress();
    if (code) {
      setByCode(true);
      void submit(code, true);
    }
  }, []);

  // 输错太多次：倒数到能再试
  useEffect(() => {
    if (wait <= 0) return;
    const timer = window.setTimeout(() => setWait(wait - 1), 1000);
    return () => window.clearTimeout(timer);
  }, [wait]);

  useEffect(() => input.current?.focus(), [byCode]);

  const locked = wait > 0;
  const minutes = Math.ceil(wait / 60);
  return (
    <div class="login">
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void submit(secret, byCode);
        }}
      >
        <Mark size={52} />
        <h1>{tf("登录 {host}", { host: props.guest.host })}</h1>
        {!byCode && (
          <label>
            {t("账号")}
            <input class="field" value={props.guest.user} readOnly tabIndex={-1} autocomplete="username" />
          </label>
        )}
        <label>
          {byCode ? t("登录码") : t("密码")}
          <input
            ref={input}
            class={`field ${failed ? "bad" : ""} ${byCode ? "mono" : ""}`}
            // 两种写法的属性类型不一样，这里只换显示方式
            type={(byCode ? "text" : "password") as "text"}
            value={secret}
            placeholder={byCode ? "XXXX-XXXX-XXXX" : ""}
            autocomplete={byCode ? "one-time-code" : "current-password"}
            autocapitalize="characters"
            spellcheck={false}
            disabled={locked || busy}
            onInput={(event) => {
              setSecret(event.currentTarget.value);
              setFailed(null);
            }}
          />
        </label>
        {locked && <div class="err">{tf("尝试次数过多，请 {n} 分钟后重试", { n: minutes })}</div>}
        {!locked && failed && <div class="err">{failed}</div>}
        <button class="btn pri" type="submit" disabled={locked || busy || secret === ""}>
          {busy ? t("正在登录…") : t("登录")}
        </button>
        <button
          type="button"
          class="lnk"
          onClick={() => {
            setByCode(!byCode);
            setSecret("");
            setFailed(null);
          }}
        >
          {byCode ? t("使用密码") : t("使用登录码")}
        </button>
      </form>
    </div>
  );
}
