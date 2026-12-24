// SSH 主机页的「导入」「导出」（同电脑版 fr-ssh/src/ssh/import.rs、export.rs）。读、写都由网页连着的 kuaid 做：
// 程序存的会话读它那台上的，选的文件从浏览器传上去；读到的密码、私钥留在 kuaid（`hold`），应用时取回。
// 导出不带密码、Kuai 文件不带私钥（网页只写不读凭据）。
import type { ComponentChildren } from "preact";
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import { import_locked, import_sources, ssh_address } from "./core/fr_web";
import { Icon } from "./icons";
import { lang, t, tf } from "./i18n";
import { sink } from "./save";
import * as S from "./sshState";
import { call, core, hostName, tick } from "./state";
import { Dialog, fail, Popup, reason, useTrap } from "./ui";

type Source = string;

interface SourceRow {
  source: Source;
  label: string;
  file: boolean;
  folder: boolean;
  badge: string;
  color: string;
}

interface ImportKey {
  fingerprint: string;
  known?: boolean;
}

interface Candidate {
  name: string;
  destination: string;
  groups?: string[];
  has_password?: boolean;
  key?: ImportKey;
  existing?: string;
  on: boolean;
  jump_lost?: boolean;
}

interface Batch {
  items: Candidate[];
  groups?: { path: string[] }[];
  hold?: string;
  [key: string]: unknown;
}

interface ImportFile {
  path: string;
  data: string;
}

interface Imported {
  unsaved?: string[];
  unsaved_error?: string;
  unkeyed?: string[];
  key_error?: string;
}

// 同 fr_core::ssh_import 的 FILE_MAX、FILES_MAX、DEPTH_MAX、TOTAL_MAX
const FILE_MAX = 16 << 20;
const FILES_MAX = 4096;
const DEPTH_MAX = 8;
const TOTAL_MAX = 44 << 20;

type Grouping = "source" | "under" | "flat";

function b64(file: File): Promise<string> {
  return new Promise((done, bad) => {
    const reader = new FileReader();
    reader.onload = () => {
      const url = String(reader.result);
      done(url.slice(url.indexOf(",") + 1));
    };
    reader.onerror = () => bad(reader.error);
    reader.readAsDataURL(file);
  });
}

/** 选文件（`folder`：选文件夹，里面的带着相对路径）。取消了是 null。 */
function choose(folder: boolean): Promise<File[] | null> {
  return new Promise((done) => {
    const input = document.createElement("input");
    input.type = "file";
    if (folder) input.webkitdirectory = true;
    input.onchange = () => done(Array.from(input.files ?? []));
    input.oncancel = () => done(null);
    input.click();
  });
}

/** 选的文件读成要交给 kuaid 的（同电脑版：文件夹里太深、太大的不读，太多、合计太大时停下）。 */
async function readPicked(files: File[], folder: boolean): Promise<ImportFile[]> {
  if (!folder) {
    const file = files[0];
    if (file.size > FILE_MAX) throw new Error(t("文件过大"));
    return [{ path: file.name, data: await b64(file) }];
  }
  const out: ImportFile[] = [];
  let total = 0;
  for (const file of files) {
    // 相对选的文件夹：去掉最前面的文件夹名
    const rel = file.webkitRelativePath.split("/").slice(1);
    if (rel.length - 1 > DEPTH_MAX || file.size > FILE_MAX) continue;
    if (out.length >= FILES_MAX || total + file.size > TOTAL_MAX) break;
    total += file.size;
    out.push({ path: rel.join("/"), data: await b64(file) });
  }
  return out;
}

function Check(props: { on: boolean | null }) {
  return (
    <span class={`ick ${props.on === false ? "" : "on"}`}>
      {props.on !== false && <Icon name={props.on ? "check" : "min"} />}
    </span>
  );
}

/** 小标（同电脑版 import.rs 的 `chip`）。 */
function Chip(props: { text: string; kind?: "line" | "upd" | "new" | "warn" }) {
  return <em class={`ichip ${props.kind ?? ""}`}>{props.text}</em>;
}

