// 插件要人填的几样画成表单（同电脑版 fr-ui/src/plugin_form.rs）：通知渠道、触发器的参数、插件的设置、插件的
// 页面、插件途中问人的共用。有哪几格、写什么由核心算（`form_cells`），存的时候交给 `form_submit` 这些收。
import type { ComponentChildren } from "preact";
import { useEffect, useLayoutEffect, useRef, useState } from "preact/hooks";
import type { Conn } from "./conn";
import "./pluginForm.css";
import { form_cells, form_cleared, form_submit, secret_source_name, secret_text } from "./core/fr_web";
import { t, tf } from "./i18n";
import { Icon } from "./icons";
import { viewTabs } from "./pluginOpen";
import { SecretPick } from "./SecretPick";
import { call, machine } from "./state";
import { shared, useSync } from "./sync";
import { menu, reason, Switch } from "./ui";

/** 清单里声明的一个字段；内容只有核心认得，原样传。 */
export type FormField = Record<string, unknown> & { id: string };
/** 字段的编号 → 值（文字、数字、开关） */
export type FormValues = Record<string, unknown>;
/** 字段的编号 → 格里写着的（开关是 "true"、"false"） */
export type Typed = Record<string, string>;

/** 写成引用的密码：向哪个密钥来源（`插件/编号`）取哪一条。 */
export interface SecretRef {
  from: string;
  name: string;
}

/** 插件装在哪台主机上：到那台的连接、它的机器标识。不写的是现在看着的这台。 */
export interface Where {
  conn: Conn;
  machine: string;
}

/** 选项由插件现给的格去问谁：哪个插件的哪一样（`种类/编号`，插件的设置是 `setting`）；`saved` 是改的哪一份。 */
export interface FieldSource {
  plugin: string;
  of: string;
  saved?: string;
}

/** 编号是 `插件/编号` 的一样（`kind`：notify、trigger…），它的字段去问谁；`saved` 是改的哪一份。 */
export function sourceOf(kind: string, key: string, saved?: string): FieldSource {
  const at = key.indexOf("/");
  return { plugin: key.slice(0, at), of: `${kind}/${key.slice(at + 1)}`, saved };
}

/** 表单上的一格（同核心 `form::Cell`）。 */
export interface FormCell {
  id: string;
  label: string;
  kind: "text" | "secret" | "bool" | "choice" | "number";
  required: boolean;
  options: { value: string; label: string }[];
  text: string;
  /** 密码类的写成了引用 */
  from?: SecretRef | null;
  /** 密码类的存着值：空着是不改 */
  stored?: boolean;
  placeholder: string;
  hint: string;
  /** 收进「高级选项」 */
  advanced?: boolean;
  /** 选项问插件要（[`FieldSource`]），也能手填 */
  source?: boolean;
  /** 能写几行 */
  multiline?: boolean;
  /** 各台分别填写的：开着同步的，名字后面写「仅此主机」 */
  local?: boolean;
  /** 填的是哪台主机的，写在框的左边 */
  host?: string;
  /** 和上一格是同一项，换了一台主机：名字不再写 */
  again?: boolean;
}

/** 字段和存着的值列成各格；`set` 是已经填了的密码类。 */
export function formCells(fields: FormField[], values: FormValues = {}, set: string[] = []): FormCell[] {
  return JSON.parse(form_cells(JSON.stringify(fields), JSON.stringify(values), JSON.stringify(set))) as FormCell[];
}

/** 打开时各格里写着的。 */
export function typedOf(cells: FormCell[]): Typed {
  return Object.fromEntries(cells.map((cell) => [cell.id, cell.text]));
}

/** 收成值；没填对的抛出，说明是哪一项。 */
export function formSubmit(fields: FormField[], typed: Typed, set: string[] = []): FormValues {
  const got = JSON.parse(form_submit(JSON.stringify(fields), JSON.stringify(typed), JSON.stringify(set))) as { ok?: FormValues; error?: string };
  if (!got.ok) throw new Error(got.error);
  return got.ok;
}

/** 一行：左边名字，右边是框。「名称」这类不是插件声明的项也用它，和表单对齐。`aside` 是名字右边的小按钮（名字在
 *  上面时），名字在左边时排在框下面。 */
