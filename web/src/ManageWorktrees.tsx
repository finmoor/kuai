// 仓库的工作树设置（同电脑版 fr-app/src/worktree_page.rs）：新工作树放哪、准备命令、复制的文件、会话结束后
// 怎么处理，下面列出此仓库的工作树。设置存在主机上，此仓库的会话共用。
import { useEffect, useState } from "preact/hooks";
import { Back } from "./Head";
import { gitUrl, nameOf } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { call, core, generation, go, handshake, link, tick } from "./state";
import { attempt } from "./ui";

type AfterEnd = "keep" | "ask" | "clean";
interface Setup {
  dir: string;
  prep: string;
  copy: string[];
  after: AfterEnd;
}
interface Form {
  setup: Setup;
  example: string;
}
interface Row {
  path: string;
  open: string;
  branch: string;
  state: string;
  tone: string;
}

/** 存着的设置（字段可能省略）补齐。 */
function full(setup: Partial<Setup>): Setup {
  return { dir: setup.dir ?? "", prep: setup.prep ?? "", copy: setup.copy ?? [], after: setup.after ?? "ask" };
}

export function WorktreePage(props: { repo: string }) {
  void tick.value;
  const host = core();
  const live = link.value.phase === "live";
  const repo = props.repo;
  const stored = host ? (JSON.parse(host.worktree_form(repo)) as Form) : null;
  const saved = full(stored?.setup ?? {});
  const [dir, setDir] = useState(saved.dir);
  const [prep, setPrep] = useState(saved.prep);
  const [copy, setCopy] = useState(saved.copy.join("\n"));
  const [base, setBase] = useState(saved);
  const [items, setItems] = useState<unknown[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [round, setRound] = useState(0);
  const typed = (): Setup => ({ dir, prep, copy: copy.split("\n"), after: base.after });
  const edited = dir.trim() !== base.dir || prep.trim() !== base.prep || copy.split("\n").map((l) => l.trim()).filter(Boolean).join("\n") !== base.copy.join("\n");

  // 别处改了（命令行、另一台电脑）、这里没动过：跟着换
  const key = JSON.stringify(saved);
  useEffect(() => {
    if (key === JSON.stringify(base)) return;
    if (!edited) {
      setDir(saved.dir);
      setPrep(saved.prep);
      setCopy(saved.copy.join("\n"));
    }
    setBase(saved);
  }, [key]);

  const tooOld = handshake() && !handshake()?.capabilities.includes("worktree")
    ? tf("此主机的 kuaid {version} 不支持此功能，请更新", { version: handshake()?.version ?? "" })
    : null;
  useEffect(() => {
    if (!live) {
      setError(t("主机未连接"));
      return;
    }
    if (tooOld) {
      setError(tooOld);
      return;
    }
    let alive = true;
    setError(null);
    void call<{ items: unknown[] }>("worktree.list", { repo }).then(
      (got) => alive && setItems(got.items),
      (err) => alive && setError(err instanceof Error ? err.message : String(err)),
    );
    return () => {
      alive = false;
    };
  }, [repo, live, generation.value, round]);

  const save = async (afterOnly: boolean, setup: Setup) => {
    if (!host) return;
    const ops = JSON.parse(host.worktree_save(repo, JSON.stringify(setup), afterOnly)) as unknown[];
    if (ops.length === 0) return;
    if (await attempt(() => call("state.apply", { ops }))) {
      setBase(afterOnly ? { ...base, after: setup.after } : { ...full(setup), after: base.after, copy: setup.copy.map((l) => l.trim()).filter(Boolean), dir: setup.dir.trim(), prep: setup.prep.trim() });
    }
  };

  const rows = host && items ? (JSON.parse(host.worktree_rows(repo, JSON.stringify(items))) as Row[]) : null;
  const afters: [AfterEnd, string][] = [
    ["keep", t("保留|工作树")],
    ["ask", t("询问")],
    ["clean", t("无改动时删除")],
  ];
  return (
    <div class="pg mpg mwt">
      <h2>
        <Back to="/manage/repos" />
        {tf("{name} · 工作树", { name: nameOf(repo) })}
        <small class="mwt-note" title={repo}>
          {tf("{path} · 保存在此主机，此仓库的会话共用", { path: repo })}
        </small>
      </h2>
      <div class="mwt-form">
        <div class="mwt-row">
          <span class="lb">{t("新工作树的位置")}</span>
          <input
            class="field mono"
            disabled={!live}
            placeholder={tf("留空使用 {value}", { value: stored?.example ?? "" })}
            value={dir}
            onInput={(event) => setDir(event.currentTarget.value)}
          />
        </div>
        <div class="mwt-row">
          <span class="lb">
            {t("准备命令")}
            <small>{t("创建工作树后运行")}</small>
          </span>
          <input
            class="field mono"
            disabled={!live}
            placeholder={t("例如 npm ci")}
            value={prep}
            onInput={(event) => setPrep(event.currentTarget.value)}
          />
        </div>
        <div class="mwt-row">
          <span class="lb">
            {t("复制的文件")}
            <small>{t("从原目录复制被忽略的文件，每行一个模式")}</small>
          </span>
          <textarea
            class="field mono"
            rows={Math.min(8, Math.max(3, copy.split("\n").length))}
            disabled={!live}
            placeholder={t("例如 .env*")}
            value={copy}
            onInput={(event) => setCopy(event.currentTarget.value)}
          />
        </div>
        <div class="mwt-row">
          <span class="lb">{t("会话结束后")}</span>
          <span class="seg">
            {afters.map(([value, text]) => (
              <button
                key={value}
                class={base.after === value ? "on" : ""}
                disabled={!live || Boolean(tooOld)}
                onClick={() => void save(true, { ...typed(), after: value })}
              >
                {text}
              </button>
            ))}
          </span>
        </div>
        <div class="mwt-foot">
          <button class="btn pri" disabled={!live || !edited || Boolean(tooOld)} onClick={() => void save(false, typed())}>
            {t("保存")}
          </button>
        </div>
      </div>
      <h3 class="mwt-h">{t("此仓库的工作树")}</h3>
      {error ? (
        <div class="mwt-err">
          <span>{error}</span>
          <button class="btn sm" onClick={() => setRound((n) => n + 1)}>
            {t("重新读取")}
          </button>
        </div>
      ) : (
        <div class="tbl2 mwt-tbl">
          <div class="trw h">
            <span>{t("分支")}</span>
            <span>{t("目录")}</span>
            <span>{t("状态")}</span>
            <span />
          </div>
          {(rows ?? []).map((row) => (
            <div key={row.path} class="trw">
              <span class="br">
                <Icon name="branch" />
                <span class="tx">{row.branch}</span>
              </span>
              <span class="mono mut" title={row.path}>
                {row.path}
              </span>
              <span class={row.tone}>{row.state}</span>
              <span>
                {row.open && (
                  <button class="btn sm" onClick={() => go(gitUrl(row.open))}>
                    {t("打开")}
                  </button>
                )}
              </span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