/** 下拉按钮（同电脑版 `Button::outline().dropdown_caret`）：几项打勾选一个。 */
function Picker<T extends string>(props: { class?: string; icon?: string; label: string; items: [T, string][]; now: T; pick: (value: T) => void; up?: boolean }) {
  return (
    <Popup
      align="left"
      up={props.up}
      class="sshp-menu"
      button={(open, toggle) => (
        <button class={`sshp-pick ${props.class ?? ""} ${open ? "on" : ""}`} onClick={toggle}>
          {props.icon && <Icon name={props.icon} />}
          <span>{props.label}</span>
          <Icon name="down" class="cv" />
        </button>
      )}
    >
      {(close) =>
        props.items.map(([value, label]) => (
          <button
            key={value}
            class="mi"
            onClick={() => {
              close();
              props.pick(value);
            }}
          >
            {props.icon && <Icon name={props.icon} />}
            <span class="mt">{label}</span>
            {value === props.now && <Icon name="check" class="tick" />}
          </button>
        ))
      }
    </Popup>
  );
}

/** 一组里勾了几台：全勾 true，一台没勾 false，部分 null。 */
function tri(on: number, all: number): boolean | null {
  return on === 0 ? false : on === all ? true : null;
}

export function ImportDialog(props: { onClose: () => void }) {
  void lang.value;
  const sources = useMemo(() => JSON.parse(import_sources()) as SourceRow[], []);
  const [counts, setCounts] = useState<Record<Source, number> | null>(null);
  const [source, setSource] = useState<Source>("openssh");
  const [file, setFile] = useState<{ name: string; files: ImportFile[] } | null>(null);
  const [locked, setLocked] = useState(false);
  const [passphrase, setPassphrase] = useState("");
  const [batch, setBatch] = useState<Batch | null>(null);
  const [reading, setReading] = useState(false);
  const [error, setError] = useState("");
  const [on, setOn] = useState<boolean[]>([]);
  const [folded, setFolded] = useState<Set<string>>(new Set());
  const [search, setSearch] = useState("");
  const [grouping, setGrouping] = useState<Grouping>("source");
  const [passwords, setPasswords] = useState(true);
  const [keys, setKeys] = useState(true);
  const [applying, setApplying] = useState(false);
  const turn = useRef(0);
  const row = (name: Source) => sources.find((item) => item.source === name)!;

  const reset = () => {
    setFile(null);
    setLocked(false);
    setPassphrase("");
    setBatch(null);
    setError("");
    setOn([]);
    setFolded(new Set());
    setReading(false);
    turn.current += 1;
  };

  /** 读：选了文件的读文件，没选的读这台上那个程序存的。 */
  const read = async (from: Source, picked: { files: ImportFile[] } | null, secret = "") => {
    const mine = ++turn.current;
    setReading(true);
    setError("");
    try {
      const got = await call<Batch>("ssh.import.read", {
        source: from,
        files: picked?.files ?? [],
        passphrase: secret,
        hold: true,
      });
      if (turn.current !== mine) return;
      setBatch(got);
      setOn(got.items.map((item) => item.on));
      setLocked(false);
    } catch (err) {
      if (turn.current !== mine) return;
      setError(reason(err));
    } finally {
      if (turn.current === mine) setReading(false);
    }
  };

  // 打开时：数这台上各程序存着几台，挑第一个有的读
  useEffect(() => {
    void call<{ found: { source: Source; count: number }[] }>("ssh.import.scan").then(
      (got) => {
        const found = Object.fromEntries(got.found.map((item) => [item.source, item.count]));
        setCounts(found);
        const first = sources.find((item) => !item.file && found[item.source] !== undefined)?.source ?? "openssh";
        setSource(first);
        void read(first, null);
      },
      () => setCounts({}),
    );
  }, []);

  const pickSource = (next: Source) => {
    reset();
    setSearch("");
    setSource(next);
    if (row(next).file) void pickFile(next);
    else void read(next, null);
  };

  /** 「选择文件…」：在这台电脑上选（会话一个文件一个的程序选文件夹）。 */
  const pickFile = async (from: Source) => {
    const folder = row(from).folder;
    const files = await choose(folder);
    if (!files || files.length === 0) return;
    let picked: ImportFile[];
    try {
      picked = await readPicked(files, folder);
    } catch (err) {
      setError(reason(err));
      return;
    }
    const name = folder ? files[0].webkitRelativePath.split("/")[0] : files[0].name;
    reset();
    setSource(from);
    setFile({ name, files: picked });
    // 加了密的 Kuai 文件：先填口令
    if (from === "kuai" && import_locked(await files[0].text())) {
      setLocked(true);
      return;
    }
    void read(from, { files: picked });
  };

  const items = batch?.items ?? [];
  const query = search.trim().toLowerCase();
  const shown = items
    .map((_, at) => at)
    .filter((at) => !query || items[at].name.toLowerCase().includes(query) || items[at].destination.toLowerCase().includes(query));
  const picked = items.filter((_, at) => on[at]);
  const setMany = (ats: number[], value: boolean) =>
    setOn((now) => now.map((was, at) => (ats.includes(at) ? value : was)));
  const flip = (ats: number[]) => setMany(ats, ats.filter((at) => on[at]).length < ats.length);

  const apply = async () => {
    if (!batch || picked.length === 0) return;
    const label = row(source).label;
    const out: Batch = { ...batch, items: [] };
    delete out.skipped;
    for (const item of picked) {
      const next = { ...item, groups: [...(item.groups ?? [])] };
      if (grouping === "under") next.groups.unshift(label);
      if (grouping === "flat") next.groups = [];
      // 不要密码：kuaid 就不取回
      if (!passwords) next.has_password = false;
      // 没勾「密钥」：Kuai 里已有的照样用，没有的不导
      if (!keys && next.key && !next.key.known) delete next.key;
      out.items.push(next);
    }
    if (grouping === "under") out.groups = (batch.groups ?? []).map((group) => ({ ...group, path: [label, ...group.path] }));
    setApplying(true);
    setError("");
    try {
      const done = await call<Imported>("ssh.import.apply", out);
      S.scope.value = "all";
      props.onClose();
      // 主机导入了，密码、私钥有没存成的：说一声
      const problems: string[] = [];
      if (done.unsaved_error) problems.push(tf("{names} 的密码未保存：{err}", { names: (done.unsaved ?? []).join(t("、")), err: done.unsaved_error }));
      if (done.key_error) problems.push(tf("{names} 的密钥未导入：{err}", { names: (done.unkeyed ?? []).join(t("、")), err: done.key_error }));
      if (problems.length > 0) fail(problems.join("\n"));
    } catch (err) {
      setError(reason(err));
    } finally {
      setApplying(false);
    }
  };

  const ready = items.length > 0 && !locked;
  const withPassword = picked.filter((item) => item.has_password).length;
  const withKey = picked.filter((item) => item.key && !item.key.known).length;
  const scanned = counts !== null;
  const programs = sources.filter((item) => !item.file);
  // 有的程序在前，没有的灰着在后
  const ordered = [
    ...programs.filter((item) => !scanned || counts![item.source] !== undefined),
    ...programs.filter((item) => scanned && counts![item.source] === undefined),
  ];
  const sourceRow = (item: SourceRow) => {
    const missing = !item.file && scanned && counts![item.source] === undefined;
    const color = missing ? "var(--dim)" : item.color;
    return (
      <button key={item.source} class={`isrc ${source === item.source ? "on" : ""} ${missing ? "miss" : ""}`} onClick={() => pickSource(item.source)}>
        <i class="ibadge" style={{ color, background: `color-mix(in srgb, ${color} 17%, transparent)` }}>
          {item.badge}
        </i>
        <span class="ilabel">{item.file ? `${item.label}…` : item.label}</span>
        {counts?.[item.source] !== undefined && <span class="icnt">{counts[item.source]}</span>}
      </button>
    );
  };
  const groupings: [Grouping, string][] = [
    ["source", t("按来源")],
    ["under", tf("归入「{s}」", { s: row(source).label })],
    ["flat", t("不分组")],
  ];
  // 读哪台（同电脑版）：网页读的是它连着的这台（经别的主机读，读到的密码、私钥要 kuaid 转交，还不支持）
  const home = hostName();

  return (
    <ImportShell onClose={props.onClose}>
      <div class="imp">
        <div class="isrcs">
          <div class="ihost">
            <Picker class="wide" icon="server" label={home} items={[[home, home]]} now={home} pick={() => undefined} />
          </div>
          {ordered.map(sourceRow)}
          <h5>{t("从文件")}</h5>
          {sources.filter((item) => item.file).map(sourceRow)}
        </div>
        <div class="iprev">
          <Preview
            source={row(source)}
            reading={reading || (!scanned && !row(source).file)}
            file={file}
            locked={locked}
            passphrase={passphrase}
            setPassphrase={setPassphrase}
            unlock={() => file && passphrase && void read(source, file, passphrase)}
            error={error}
            batch={batch}
            choose={() => void pickFile(source)}
          >
            {batch && items.length > 0 && (
              <Tree
                title={file?.name ?? row(source).label}
                items={items}
                shown={shown}
                on={on}
                flip={flip}
                folded={folded}
                fold={(key) => {
                  const next = new Set(folded);
                  if (!next.delete(key)) next.add(key);
                  setFolded(next);
                }}
                search={search}
                setSearch={setSearch}
              />
            )}
          </Preview>
        </div>
      </div>
      <div class="ifoot">
        {ready && (
          <>
            <span class="ilbl">{t("分组|复数")}</span>
            <Picker class="sm" label={groupings.find(([key]) => key === grouping)![1]} items={groupings} now={grouping} pick={setGrouping} up />
            {withPassword > 0 && (
              <button class="itog" onClick={() => setPasswords(!passwords)}>
                <Check on={passwords} />
                {t("密码|复数")}
                <span class="icnt">{withPassword}</span>
              </button>
            )}
            {withKey > 0 && (
              <button class="itog" onClick={() => setKeys(!keys)}>
                <Check on={keys} />
                {t("密钥|复数")}
                <span class="icnt">{withKey}</span>
              </button>
            )}
          </>
        )}
        <span class="sp" />
        <button class="btn" onClick={props.onClose}>
          {t("取消")}
        </button>
        <button class="btn pri" disabled={picked.length === 0 || applying} onClick={() => void apply()}>
          {applying && <i class="spin sm" />}
          {picked.length === 0 ? t("导入") : tf("导入 {n} 台", { n: picked.length })}
        </button>
      </div>
    </ImportShell>
  );
}