export function FormRow(props: {
  label: string;
  required?: boolean;
  hint?: string;
  error?: string;
  aside?: ComponentChildren;
  /** 各台分别填写的 */
  own?: boolean;
  /** 填的是哪台主机的 */
  host?: string;
  /** 和上一行是同一项 */
  again?: boolean;
  children: ComponentChildren;
}) {
  return (
    <div class={`pfm-r ${props.again ? "again" : ""}`}>
      <span class="pfm-l">
        {!props.again && props.label}
        {!props.again && props.required && <i>*</i>}
        {props.own && <small>{t("仅此主机")}</small>}
      </span>
      <div class="pfm-c">
        {props.host ? (
          <span class="pfm-h">
            <small title={props.host}>{props.host}</small>
            <span>{props.children}</span>
          </span>
        ) : (
          props.children
        )}
        {props.aside && <span class="pfm-x">{props.aside}</span>}
        {props.error && (
          <small class="pfm-e" role="alert">
            {props.error}
          </small>
        )}
        {props.hint && <small>{props.hint}</small>}
      </div>
    </div>
  );
}

export function refOf(text: string): SecretRef | null {
  if (!text.startsWith("{")) return null;
  try {
    const one = JSON.parse(text) as SecretRef;
    return typeof one.from === "string" && typeof one.name === "string" ? one : null;
  } catch {
    return null;
  }
}

/** 一格密码：自己填，或者写成引用（只写取自哪个来源的哪一条）。存着的不读出来，能清掉。 */
export function SecretRow(props: {
  cell: FormCell;
  value: string;
  error?: string;
  /** 清掉以后格子里写的；不写的是空的 */
  gone?: string;
  refs: boolean;
  own?: boolean;
  where?: Where;
  /** 存着的点「显示」时怎么读；不写的只看得到这次填的 */
  read?: () => Promise<string>;
  /** 读出来写进格子的：没再改的不算填过，记着的那边告诉外面 */
  onSeen?: (text: string) => void;
  onChange: (value: string) => void;
}) {
  const { cell, value, onChange } = props;
  const machineId = props.where?.machine ?? machine();
  const [shown, setShown] = useState(false);
  const [seen, setSeen] = useState("");
  const [reading, setReading] = useState(false);
  const [unread, setUnread] = useState("");
  const [picking, setPicking] = useState<{ key: string; name: string } | null>(null);
  const latest = useRef(value);
  latest.current = value;
  // 清掉以后又填、又删空：还是清掉。存好了、放弃了（外面把这一格换成空的）从头算
  const [dropped, setDropped] = useState(false);
  useEffect(() => {
    if (value === "") setDropped(false);
    // 读出来的存好了、放弃了、清掉了：又是没显示的样子
    if (seen && (value === "" || value === form_cleared())) {
      setSeen("");
      setShown(false);
    }
  }, [value]);
  const cleared = value === form_cleared();
  // 读出来、没再改的，和没填过一样
  const kept = !value || (seen !== "" && value === seen);
  const see = async () => {
    setUnread("");
    if (shown || value || !cell.stored || !props.read) return setShown(!shown);
    setReading(true);
    try {
      const text = await props.read();
      // 读着的时候填了的不盖
      if (!latest.current) {
        setSeen(text);
        props.onSeen?.(text);
        onChange(text);
      }
      setShown(true);
    } catch (err) {
      setUnread(reason(err));
    }
    setReading(false);
  };
  const ref = value ? refOf(value) : (cell.from ?? null);
  const sources = props.refs ? viewTabs("secret", machineId) : [];
  const clear = () => {
    setDropped(Boolean(cell.stored));
    onChange(cell.stored ? form_cleared() : "");
  };
  const source = ref ? secret_source_name(machineId, ref.from) : "";
  const pick = (event: MouseEvent) => {
    const known = ref && sources.find((one) => one.key === ref.from);
    if (known) return setPicking(known);
    if (sources.length === 1) return setPicking(sources[0]);
    menu(
      event.currentTarget as HTMLElement,
      sources.map((one) => ({ text: one.name, run: () => setPicking(one) })),
    );
  };
  const clearable = ref || (cell.stored && !cell.required && kept);
  const pickable = !ref && sources.length > 0 && (kept || cleared);
  const aside = (clearable || pickable) && (
    <>
      {clearable && (
        <button type="button" class="lnk" onClick={clear}>
          {t("清除")}
        </button>
      )}
      {pickable && (
        <button type="button" class="lnk" onClick={pick}>
          {sources.length === 1 ? tf("从 {name} 获取…", { name: sources[0].name }) : t("从密钥来源获取…")}
        </button>
      )}
    </>
  );
  return (
    <FormRow label={cell.label} required={cell.required} own={props.own} hint={cell.hint} error={props.error ?? (unread || undefined)} aside={aside}>
      {ref ? (
        <button type="button" class="field pfm-ref" title={`${source} · ${ref.name}`} disabled={sources.length === 0} onClick={pick}>
          <Icon name="keyRound" />
          <span>{source}</span>
          <b>{ref.name}</b>
        </button>
      ) : (
        <div class="pfm-s">
          <input
            class="field"
            type={(shown ? "text" : "password") as "text"}
            autoComplete="new-password"
            aria-label={cell.label}
            placeholder={cleared || dropped ? (props.gone ?? "") : cell.placeholder}
            value={cleared ? "" : value}
            onInput={(event) => onChange(event.currentTarget.value || (dropped ? form_cleared() : ""))}
          />
          <button type="button" class="ib" tabIndex={-1} title={shown ? t("隐藏|按钮") : t("显示")} disabled={reading} onClick={() => void see()}>
            {reading ? <i class="spin sm" /> : <Icon name={shown ? "eyeOff" : "eye"} />}
          </button>
        </div>
      )}
      {picking && (
        <SecretPick
          source={picking}
          conn={props.where?.conn}
          chosen={ref?.from === picking.key ? ref.name : ""}
          onPick={(name) => onChange(secret_text(picking.key, name))}
          onClose={() => setPicking(null)}
        />
      )}
    </FormRow>
  );
}

