// 「应用补丁」对话框（同电脑版 fr-git/src/repo/patch_io.rs 的 PatchDialog）：在主机上列出补丁里的文件、预检三种
// 应用方式，逐个文件说能不能应用；补丁不会部分应用。带提交的补丁可以原样变回提交。
import { useEffect, useMemo, useState } from "preact/hooks";
import { patch_apply_view, patch_commits } from "./core/fr_web";
import { pickPatchFile, patchOpen, type Loaded } from "./gitPatch";
import { notifyWritten, undoPoint } from "./gitCurate";
import { changes, head, repoPath, undoable, write, writeCall } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { connection, hostName } from "./state";
import { Dialog, reason, say } from "./ui";

interface FileView {
  path: string;
  orig?: string;
  lines?: [number, number];
  letter: string;
  label: string;
  tone: "ok" | "warn" | "bad";
}

interface View {
  files: FileView[];
  stuck: number;
  hard: number;
  error?: string;
  blocked?: string;
}

const COMMITS_SHOWN = 4;

function sizeText(size: number): string {
  if (size < 1024) return `${size} B`;
  if (size < 1048576) return `${(size / 1024).toFixed(1)} KB`;
  return `${(size / 1048576).toFixed(1)} MB`;
}

export function PatchDialog() {
  const patch = patchOpen.value;
  if (!patch) return null;
  return <Apply key={`${patch.name}:${patch.bytes.length}`} patch={patch} />;
}

