// 合并编辑器（同电脑版 fr-git/src/repo/merge.rs）：上半对照「当前｜传入」（可加共同祖先），每一处冲突头上「采纳当前」
// 「采纳传入」「采纳两者」，采纳后跳到下一处没解决的；没冲突的地方只留前后几行。下半是结果，可以直接改，每一处的位置
// 跟着编辑挪（fr_core::conflict）。保存时结果里不能再有冲突标记，写回后 `git add`。关掉时没保存的留着，文件没被改过
// 再打开接着编辑。
import { signal } from "@preact/signals";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { conflict_blocks, conflict_has_marker, conflict_replace, conflict_transform, file_decode, file_encode } from "./core/fr_web";
import { gitUrl, selected, write, writeCall } from "./gitState";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { losable } from "./leave";
import type { Change, ResultApi } from "./MergeEditor";
import { connection, go, narrow } from "./state";
import { fail, reason, say } from "./ui";

/** 冲突前后各留几行没冲突的 */
const CONTEXT = 3;

type Choice = "current" | "incoming" | "both" | "manual";

interface Range {
  start: number;
  end: number;
}

interface Block {
  lines: Range;
  ours: Range;
  base?: Range;
  theirs: Range;
  ours_label: string;
  theirs_label: string;
}

/** 打开的一个文件：读进来的和现在的样子。 */
interface Draft {
  repo: string;
  path: string;
  hash: string;
  encoding: string;
  bom: boolean;
  crlf: boolean;
  /** 打开时的内容（能对照共同祖先时是带 ||||||| 的那份） */
  text: string;
  lines: string[];
  /** 标记不完整时 null */
  blocks: Block[] | null;
  hasBase: boolean;
  regions: Range[];
  choices: (Choice | null)[];
  /** 结果现在的内容 */
  value: string;
}

/** 文件的编码编辑不了。 */
class Unsupported extends Error {}

/** 关掉时没保存的：仓库和路径 → 那一份。文件被改过（散列不同）就作废。 */
const drafts = new Map<string, Draft>();
/** 开着的那一个 */
let opened: Draft | null = null;
const touched = (draft: Draft | null): draft is Draft => !!draft && (draft.value !== draft.text || draft.choices.some(Boolean));
losable("edits", () => drafts.size + (touched(opened) ? 1 : 0));

type Row = { kind: "same"; line: number } | { kind: "fold"; key: number; from: number; to: number } | { kind: "head"; block: number } | { kind: "pair"; block: number; k: number };

type EditorModule = typeof import("./MergeEditor");
const editorModule = signal<EditorModule | null>(null);

function loadEditor(): void {
  if (editorModule.value) return;
  void import("./MergeEditor").then((loaded) => (editorModule.value = loaded));
}

/** 文件读出来、认出几处冲突；冲突标记里没带共同祖先的，按暂存区里的三份重新合并一遍，核对工作区的文件冲突后没被动过，换成带共同祖先的那份。 */
async function open(repo: string, path: string): Promise<Draft> {
  const live = connection();
  if (!live) throw new Error(t("主机未连接"));
  const got = await live.fetch<{ hash: string }>("repo.file.read", { repo, path });
  const decoded = JSON.parse(file_decode(got.payload)) as { binary: boolean; text: string; encoding: string; bom: boolean; crlf: boolean; readonly?: string };
  if (decoded.binary || decoded.readonly) throw new Unsupported();
  let text = decoded.text;
  let blocks = JSON.parse(conflict_blocks(text)) as Block[] | null;
  if (blocks && blocks.length > 0 && blocks.every((block) => !block.base)) {
    const labels = [blocks[0].ours_label, "base", blocks[0].theirs_label];
    const merge = async (style: string) => {
      try {
        const out = await live.fetch("repo.conflict.merge", { repo, path, style, labels });
        return (JSON.parse(file_decode(out.payload)) as { text: string }).text;
      } catch {
        return null;
      }
    };
    const [plain, diff3] = await Promise.all([merge("merge"), merge("zdiff3").then((one) => one ?? merge("diff3"))]);
    if (plain === text && diff3) {
      text = diff3;
      blocks = JSON.parse(conflict_blocks(text)) as Block[] | null;
    }
  }
  const lines = text.split(/(?<=\n)/);
  const starts = [0];
  for (const line of lines) starts.push(starts[starts.length - 1] + line.length);
  return {
    repo,
    path,
    hash: got.result.hash,
    encoding: decoded.encoding,
    bom: decoded.bom,
    crlf: decoded.crlf,
    text,
    lines,
    blocks,
    hasBase: !!blocks && blocks.length > 0 && blocks.every((block) => !!block.base),
    regions: (blocks ?? []).map((block) => ({ start: starts[block.lines.start], end: starts[block.lines.end] })),
    choices: (blocks ?? []).map(() => null),
    value: text,
  };
}

