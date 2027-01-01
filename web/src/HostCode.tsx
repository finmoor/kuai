// 「管理此主机 › 连接」里的「主机编号」一行（同电脑版 fr-app/src/host_code.rs）：会话号的前一段。写成什么由核心定
// （`fr_front::interlink`）。
import { t } from "./i18n";
import { FormLine, FormNote } from "./lay";
import { Btn } from "./prefs";
import { call, core, link, tick } from "./state";
import { fail, input, reason } from "./ui";

interface CodeCheck {
  ok: boolean;
  note: string;
}

/** 旧版主机没有编号，不列。 */
export function HostCode() {
  void tick.value;
  const live = link.value.phase === "live";
  const host = core();
  const { code, note } = host ? (JSON.parse(host.interlink()) as { code: string; note: string }) : { code: "", note: "" };
  if (!code) return null;

  const change = async () => {
    const check = (typed: string) => JSON.parse(core()!.code_check(typed)) as CodeCheck;
    const next = await input({ title: t("主机编号"), value: code, action: t("保存"), width: 420, check });
    if (next === null || next === code) return;
    try {
      await call("state.apply", { ops: [{ op: "set_code", code: next }] });
    } catch (err) {
      fail(reason(err));
    }
  };

  return (
    <FormLine label={t("主机编号")}>
      <span class="ly-fsw">
        <code>{code}</code>
        <Btn disabled={!live} onClick={() => void change()}>
          {t("更改…")}
        </Btn>
        <FormNote>{note}</FormNote>
      </span>
    </FormLine>
  );
}