function Apply(props: { patch: Loaded }) {
  const { patch } = props;
  const repo = repoPath.value;
  const commits = useMemo(() => JSON.parse(patch_commits(patch.bytes)) as { id: string; author: string; subject: string }[], [patch]);
  const staged = (changes.value?.staged_total ?? 0) > 0;
  const [check, setCheck] = useState<string | null>(null);
  const [error, setError] = useState("");
  const [asCommits, setAsCommits] = useState(commits.length > 0 && !staged);
  const [index, setIndex] = useState(false);
  const [threeWay, setThreeWay] = useState(false);
  // 打开时的 HEAD 和分支：应用时在主机上核对没变
  const [at] = useState(() => ({ head: head.value?.head ?? "", branch: head.value?.branch }));
  const close = () => (patchOpen.value = null);
  useEffect(() => {
    const live = connection();
    if (!live) return;
    let gone = false;
    live.call("repo.patch.check", { repo }, patch.bytes).then(
      (got) => !gone && setCheck(JSON.stringify(got)),
      (err) => !gone && setError(tf("读取补丁失败：{err}", { err: reason(err) })),
    );
    return () => {
      gone = true;
    };
  }, [patch, repo]);
  const options = { index, as_commits: asCommits, three_way: threeWay };
  const view = check ? (JSON.parse(patch_apply_view(check, JSON.stringify(options), staged)) as View) : null;
  const loading = !check && !error;
  const blocked = error || (loading ? t("正在检查补丁…") : view?.blocked);
  const files = view?.files ?? [];
  const [adds, dels] = files.reduce(([a, d], file) => [a + (file.lines?.[0] ?? 0), d + (file.lines?.[1] ?? 0)], [0, 0]);
  const kind = loading
    ? t("正在检查补丁…")
    : commits.length === 0
      ? tf("差异补丁 · {files} 个文件 · +{adds} −{dels}", { files: files.length, adds, dels })
      : tf("提交补丁 · {commits} 个提交 · {files} 个文件 · +{adds} −{dels}", { commits: commits.length, files: files.length, adds, dels });
  const apply = async () => {
    if (blocked || !view) return;
    close();
    const expect = { head: { ...(at.branch ? { branch: `refs/heads/${at.branch}` } : {}), ...(at.head ? { id: at.head } : {}) }, idle: true };
    if (asCommits) {
      const what = writeCall("repo.patch.apply", { commits: true }, expect);
      if (!what) return;
      const point = undoPoint();
      const end = await write(t("应用补丁"), what, { payload: patch.bytes });
      notifyWritten(tf("补丁已应用 · {commits} 个新提交", { commits: commits.length }), point, end);
      return;
    }
    // 会被动到的文件：改名的连原路径一起
    const touched = files.flatMap((file) => [file.path, ...(file.orig ? [file.orig] : [])]);
    const what = writeCall("repo.patch.apply", { index, three_way: threeWay, files: touched }, expect);
    if (!what) return;
    const end = await write(t("应用补丁"), what, { payload: patch.bytes });
    const done = tf("补丁已应用 · {count} 个文件", { count: files.length });
    if (end.ok && !end.data?.overwritten) say({ text: done, info: true });
    else undoable(done, end);
  };
  // 三方合并要经过暂存区，改动都会进暂存区
  const stagedOn = index || threeWay;
  return (
    <Dialog title={t("应用补丁")} onClose={close} wide>
      <div class="pt-src">
        <Icon name="file" />
        <div class="pt-name">
          <b>{patch.name}</b>
          <span>{sizeText(patch.bytes.length)}</span>
        </div>
        <button
          class="btn sm"
          onClick={() => {
            close();
            pickPatchFile();
          }}
        >
          {t("更换…")}
        </button>
      </div>
      <p class="pt-kind">{kind}</p>
      {commits.length > 0 && (
        <div class="pt-commits">
          {commits.slice(0, COMMITS_SHOWN).map((commit) => (
            <div class="pt-commit" key={commit.id}>
              <span class="id">{commit.id.slice(0, 8)}</span>
              <span class="tx">{commit.subject}</span>
              <span class="au">{commit.author}</span>
            </div>
          ))}
          {commits.length > COMMITS_SHOWN && <div class="pt-more">{tf("还有 {n} 个提交…", { n: commits.length - COMMITS_SHOWN })}</div>}
        </div>
      )}
      {files.length > 0 && (
        <div class="pt-files">
          {files.map((file) => (
            <div class="pt-file" key={file.path}>
              <span class={`pt-l ${file.letter}`}>{file.letter}</span>
              <span class="pt-path" title={file.orig ? `${file.orig} → ${file.path}` : file.path}>
                {file.path}
              </span>
              <span class="pt-n">{file.lines ? `+${file.lines[0]} −${file.lines[1]}` : t("二进制")}</span>
              <span class={`pt-fit ${file.tone}`}>{file.label}</span>
            </div>
          ))}
        </div>
      )}
      <div class="pt-opts">
        {commits.length > 0 && (
          <div class="pt-row">
            <label class="pt-radio">
              <input
                type="radio"
                name="pt-how"
                checked={asCommits}
                onChange={() => {
                  setAsCommits(true);
                  setThreeWay(false);
                }}
              />
              {t("作为提交应用（保留作者、时间和说明）")}
            </label>
            <label class="pt-radio">
              <input type="radio" name="pt-how" checked={!asCommits} onChange={() => setAsCommits(false)} />
              {t("仅应用改动")}
            </label>
          </div>
        )}
        {!asCommits && (
          <>
            <div class="pt-row">
              <span class="pt-lb">{t("应用到")}</span>
              <label class={`pt-radio ${threeWay ? "off" : ""}`}>
                <input type="radio" name="pt-to" checked={!stagedOn} disabled={threeWay} onChange={() => setIndex(false)} />
                {t("工作区")}
              </label>
              <label class="pt-radio">
                <input type="radio" name="pt-to" checked={stagedOn} onChange={() => setIndex(true)} />
                {t("工作区并暂存")}
              </label>
            </div>
            <label class="pt-radio">
              <input type="checkbox" checked={threeWay} onChange={() => setThreeWay(!threeWay)} />
              {t("无法直接应用时使用三方合并，冲突保留在文件中")}
            </label>
          </>
        )}
      </div>
      {blocked && !loading && <p class={`pt-why ${view?.hard || error || view?.error ? "bad" : ""}`}>{blocked}</p>}
      <div class="dbtns pt-btns">
        <span class="pt-target">{tf("{place} · {repo} · {branch}", { place: hostName(), repo: repo.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? repo, branch: head.value?.label ?? "" })}</span>
        <button class="btn" onClick={close}>
          {t("取消")}
        </button>
        <button class="btn pri" disabled={!!blocked} onClick={() => void apply()}>
          {t("应用")}
        </button>
      </div>
    </Dialog>
  );
}