interface Option {
  value: string;
  text?: string;
  detail?: string;
}

/** 选项由插件现给的一格：点开、打字时去问，选一个，也能手填。 */
/** 选项的列表最高多高 */
const LIST = 212;

/** 包着它、自己会滚的那一层。 */
function scroller(el: HTMLElement): HTMLElement | null {
  let up = el.parentElement;
  while (up && !/auto|scroll/.test(getComputedStyle(up).overflowY)) up = up.parentElement;
  return up;
}

/** 列表照框的位置浮在最上面：弹层、对话框自己会滚，画在里面会被剪掉。下面放不了几行时往上开：不看有几项，免得读到了
 *  再跳一下。 */
function useFloat(open: boolean, box: { current: HTMLElement | null }, list: { current: HTMLElement | null }): void {
  useLayoutEffect(() => {
    const el = list.current;
    const input = box.current;
    if (!open || !el || !input) return;
    const outer = scroller(input);
    const place = () => {
      const at = input.getBoundingClientRect();
      const under = window.innerHeight - at.bottom - 12;
      const above = at.top - 12;
      const up = under < 150 && above > under;
      const [near, far] = up ? (["bottom", "top"] as const) : (["top", "bottom"] as const);
      Object.assign(el.style, { left: "0px", [near]: "0px", [far]: "auto", width: `${at.width}px`, maxHeight: `${Math.min(LIST, up ? above : under)}px` });
      // 从哪算起不一定是窗口左上角：外面有一层是容器查询的，从那一层算
      const from = el.getBoundingClientRect();
      el.style.left = `${at.left - from.left}px`;
      el.style[near] = `${up ? from.bottom - at.top + 4 : at.bottom + 4 - from.top}px`;
      // 框滚出去了，列表不单独留在外面
      const frame = outer?.getBoundingClientRect();
      el.style.visibility = frame && (at.bottom <= frame.top || at.top >= frame.bottom) ? "hidden" : "";
    };
    place();
    const watch = new ResizeObserver(place);
    watch.observe(el);
    watch.observe(input);
    window.addEventListener("scroll", place, true);
    window.addEventListener("resize", place);
    return () => {
      watch.disconnect();
      window.removeEventListener("scroll", place, true);
      window.removeEventListener("resize", place);
    };
  }, [open]);
}

