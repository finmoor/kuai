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

/** 位置、准备命令、复制的文件（去掉两头空白、空行），比较用。 */
function words(dir: string, prep: string, copy: string[]): string {
  return JSON.stringify([dir.trim(), prep.trim(), copy.map((line) => line.trim()).filter(Boolean)]);
}

export function WorktreePage(props: { repo: string }) {
  void tick.value;
  const host = core();
  const live = link.value.phase === "live";
  const repo = props.repo;
  const stored = host ? (JSON.parse(host.worktree_form(repo)) as Form) : null;
  // 主机上存着的（「会话结束后」的选中直接看它，不看这页记的）
  const saved = full(stored?.setup ?? {});
  const [dir, setDir] = useState(saved.dir);
  const [prep, setPrep] = useState(saved.prep);
  const [copy, setCopy] = useState(saved.copy.join("\n"));
  /** 输入框是照这个填的：别处改了、这里没动过就跟着换 */
  const [base, setBase] = useState(() => words(saved.dir, saved.prep, saved.copy));
  const [items, setItems] = useState<unknown[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [round, setRound] = useState(0);
  const typed = words(dir, prep, copy.split("\n"));
  const now = words(saved.dir, saved.prep, saved.copy);
  const changed = typed !== now;

  // 别处改了（命令行、另一台电脑）、这里没动过：跟着换
  useEffect(() => {
    if (now === base) return;
    if (typed === base) {
      setDir(saved.dir);
      setPrep(saved.prep);
      setCopy(saved.copy.join("\n"));
    }
    setBase(now);
  }, [now]);

  const tooOld =
    handshake() && !handshake()?.capabilities.includes("worktree")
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

  /** 存：`after` 给了的只改「会话结束后」（位置等照存着的，没保存的字不带上），不然存填的这几项。 */
  const save = async (after?: AfterEnd) => {
    if (!host || tooOld || !live) return;
    const setup: Setup = { dir, prep, copy: copy.split("\n"), after: after ?? saved.after };
    const ops = JSON.parse(host.worktree_save(repo, JSON.stringify(setup), after !== undefined)) as unknown[];
    if (ops.length === 0) return;
    const ok = await attempt(() => call("state.apply", { ops }));
    if (ok && after === undefined) setBase(words(dir, prep, copy.split("\n")));
  };

  const rows = host && items ? (JSON.parse(host.worktree_rows(repo, JSON.stringify(items))) as Row[]) : null;
  const afters: [AfterEnd, string][] = [
    ["keep", t("保留|工作树")],
    ["ask", t("询问")],
    ["clean", t("无改动时删除")],
  ];
  const enter = (event: KeyboardEvent) => event.key === "Enter" && !event.isComposing && void save();
  const off = !live || Boolean(tooOld);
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
          <span class="lb">
            <b>{t("新工作树的位置")}</b>
          </span>
          <input
            class="field fsm"
            disabled={!live}
            spellcheck={false}
            autocomplete="off"
            placeholder={tf("留空使用 {value}", { value: stored?.example ?? "" })}
            value={dir}
            onInput={(event) => setDir(event.currentTarget.value)}
            onKeyDown={enter}
          />
        </div>
        <div class="mwt-row">
          <span class="lb">
            <b>{t("准备命令")}</b>
            <small>{t("创建工作树后运行")}</small>
          </span>
          <input
            class="field fsm"
            disabled={!live}
            spellcheck={false}
            autocomplete="off"
            placeholder={t("例如 npm ci")}
            value={prep}
            onInput={(event) => setPrep(event.currentTarget.value)}
            onKeyDown={enter}
          />
        </div>
        <div class="mwt-row">
          <span class="lb">
            <b>{t("复制的文件")}</b>
            <small>{t("从原目录复制被忽略的文件，每行一个模式")}</small>
          </span>
          {/* 3 到 8 行，跟着内容长高（同电脑版 auto_grow） */}
          <textarea
            class="field"
            rows={Math.min(8, Math.max(3, copy.split("\n").length))}
            disabled={!live}
            spellcheck={false}
            placeholder={t("例如 .env*")}
            value={copy}
            onInput={(event) => setCopy(event.currentTarget.value)}
          />
        </div>
        <div class="mwt-row">
          <span class="lb">
            <b>{t("会话结束后")}</b>
          </span>
          <span class="mwt-seg">
            {afters.map(([value, text]) => (
              <button key={value} class={saved.after === value ? "on" : ""} disabled={off} onClick={() => void save(value)}>
                {text}
              </button>
            ))}
          </span>
        </div>
        <div class="mwt-foot">
          <button class={`btn sm ${changed ? "pri" : ""}`} disabled={off || !changed} onClick={() => void save()}>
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
        rows && (
          <div class="tbl2 mwt-tbl">
            <div class="trw h">
              <span class="wt-br">{t("分支")}</span>
              <span class="wt-dir">{t("目录")}</span>
              <span class="wt-st">{t("状态")}</span>
              <span class="wt-act" />
            </div>
            {rows.map((row) => (
              <div key={row.path} class="trw">
                <span class="wt-br">
                  <Icon name="branch" />
                  <span class="tx">{row.branch}</span>
                </span>
                <span class="wt-dir" title={row.path}>
                  {row.path}
                </span>
                <span class={`wt-st ${row.tone}`}>{row.state}</span>
                <span class="wt-act">
                  {row.open && (
                    <button class="btn xs" onClick={() => go(gitUrl(row.open))}>
                      {t("打开")}
                    </button>
                  )}
                </span>
              </div>
            ))}
          </div>
        )
      )}
    </div>
  );
}
