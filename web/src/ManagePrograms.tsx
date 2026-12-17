// 管理此主机 → AI 程序（同电脑版 fr-app/src/programs_page.rs）：各家装了哪个版本、能不能更新、登录了没有；
// 安装、更新、登录在临时目录开终端运行。
import { Fragment } from "preact";
import { useEffect, useState } from "preact/hooks";
import { programs_view } from "./core/fr_web";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t } from "./i18n";
import { PresetIcon, type IconView } from "./ManagePresets";
import { call, core, generation, go, handshake, link, listed, listedKeys, narrow, open, see, termSize, type Call } from "./state";
import { fail, reason } from "./ui";

interface LoginView {
  kind: "" | "yes" | "no";
  who: string;
}
interface Action {
  name: string;
  command: string;
}
interface HomeRow {
  dir: string;
  presets: string;
  exists: boolean;
  login: LoginView;
  sign_in?: Action;
}
interface ProgramRow {
  id: string;
  name: string;
  icon: IconView;
  version: string;
  latest?: string;
  login: LoginView;
  install?: Action;
  update?: Action;
  sign_in?: Action;
  homes: HomeRow[];
}
interface View {
  node: string;
  rows: ProgramRow[];
}

/** 开过终端（安装、更新、登录）：回到这页时重新查，不用缓存。 */
let ran = false;

async function run(program: string, action: Action): Promise<void> {
  const host = core();
  if (!host) return;
  try {
    const ask = JSON.parse(host.dir_ask("")) as Call;
    const dir = (await call<{ path: string }>(ask.method, ask.params)).path;
    const { cols, rows } = termSize();
    const what = JSON.parse(host.program_run(dir, program, action.name, action.command, await listedKeys(), cols, rows)) as Call;
    const id = await open(what);
    ran = true;
    await listed(id);
    see(id);
    go(`/s/${encodeURIComponent(id)}`);
  } catch (err) {
    fail(reason(err));
  }
}

function Login(props: { login: LoginView }) {
  if (props.login.kind === "no") return <span class="plog no">{t("未登录")}</span>;
  if (props.login.kind !== "yes") return <span />;
  return (
    <span class="plog yes">
      <Icon name="check" />
      {t("已登录")}
      {props.login.who && (
        <small class="mut" title={props.login.who}>
          {props.login.who}
        </small>
      )}
    </span>
  );
}

function Button(props: { program: string; action?: Action; text: string; icon?: string; pri?: boolean }) {
  if (!props.action) return null;
  const action = props.action;
  return (
    <button class={`btn sm ${props.pri ? "pri" : ""}`} title={action.command} onClick={() => void run(props.program, action)}>
      {props.icon && <Icon name={props.icon} />}
      {props.text}
    </button>
  );
}

export function ProgramsSection() {
  const live = link.value.phase === "live";
  const [status, setStatus] = useState<{ view?: View; error?: string } | null>(null);
  const [loading, setLoading] = useState(false);
  const windows = handshake()?.os === "windows";
  const load = (refresh: boolean) => {
    if (!live) {
      setStatus({ error: t("主机未连接") });
      return;
    }
    setLoading(true);
    void call("programs.status", { refresh })
      .then(
        (got) => setStatus({ view: JSON.parse(programs_view(JSON.stringify(got), windows)) as View }),
        (err) => setStatus({ error: reason(err) }),
      )
      .finally(() => setLoading(false));
  };
  useEffect(() => {
    load(ran);
    ran = false;
  }, [live, generation.value]);
  const view = status?.view;
  return (
    <div class="pg mpg mprog">
      <h2>
        {narrow.value && <Back to="/manage" />}
        {t("AI 程序")}
        {view?.node && <small>{view.node}</small>}
        <span class="sp" />
        <button class="ib" title={t("刷新")} disabled={loading || !live} onClick={() => load(true)}>
          <Icon name="refresh" />
        </button>
      </h2>
      <div class="tbl2 aitbl">
        <div class="trw h">
          <span class="pn">{t("程序")}</span>
          <span class="pv">{t("版本")}</span>
          <span class="pl">{t("登录")}</span>
          <span class="pa" />
        </div>
        {!status && <div class="trw empty2">{t("正在检查…")}</div>}
        {status?.error && <div class="trw empty2 bad">{status.error}</div>}
        {view?.rows.map((row) => (
          <Fragment key={row.id}>
            <div class="trw">
              <span class="pn">
                <PresetIcon icon={row.icon} />
                {row.name}
              </span>
              <span class="pv">
                {!row.version ? (
                  <span class="mut">{t("未安装")}</span>
                ) : row.latest ? (
                  <>
                    {row.version}
                    <span class="mut"> → </span>
                    <span class="warn">{row.latest}</span>
                  </>
                ) : (
                  row.version
                )}
              </span>
              <span class="pl">
                <Login login={row.login} />
              </span>
              <span class="pa">
                <Button program={row.id} action={row.install} text={t("安装")} icon="dl" />
                <Button program={row.id} action={row.update} text={t("更新")} icon="dl" pri />
                <Button program={row.id} action={row.sign_in} text={t("登录…")} />
              </span>
            </div>
            {row.homes.map((home) => (
              <div key={`${row.id}:${home.dir}`} class="trw sub">
                <span class="pn mono" title={home.dir}>
                  {home.dir}
                </span>
                <span class="pv mut" title={home.presets}>
                  {home.presets}
                </span>
                <span class="pl">{home.exists ? <Login login={home.login} /> : <span class="mut">{t("目录不存在")}</span>}</span>
                <span class="pa">
                  <Button program={row.id} action={home.sign_in} text={t("登录…")} />
                </span>
              </div>
            ))}
          </Fragment>
        ))}
      </div>
    </div>
  );
}