/** 导入的对话框（同电脑版：940 宽、没有通用内边距，自己画 52 高的页头、62 高的页脚，高随窗口）。 */
function ImportShell(props: { onClose: () => void; children: ComponentChildren }) {
  const box = useRef<HTMLDivElement>(null);
  useTrap(box);
  useEffect(() => {
    const key = (event: KeyboardEvent) => event.key === "Escape" && props.onClose();
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, []);
  return (
    <div class="dim" onMouseDown={(event) => event.target === event.currentTarget && props.onClose()}>
      <div class="dlg sshp-imp" ref={box} tabIndex={-1} role="dialog" aria-modal="true" aria-label={t("导入")}>
        <div class="sshp-ihead">
          <b>{t("导入")}</b>
          <button class="ib" title={t("关闭")} onClick={props.onClose}>
            <Icon name="x" />
          </button>
        </div>
        {props.children}
      </div>
    </div>
  );
}

/** 右边：读到的，或者选文件、填口令、没找到。 */
function Preview(props: {
  source: SourceRow;
  reading: boolean;
  file: { name: string } | null;
  locked: boolean;
  passphrase: string;
  setPassphrase: (text: string) => void;
  unlock: () => void;
  error: string;
  batch: Batch | null;
  choose: () => void;
  children: ComponentChildren;
}) {
  // 口令不对：全选口令框，重输直接盖掉（同电脑版）
  const pass = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (props.locked && props.error) pass.current?.select();
  }, [props.error]);
  const choose = (
    <button class="btn" onClick={props.choose}>
      {t("选择文件…")}
    </button>
  );
  if (props.reading) {
    return (
      <div class="iempty">
        <span>
          <i class="spin sm" />
          {t("正在读取…")}
        </span>
      </div>
    );
  }
  if (props.locked) {
    return (
      <div class="iempty">
        <span class="ifile">
          <Icon name="file" />
          <b>{props.file?.name}</b>
          <Chip text={t("已加密")} />
        </span>
        <form
          class="ipass"
          onSubmit={(event) => {
            event.preventDefault();
            props.unlock();
          }}
        >
          <label>
            {t("口令")}
            <input
              class="field"
              type="password"
              autoFocus
              ref={pass}
              value={props.passphrase}
              onInput={(event) => props.setPassphrase(event.currentTarget.value)}
            />
          </label>
          <button class="btn pri" disabled={!props.passphrase}>
            {t("打开")}
          </button>
        </form>
        {props.error && <p class="iwhy bad">{props.error}</p>}
      </div>
    );
  }
  if (props.error) {
    return (
      <div class="iempty">
        <p class="iwhy bad">{props.error}</p>
        {choose}
      </div>
    );
  }
  if (!props.batch) {
    const format =
      props.source.source === "csv"
        ? t("名称,主机地址,端口,用户名,分组")
        : props.source.source === "kuai"
          ? t("Kuai 导出的文件（.kuai）")
          : t("electerm 导出的书签（.json）");
    return (
      <div class="iempty">
        <code class="iformat">{format}</code>
        {choose}
      </div>
    );
  }
  if (props.batch.items.length === 0) {
    return (
      <div class="iempty">
        <p class="iwhy">{props.file ? tf("{name} 中没有可导入的主机", { name: props.file.name }) : t("未找到可导入的主机")}</p>
        {choose}
      </div>
    );
  }
  return <>{props.children}</>;
}