function Combo(props: { cell: FormCell; value: string; ask: (query: string) => Promise<Option[]>; onChange: (value: string) => void }) {
  const { cell, value, onChange } = props;
  const [open, setOpen] = useState(false);
  const [found, setFound] = useState<{ items?: Option[]; error?: string }>({});
  const [at, setAt] = useState(-1);
  // 从列表里选的那一项：存的是它的值，名字写在框下面。一开始就有值的问一次
  const [picked, setPicked] = useState<Option | null>(null);
  useEffect(() => {
    let gone = false;
    if (value) {
      props.ask("").then(
        (items) => gone || setPicked((now) => now ?? items.find((one) => one.value === value) ?? null),
        () => undefined,
      );
    }
    return () => {
      gone = true;
    };
  }, []);
  // 问的是第几次：慢的那次回来时已经换了字的不要
  const turn = useRef(0);
  const timer = useRef<number | undefined>(undefined);
  const box = useRef<HTMLSpanElement>(null);
  const line = useRef<HTMLSpanElement>(null);
  const list = useRef<HTMLDivElement>(null);
  useFloat(open, line, list);
  const load = (query: string) => {
    const now = ++turn.current;
    setFound((old) => (old.error ? {} : old));
    props.ask(query).then(
      (items) => now === turn.current && (setFound({ items }), setAt(-1)),
      (err) => now === turn.current && setFound({ error: reason(err) }),
    );
  };
  const show = () => {
    setFound({});
    setOpen(true);
    load("");
  };
  useEffect(() => {
    if (!open) return;
    const down = (event: MouseEvent) => !box.current?.contains(event.target as Node) && setOpen(false);
    window.addEventListener("mousedown", down, true);
    return () => window.removeEventListener("mousedown", down, true);
  }, [open]);
  useEffect(
    () => () => {
      turn.current += 1;
      window.clearTimeout(timer.current);
    },
    [],
  );
  useEffect(() => {
    if (at >= 0) list.current?.querySelector(".prow.on")?.scrollIntoView({ block: "nearest" });
  }, [at]);
  const items = found.items ?? [];
  const pick = (one: Option) => {
    onChange(one.value);
    setPicked(one);
    setOpen(false);
  };
  const key = (event: KeyboardEvent) => {
    if (event.isComposing) return;
    if (event.key === "Escape" && open) {
      // 这一下只收起列表，不关对话框
      event.stopPropagation();
      setOpen(false);
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (!open) return show();
      const step = event.key === "ArrowDown" ? 1 : -1;
      if (items.length > 0) setAt((at + step + items.length) % items.length);
    } else if (event.key === "Enter" && open && items[at]) {
      event.preventDefault();
      pick(items[at]);
    }
  };
  const name = picked?.value === value && picked.text !== value ? picked.text : "";
  return (
    <span class="pfm-combo" ref={box}>
      <span class="pfm-in" ref={line}>
        <input
          class="field"
          role="combobox"
          aria-expanded={open}
          aria-label={cell.label}
          autocomplete="off"
          placeholder={cell.placeholder}
          value={value}
          onInput={(event) => {
            const text = event.currentTarget.value;
            onChange(text);
            setOpen(true);
            window.clearTimeout(timer.current);
            timer.current = window.setTimeout(() => load(text), 250);
          }}
          onKeyDown={key}
        />
        <button type="button" class="ib" tabIndex={-1} title={t("选择")} onClick={() => (open ? setOpen(false) : show())}>
          <Icon name="down" />
        </button>
        {open && (
          <div class="pop left pfm-pop" ref={list}>
            {found.error ? (
              <div class="pfm-msg">
                <Icon name="warn" />
                <span>{tf("读取失败：{err}", { err: found.error })}</span>
                <button type="button" class="btn xs" onClick={() => load(value)}>
                  {t("重试")}
                </button>
              </div>
            ) : !found.items ? (
              <div class="pfm-msg">
                <i class="spin sm" />
                <span>{t("正在读取…")}</span>
              </div>
            ) : items.length === 0 ? (
              <div class="pfm-msg">
                <span>{t("没有匹配的选项")}</span>
              </div>
            ) : (
              items.map((one, index) => (
                <button
                  key={one.value}
                  type="button"
                  class={`prow ${index === at || (at < 0 && one.value === value) ? "on" : ""}`}
                  title={[one.text || one.value, one.detail].filter(Boolean).join(" · ")}
                  onClick={() => pick(one)}
                >
                  <span class="pn">{one.text || one.value}</span>
                  {one.detail && <span class="psub">{one.detail}</span>}
                  {one.value === value && <Icon name="check" class="pck" />}
                </button>
              ))
            )}
          </div>
        )}
      </span>
      {name && <small title={name}>{name}</small>}
    </span>
  );
}

