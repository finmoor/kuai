// 「管理此主机 › 会话互联」（同电脑版 fr-app/src/interlink_page.rs）：此主机的编号、它的主机列表里各台的编号。写成什么由
// 核心定（`fr_front::interlink`）。
import { t } from "./i18n";
import { Btn, List, ListRow, Nothing, PrefPage, Section, Words } from "./prefs";
import { call, core, link, tick } from "./state";
import { fail, input, reason } from "./ui";
import "./manageInterlink.css";

interface InterlinkPage {
  code: string;
  note: string;
  hosts: { id: string; name: string; code: string; note: string }[];
}

interface CodeCheck {
  ok: boolean;
  note: string;
}

export function InterlinkSection() {
  void tick.value;
  const live = link.value.phase === "live";
  const host = core();
  const read = host ? (JSON.parse(host.interlink()) as InterlinkPage) : null;
  const page = read?.code ? read : null;

  const change = async () => {
    const check = (typed: string) => JSON.parse(core()!.code_check(typed)) as CodeCheck;
    const code = await input({ title: t("主机编号"), value: page!.code, action: t("保存"), width: 420, check });
    if (code === null || code === page!.code) return;
    try {
      await call("state.apply", { ops: [{ op: "set_code", code }] });
    } catch (err) {
      fail(reason(err));
    }
  };

  return (
    <PrefPage title={t("会话互联")} note={t("各主机的会话可以按会话号互相发送消息")} back="/manage" wide>
      {!page ? (
        <List>
          <Nothing>{live ? t("正在读取…") : t("主机未连接")}</Nothing>
        </List>
      ) : (
        <>
          <Section>
            <List>
              <ListRow>
                <Words title={`${t("此主机编号")} · ${page.code}`} small={page.note} />
                <Btn disabled={!live} onClick={() => void change()}>
                  {t("更改…")}
                </Btn>
              </ListRow>
            </List>
          </Section>
          {page.hosts.length > 0 && (
            <Section title={t("其他主机|标题")}>
              <List>
                {page.hosts.map((one) => (
                  <ListRow key={one.id}>
                    <Words title={one.name} />
                    <span class={one.code ? "ilcode" : "ilcode none"}>{one.code || one.note}</span>
                  </ListRow>
                ))}
              </List>
            </Section>
          )}
        </>
      )}
    </PrefPage>
  );
}