/** 读到的：顶上一行全选、来源、搜索；下面按文件夹分好。 */
function Tree(props: {
  title: string;
  items: Candidate[];
  shown: number[];
  on: boolean[];
  flip: (ats: number[]) => void;
  folded: Set<string>;
  fold: (key: string) => void;
  search: string;
  setSearch: (text: string) => void;
}) {
  void tick.value;
  const { items, shown, on } = props;
  // 文件夹：按来源里的先后，未分组的在最后
  const folders: string[][] = [];
  for (const at of shown) {
    const path = items[at].groups ?? [];
    if (!folders.some((have) => have.join("\u0000") === path.join("\u0000"))) folders.push(path);
  }
  folders.sort((a, b) => Number(a.length === 0) - Number(b.length === 0));
  const fresh = JSON.parse(core()?.ssh_import_fresh(JSON.stringify(folders)) ?? "[]") as boolean[];
  const count = (ats: number[]) => ats.filter((at) => on[at]).length;
  return (
    <div class="itree">
      <div class="ihead" onClick={() => props.flip(shown)}>
        <Check on={tri(count(shown), shown.length)} />
        <b title={props.title}>{props.title}</b>
        <span class="icnt">{tf("{n} 台", { n: items.length })}</span>
        <span class="sp" />
        <label class="gfilter" onClick={(event) => event.stopPropagation()}>
          <Icon name="search" />
          <input placeholder={t("搜索")} value={props.search} onInput={(event) => props.setSearch(event.currentTarget.value)} />
        </label>
      </div>
      <div class="ilist">
        {folders.map((folder, index) => {
          const key = folder.join("\u0000");
          const members = shown.filter((at) => (items[at].groups ?? []).join("\u0000") === key);
          const shut = props.folded.has(key);
          return (
            <div key={key}>
              <div class="ifold" onClick={() => props.flip(members)}>
                <span
                  class="ichev"
                  onClick={(event) => {
                    event.stopPropagation();
                    props.fold(key);
                  }}
                >
                  <Icon name={shut ? "right" : "down"} />
                </span>
                <Check on={tri(count(members), members.length)} />
                <Icon name="folder" />
                <span class="iname" title={folder.join(" › ")}>
                  {folder.length === 0 ? t("未分组") : folder.join(" › ")}
                </span>
                {fresh[index] && <Chip text={t("新分组")} kind="new" />}
                <span class="sp" />
                <span class="icnt">{members.length}</span>
              </div>
              {!shut &&
                members.map((at) => {
                  const item = items[at];
                  const address = ssh_address(item.destination);
                  const auth = item.key ? t("密钥") : item.has_password ? t("密码") : "";
                  return (
                    <div key={at} class={`iitem ${item.existing ? "old" : ""}`} onClick={() => props.flip([at])}>
                      <Check on={on[at]} />
                      <span class="iname" title={item.name}>
                        {item.name}
                      </span>
                      <span class="iaddr" title={address}>
                        {address}
                      </span>
                      <span class="iauth">{auth && <Chip text={auth} />}</span>
                      <span class="istate">
                        {item.existing ? (
                          <Chip text={on[at] ? t("将更新") : t("已存在")} kind={on[at] ? "upd" : "line"} />
                        ) : item.jump_lost ? (
                          <Chip text={t("跳板机未导入")} kind="warn" />
                        ) : null}
                      </span>
                    </div>
                  );
                })}
            </div>
          );
        })}
      </div>
    </div>
  );
}