/** 选项少、字短的排成一排（整页的表单上）。 */
function inline(cell: FormCell): boolean {
  return cell.options.length <= 4 && cell.options.reduce((sum, one) => sum + [...one.label].length, 0) <= 28;
}

function Control(props: { cell: FormCell; value: string; page?: boolean; ask?: (query: string) => Promise<Option[]>; onChange: (value: string) => void }) {
  const { cell, value, onChange } = props;
  if (cell.source && props.ask) return <Combo cell={cell} value={value} ask={props.ask} onChange={onChange} />;
  switch (cell.kind) {
    case "bool":
      return <Switch on={value === "true"} label={cell.label} onChange={(on) => onChange(String(on))} />;
    case "choice":
      if (props.page && inline(cell)) {
        return (
          <span class="seg" role="group" aria-label={cell.label}>
            {cell.options.map((one) => (
              <button key={one.value} type="button" class={one.value === value ? "on" : ""} aria-pressed={one.value === value} onClick={() => onChange(one.value)}>
                {one.label}
              </button>
            ))}
          </span>
        );
      }
      return (
        <button
          type="button"
          class="btn pickb"
          aria-label={cell.label}
          onClick={(event) =>
            menu(
              event.currentTarget,
              cell.options.map((one) => ({ text: one.label, on: one.value === value, run: () => onChange(one.value) })),
              { min: 160 },
            )
          }
        >
          <span class="tx">{cell.options.find((one) => one.value === value)?.label ?? cell.placeholder}</span>
          <Icon name="down" />
        </button>
      );
    default:
      if (cell.multiline) {
        return (
          <textarea
            class="field"
            rows={4}
            aria-label={cell.label}
            placeholder={cell.placeholder}
            value={value}
            onInput={(event) => onChange(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && (event.ctrlKey || event.metaKey) && !event.isComposing) event.currentTarget.form?.requestSubmit();
            }}
          />
        );
      }
      return (
        <input
          class="field"
          inputMode={cell.kind === "number" ? "decimal" : undefined}
          aria-label={cell.label}
          placeholder={cell.placeholder}
          value={value}
          onInput={(event) => onChange(event.currentTarget.value)}
        />
      );
  }
}

/** 别的格现在填着的，问选项时带上：空着的不带。 */
function filledIn(cells: FormCell[], typed: Typed): FormValues {
  const out: FormValues = {};
  for (const cell of cells) {
    const text = (typed[cell.id] ?? "").trim();
    if (!text || text === form_cleared()) continue;
    if (cell.kind === "bool") out[cell.id] = text === "true";
    else if (cell.kind === "number") out[cell.id] = Number(text);
    else out[cell.id] = (cell.kind === "secret" && refOf(text)) || text;
  }
  return out;
}

/**
 * 整张表单。名字默认在框的左边（对话框）；`above` 在上面、框小一号（任务编辑），`stack` 在上面、框照常（途中问人的），
 * `page` 是占一页的（添加主机）：名字在左边一列，数字格窄、接在前一格右边，短的选项排成一排，开关是勾选。
 * `errors`：字段的编号 → 哪里不对，写在那一格下面。`source` 是选项由插件现给的格去问谁，`all` 是这张表单全部的格（分开
 * 画的时候，问选项要带上别处填着的），`where` 是插件在哪台主机上。`refs`：密码能写成引用。
 */