function join(lines: string[], range: Range | undefined): string {
  return range ? lines.slice(range.start, range.end).join("") : "";
}

export function MergePane(props: { repo: string; path: string }) {
  const { repo, path } = props;
  const key = `${repo}\n${path}`;
  const [draft, setDraft] = useState<Draft | null>(null);
  const [error, setError] = useState("");
  const [showBase, setShowBase] = useState(false);
  const [side, setSide] = useState<"current" | "base" | "incoming">("current");
  const [focus, setFocus] = useState(0);
  const [unfolded, setUnfolded] = useState<Set<number>>(new Set());
  const [saving, setSaving] = useState(false);
  const api = useRef<ResultApi | null>(null);
  const compare = useRef<HTMLDivElement>(null);
  const mod = editorModule.value;
  useEffect(loadEditor, []);
  useEffect(() => {
    let gone = false;
    setDraft(null);
    setError("");
    open(repo, path).then(
      (fresh) => {
        if (gone) return;
        // 上次关掉时留下的：文件没被改过就接着编辑，改过就作废
        const kept = drafts.get(key);
        drafts.delete(key);
        if (kept && kept.hash !== fresh.hash) say({ text: tf("{path} 已修改，未保存的合并编辑已作废。", { path }) });
        setDraft(kept && kept.hash === fresh.hash ? kept : fresh);
      },
      (err) =>
        !gone &&
        setError(
          err instanceof Unsupported
            ? t("仅支持编辑 UTF-8 或 GBK 文件。请在仓库终端编辑或检出一方版本，再运行 git add。")
            : tf("读取文件失败：{err}", { err: reason(err) }),
        ),
    );
    return () => {
      gone = true;
    };
  }, [key]);
  // 关掉（换页）时没保存的留着
  const live = useRef<Draft | null>(null);
  live.current = draft;
  opened = draft;
  useEffect(
    () => () => {
      opened = null;
      if (touched(live.current)) drafts.set(key, live.current);
    },
    [key],
  );

  const value = draft?.value ?? "";
  const open_ = (ix: number) => (draft ? conflict_has_marker(value.slice(draft.regions[ix].start, draft.regions[ix].end)) : false);
  const left = draft ? draft.regions.filter((_, ix) => open_(ix)).length : 0;
  // 结果里没解决的几处标底色
  useEffect(() => {
    if (!draft || !api.current) return;
    api.current.mark(draft.regions.filter((_, ix) => open_(ix)));
  }, [draft, mod]);

  const edited = (changes: Change[], next: string) => {
    setDraft((now) => {
      if (!now) return now;
      let regions = now.regions;
      const choices = [...now.choices];
      // 从后往前：后面的改动不影响前面的位置
      for (const change of [...changes].reverse()) {
        const got = JSON.parse(conflict_transform(JSON.stringify(regions), change.from, change.to, change.from + change.len)) as { regions: Range[]; touched: number[] };
        regions = got.regions;
        for (const ix of got.touched) choices[ix] = "manual";
      }
      return { ...now, regions, choices, value: next };
    });
  };

  /** 选了 `choice` 以后这一处是什么；null 是原样（带冲突标记）。 */
  const piece = (now: Draft, ix: number, choice: Choice | null): string => {
    const block = now.blocks![ix];
    if (choice === "current") return join(now.lines, block.ours);
    if (choice === "incoming") return join(now.lines, block.theirs);
    if (choice === "both") return join(now.lines, block.ours) + join(now.lines, block.theirs);
    return join(now.lines, block.lines);
  };

  /** 第 `ix` 处换成 `choice`；`jump` 时跳到下一处没解决的。 */
  const take = (ix: number, choice: Choice | null, jump = true) => {
    const now = draft;
    const result = api.current;
    if (!now || !result) return;
    const region = now.regions[ix];
    const text = piece(now, ix, choice);
    result.replace(region.start, region.end, text);
    const regions = JSON.parse(conflict_replace(JSON.stringify(now.regions), ix, text.length)) as Range[];
    const choices = [...now.choices];
    choices[ix] = choice;
    const next = { ...now, regions, choices, value: result.value() };
    setDraft(next);
    if (!jump) return;
    const n = regions.length;
    for (let step = 1; step <= n; step++) {
      const other = (ix + step) % n;
      if (conflict_has_marker(next.value.slice(regions[other].start, regions[other].end))) return goTo(other, next);
    }
  };
  const takeAll = (choice: Choice) => {
    if (!draft) return;
    // 从后往前换，前面的位置不受影响
    let now = draft;
    const result = api.current;
    if (!result) return;
    for (let ix = now.regions.length - 1; ix >= 0; ix--) {
      const region = now.regions[ix];
      const text = piece(now, ix, choice);
      result.replace(region.start, region.end, text);
      const regions = JSON.parse(conflict_replace(JSON.stringify(now.regions), ix, text.length)) as Range[];
      const choices = [...now.choices];
      choices[ix] = choice;
      now = { ...now, regions, choices };
    }
    setDraft({ ...now, value: result.value() });
  };
  const goTo = (ix: number, now = draft) => {
    if (!now || ix < 0 || ix >= now.regions.length) return;
    setFocus(ix);
    api.current?.reveal(now.regions[ix].start);
    compare.current?.querySelector(`[data-block="${ix}"]`)?.scrollIntoView({ block: "start" });
  };

  const back = () => go(gitUrl(repo, "/changes"));
  const save = async () => {
    if (!draft || !api.current) return;
    const text = api.current.value();
    if (left > 0) return fail(tf("{left} 处冲突未解决，请先解决。", { left }));
    if (conflict_has_marker(text)) return fail(t("仍有冲突标记，请删除后保存。"));
    const what = writeCall("repo.conflict.save", { path, hash: draft.hash });
    if (!what) return;
    setSaving(true);
    try {
      const bytes = file_encode(text, draft.encoding, draft.bom, draft.crlf);
      const end = await write(t("解决冲突"), what, { payload: bytes });
      if (!end.ok) return;
      setDraft(null);
      live.current = null;
      drafts.delete(key);
      selected.value = null;
      back();
    } finally {
      setSaving(false);
    }
  };

  const rows = useMemo<Row[]>(() => {
    if (!draft?.blocks) return [];
    const out: Row[] = [];
    const same = (from: number, to: number, first: boolean, last: boolean) => {
      // 开头一段只留后面几行，结尾一段只留前面几行，中间的留两头
      const head = first ? 0 : CONTEXT;
      const tail = last ? 0 : CONTEXT;
      if (to - from > head + tail + 1 && !unfolded.has(from)) {
        for (let line = from; line < from + head; line++) out.push({ kind: "same", line });
        out.push({ kind: "fold", key: from, from: from + head, to: to - tail });
        for (let line = to - tail; line < to; line++) out.push({ kind: "same", line });
      } else {
        for (let line = from; line < to; line++) out.push({ kind: "same", line });
      }
    };
    let next = 0;
    draft.blocks.forEach((block, ix) => {
      same(next, block.lines.start, ix === 0, false);
      out.push({ kind: "head", block: ix });
      const base = showBase && block.base ? block.base.end - block.base.start : 0;
      const height = Math.max(block.ours.end - block.ours.start, block.theirs.end - block.theirs.start, base, 1);
      for (let k = 0; k < height; k++) out.push({ kind: "pair", block: ix, k });
      next = block.lines.end;
    });
    same(next, draft.lines.length, draft.blocks.length === 0, true);
    return out;
  }, [draft?.blocks, draft?.lines, showBase, unfolded]);

  if (error) {
    return (
      <div class="mg">
        <div class="mg-bar">
          <b>{t("解决冲突")}</b>
          <span class="mg-path">{path}</span>
          <span class="sp" />
          <button class="btn" onClick={back}>
            {t("关闭")}
          </button>
        </div>
        <div class="empty">{error}</div>
      </div>
    );
  }
  if (!draft) return <div class="empty">{t("正在读取文件…")}</div>;

  const blocks = draft.blocks;
  const cols = showBase && draft.hasBase && !narrow.value ? 3 : narrow.value ? 1 : 2;
  const status = (ix: number): [string, string] => {
    const choice = draft.choices[ix];
    const still = open_(ix);
    if (still && choice === "manual") return [t("已手动修改，仍有冲突标记"), "warn"];
    if (still) return [t("未解决"), "warn"];
    if (choice === "current") return [t("已采纳当前"), "ok"];
    if (choice === "incoming") return [t("已采纳传入"), "ok"];
    if (choice === "both") return [t("已采纳两者"), "ok"];
    return [t("已手动修改"), "ok"];
  };
  const line = (ix: number | undefined) => (ix === undefined ? "" : (draft.lines[ix] ?? "").replace(/\n$/, ""));
  const cell = (range: Range | undefined, k: number, kind: string) => {
    const at = range && range.start + k < range.end ? range.start + k : undefined;
    return (
      <span class={`mg-c ${kind} ${at === undefined ? "pad" : ""}`}>
        <span class="mg-n">{at === undefined ? "" : at + 1}</span>
        <span class="mg-t">{line(at)}</span>
      </span>
    );
  };
  const resultLabel = !blocks || blocks.length === 0 ? t("结果 · 可编辑") : left === 0 ? t("结果 · 全部已解决") : tf("结果 · {left} 处未解决", { left });
  return (
    <div class="mg">
      <div class="mg-bar">
        <Icon name="merge" class="mg-ic" />
        <b>{t("解决冲突")}</b>
        <span class="mg-path" title={path}>
          <bdi>{path}</bdi>
        </span>
        <button class="btn pri" disabled={saving} onClick={() => void save()}>
          {t("保存并标记为已解决")}
        </button>
        <button class="btn ghost" title={t("返回「本地修改」，保留未保存的选择和编辑。")} onClick={back}>
          {t("关闭")}
        </button>
      </div>
      {/* 状态一行（同电脑版）：第几处、还剩几处没解决；下面是上一处、下一处、全部采纳、共同祖先 */}
      <div class="mg-tools">
        <span class={`mg-status ${left > 0 && blocks && blocks.length > 0 ? "warn" : ""}`}>
          {!blocks
            ? t("冲突标记不完整，无法对照。请删除结果中的冲突标记后保存。")
            : blocks.length === 0
              ? t("无冲突标记。请核对内容后保存。")
              : tf("冲突 {at}/{total} · {left} 处未解决", { at: focus + 1, total: blocks.length, left })}
        </span>
      {blocks && blocks.length > 0 && (
        <>
          <button class="ib" title={t("上一处冲突")} onClick={() => goTo((focus - 1 + blocks.length) % blocks.length)}>
            <Icon name="up" />
          </button>
          <button class="ib" title={t("下一处冲突")} onClick={() => goTo((focus + 1) % blocks.length)}>
            <Icon name="down" />
          </button>
          <button class="btn sm" onClick={() => takeAll("current")}>
            {t("全部采纳当前")}
          </button>
          <button class="btn sm" onClick={() => takeAll("incoming")}>
            {t("全部采纳传入")}
          </button>
          {!narrow.value && (
            <label class={`mg-check ${draft.hasBase ? "" : "off"}`} title={draft.hasBase ? t("冲突双方修改前的共同版本") : t("冲突后文件有改动或合并选项不兼容，无法对照共同祖先")}>
              <input type="checkbox" checked={showBase && draft.hasBase} disabled={!draft.hasBase} onChange={() => setShowBase(!showBase)} />
              {t("显示共同祖先")}
            </label>
          )}
          {narrow.value && (
            <div class="seg">
              <span class="mg-l">{t("对照：")}</span>
              <button class={side === "current" ? "on" : ""} onClick={() => setSide("current")}>
                {t("当前")}
              </button>
              <button class={side === "incoming" ? "on" : ""} onClick={() => setSide("incoming")}>
                {t("传入")}
              </button>
              {draft.hasBase && (
                <button class={side === "base" ? "on" : ""} onClick={() => setSide("base")}>
                  {t("共同祖先")}
                </button>
              )}
            </div>
          )}
        </>
      )}
      </div>
      {blocks && blocks.length > 0 && (
      <div class={`mg-compare cols${cols}`} ref={compare}>
        {rows.map((row) => {
            if (row.kind === "same") {
              return (
                <div class="mg-row same" key={`s${row.line}`}>
                  {Array.from({ length: cols }, (_, ix) => (
                    <span class="mg-c" key={ix}>
                      <span class="mg-n">{row.line + 1}</span>
                      <span class="mg-t">{line(row.line)}</span>
                    </span>
                  ))}
                </div>
              );
            }
            if (row.kind === "fold") {
              return (
                <button class="mg-fold" key={`f${row.key}`} onClick={() => setUnfolded(new Set([...unfolded, row.key]))}>
                  {tf("展开 {n} 行相同内容", { n: row.to - row.from })}
                </button>
              );
            }
            const block = blocks[row.block];
            if (row.kind === "head") {
              const [label, tone] = status(row.block);
              const chosen = draft.choices[row.block] !== null;
              const reset = chosen && (
                <button class="ib" title={t("恢复带冲突标记的原文")} onClick={() => take(row.block, null, false)}>
                  <Icon name="undo" />
                </button>
              );
              return (
                <div class={`mg-head ${row.block === focus ? "on" : ""}`} key={`h${row.block}`} data-block={row.block}>
                  <div class="mg-hl">
                    <b>{tf("第 {n} 处", { n: row.block + 1 })}</b>
                    <span class={`mg-st ${tone}`}>{label}</span>
                  </div>
                  {narrow.value ? (
                    <div class="mg-hb">
                      <button class="btn sm" title={t("采纳当前")} onClick={() => take(row.block, "current")}>
                        {t("当前")}
                      </button>
                      <button class="btn sm" title={t("采纳传入")} onClick={() => take(row.block, "incoming")}>
                        {t("传入")}
                      </button>
                      <button class="btn sm" title={t("采纳两者：先当前、后传入")} onClick={() => take(row.block, "both")}>
                        {t("两者")}
                      </button>
                      {reset}
                    </div>
                  ) : (
                    <div class={`mg-hc cols${cols}`}>
                      <span class="mg-side ours">
                        <span class="lb">{tf("当前 · {label}", { label: block.ours_label })}</span>
                        <button class="btn sm" onClick={() => take(row.block, "current")}>
                          {t("采纳当前")}
                        </button>
                      </span>
                      {cols === 3 && (
                        <span class="mg-side base" title={t("冲突双方修改前的共同版本")}>
                          <span class="lb">{t("共同祖先")}</span>
                        </span>
                      )}
                      <span class="mg-side theirs">
                        <span class="lb">{tf("传入 · {label}", { label: block.theirs_label })}</span>
                        <button class="btn sm" onClick={() => take(row.block, "incoming")}>
                          {t("采纳传入")}
                        </button>
                        <button class="btn sm" title={t("先当前、后传入")} onClick={() => take(row.block, "both")}>
                          {t("采纳两者")}
                        </button>
                        {reset}
                      </span>
                    </div>
                  )}
                </div>
              );
            }
            return (
              <div class="mg-row pair" key={`p${row.block}:${row.k}`}>
                {narrow.value ? (
                  side === "current" ? cell(block.ours, row.k, "ours") : side === "incoming" ? cell(block.theirs, row.k, "theirs") : cell(block.base, row.k, "base")
                ) : (
                  <>
                    {cell(block.ours, row.k, "ours")}
                    {cols === 3 && cell(block.base, row.k, "base")}
                    {cell(block.theirs, row.k, "theirs")}
                  </>
                )}
              </div>
            );
          })}
      </div>
      )}
      <div class="mg-rhead">
        <i class={`mg-dot ${left > 0 && blocks && blocks.length > 0 ? "warn" : "ok"}`} />
        <span>{resultLabel}</span>
      </div>
      <div class="mg-rbox">
        {mod ? (
          <mod.default
            key={key}
            value={draft.value}
            onReady={(ready) => {
              api.current = ready;
              ready.mark(draft.regions.filter((_, ix) => open_(ix)));
            }}
            onEdit={edited}
          />
        ) : (
          <div class="dnote">{t("正在读取…")}</div>
        )}
      </div>
    </div>
  );
}