// ---------- 导出 ----------

type Format = "kuai" | "openssh" | "csv";

interface ExportView {
  scopes: { key: string; label: string; hosts: string[] }[];
  parts: { part: string; label: string; count: number; usable: boolean; web_blocked: boolean }[];
}

/** 「导出」：范围、格式、带哪些；由这台 kuaid 写好，浏览器下载。 */
export function ExportDialog(props: { group: string; picked: string[]; onClose: () => void }) {
  void tick.value;
  void lang.value;
  const [scope, setScope] = useState(props.picked.length >= 2 ? "picked" : props.group ? "group" : "all");
  const [format, setFormat] = useState<Format>("kuai");
  const [off, setOff] = useState<string[]>([]);
  const [saved, setSaved] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  useEffect(() => {
    void call<{ items: string[] }>("ssh.secret.list").then(
      (got) => setSaved(got.items),
      () => undefined,
    );
  }, []);
  const board = core();
  if (!board) return null;
  const view = JSON.parse(
    board.ssh_export_view(props.group, JSON.stringify(props.picked), scope, format, JSON.stringify(saved)),
  ) as ExportView;
  const current = view.scopes.find((row) => row.key === scope) ?? view.scopes[0];
  const included = (part: string) => view.parts.some((row) => row.part === part && row.usable && !off.includes(part));
  const go = async () => {
    setBusy(true);
    setError("");
    try {
      const done = await call<{ name: string; data: string }>("ssh.export", {
        format,
        hosts: current.hosts,
        groups: included("groups"),
        snippets: included("snippets"),
        forwards: included("forwards"),
        keys: included("keys"),
        passwords: false,
        passphrase: "",
      });
      // 在这台电脑上选存到哪（浏览器不让选的直接下载）；取消了留在对话框里（同电脑版）
      const out = await sink(done.name, true);
      if (!out) return;
      await out.write(Uint8Array.from(atob(done.data), (char) => char.charCodeAt(0)));
      await out.close();
      props.onClose();
    } catch (err) {
      setError(reason(err));
    } finally {
      setBusy(false);
    }
  };
  const blocked = view.parts.some((row) => row.web_blocked && row.count > 0);
  const formats: [Format, string][] = [
    ["kuai", t("Kuai 文件")],
    ["openssh", t("OpenSSH 配置")],
    ["csv", "CSV"],
  ];
  return (
    <Dialog title={t("导出")} onClose={props.onClose}>
      <div class="exp">
        <div class="exr">
          <span class="exl">{t("范围")}</span>
          <span class="ssht-segs">
            {view.scopes.map((row) => (
              <button key={row.key} class={row.key === current.key ? "on" : ""} onClick={() => setScope(row.key)}>
                {`${row.label}  ${row.hosts.length}`}
              </button>
            ))}
          </span>
        </div>
        <div class="exr">
          <span class="exl">{t("格式")}</span>
          <span class="ssht-segs">
            {formats.map(([key, label]) => (
              <button key={key} class={format === key ? "on" : ""} onClick={() => setFormat(key)}>
                {label}
              </button>
            ))}
          </span>
        </div>
        <div class="exr">
          <span class="exl">{t("包含")}</span>
          <span class="exparts">
            {view.parts.map((row) => (
              <button
                key={row.part}
                class={`itog ${row.usable ? "" : "off"}`}
                disabled={!row.usable}
                title={row.web_blocked && row.count > 0 ? t("网页端不导出密码和私钥") : undefined}
                onClick={() => setOff(off.includes(row.part) ? off.filter((part) => part !== row.part) : [...off, row.part])}
              >
                <Check on={row.usable && !off.includes(row.part)} />
                {row.label}
                <span class="icnt">{row.count}</span>
              </button>
            ))}
          </span>
        </div>
        {blocked && <p class="exnote">{t("网页端不导出密码和私钥")}</p>}
        {error && <p class="ierr">{error}</p>}
        <div class="exbtns">
          <button class="btn" onClick={props.onClose}>
            {t("取消")}
          </button>
          <button class="btn pri" disabled={current.hosts.length === 0 || busy} onClick={() => void go()}>
            {busy && <i class="spin sm" />}
            {t("导出…")}
          </button>
        </div>
      </div>
    </Dialog>
  );
}