export function PluginForm(props: {
  cells: FormCell[];
  all?: FormCell[];
  where?: Where;
  typed: Typed;
  onChange: (typed: Typed) => void;
  above?: boolean;
  stack?: boolean;
  page?: boolean;
  errors?: Record<string, string>;
  source?: FieldSource;
  refs?: boolean;
  /** 存着的密码点「显示」时怎么读（格的编号），读出来了告诉外面 */
  read?: (id: string) => Promise<string>;
  onSeen?: (id: string, text: string) => void;
}) {
  const { cells, typed, source, page } = props;
  useSync();
  // 在别的主机上的不知道它有没有别的主机
  const apart = !props.where && cells.some((cell) => cell.local) && shared();
  const [open, setOpen] = useState(false);
  const errors = props.errors ?? {};
  const more = cells.filter((cell) => cell.advanced);
  // 收着的那几格有不对的：展开给他看
  const spread = open || more.some((cell) => errors[cell.id]);
  // 密码管理器一下子填好几格：还没重画，后一格不能照旧的那份改
  const latest = useRef(typed);
  latest.current = typed;
  // `under`：说明、不对的地方由下面整行写
  const row = (cell: FormCell, under = false) => {
    const value = typed[cell.id] ?? "";
    const change = (next: string) => {
      latest.current = { ...latest.current, [cell.id]: next };
      props.onChange(latest.current);
    };
    if (cell.kind === "secret") {
      const { read, onSeen } = props;
      return (
        <SecretRow
          key={cell.id}
          cell={cell}
          value={value}
          error={errors[cell.id]}
          refs={Boolean(props.refs)}
          own={apart && cell.local}
          where={props.where}
          read={read && (() => read(cell.id))}
          onSeen={onSeen && ((text) => onSeen(cell.id, text))}
          onChange={change}
        />
      );
    }
    // 按主机各填的那几格走下面：要写明是哪台
    if (page && cell.kind === "bool" && !cell.host) {
      return (
        <div key={cell.id} class="pfm-chk">
          <label class="chk">
            <input type="checkbox" checked={value === "true"} onChange={(event) => change(String(event.currentTarget.checked))} />
            {cell.label}
          </label>
          {errors[cell.id] && (
            <small class="pfm-e" role="alert">
              {errors[cell.id]}
            </small>
          )}
          {cell.hint && <small>{cell.hint}</small>}
        </div>
      );
    }
    const ask =
      source &&
      (async (query: string) => {
        const values = filledIn(props.all ?? cells, { ...typed, [cell.id]: "" });
        const asked = {
          plugin: source.plugin,
          for: source.of,
          field: cell.id,
          values,
          query,
          ...(source.saved ? { saved: source.saved } : {}),
        };
        const from = props.where?.conn;
        const method = "plugin.field.options";
        const found = await (from ? from.call<{ options?: Option[] }>(method, asked) : call<{ options?: Option[] }>(method, asked));
        return found.options ?? [];
      });
    return (
      <FormRow key={cell.id} label={cell.label} required={cell.required} own={apart && cell.local} host={cell.host} again={cell.again} hint={under ? "" : cell.hint} error={under ? "" : errors[cell.id]}>
        <Control cell={cell.host ? { ...cell, label: `${cell.host} · ${cell.label}` } : cell} value={value} page={page} ask={ask} onChange={change} />
      </FormRow>
    );
  };
  const rows = (list: FormCell[]) => {
    const wide = (cell?: FormCell) => cell && cell.kind !== "number" && cell.kind !== "bool";
    return list.map((cell, at) => {
      if (!page) return row(cell);
      if (cell.kind === "number" && wide(list[at - 1])) return null;
      if (!wide(cell) || list[at + 1]?.kind !== "number") return row(cell);
      // 数字的那格窄，它的话写在下面，占整行
      const side = list[at + 1];
      const says = (what: string) => tf("{name}：{what}", { name: side.label, what });
      return (
        <div key={cell.id} class="pfm-pair">
          <div class="pfm-two">
            {row(cell)}
            {row(side, true)}
          </div>
          {errors[side.id] && (
            <small class="pfm-e" role="alert">
              {says(errors[side.id])}
            </small>
          )}
          {side.hint && <small>{says(side.hint)}</small>}
        </div>
      );
    });
  };
  return (
    <div class={`pfm ${props.above ? "above" : ""} ${props.stack ? "stack" : ""} ${page ? "page" : ""}`}>
      {rows(cells.filter((cell) => !cell.advanced))}
      {more.length > 0 && (
        <button type="button" class="pfm-more" aria-expanded={spread} onClick={() => setOpen(!spread)}>
          <Icon name={spread ? "down" : "right"} />
          {t("高级选项")}
        </button>
      )}
      {spread && rows(more)}
    </div>
  );
}
