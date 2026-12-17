// 管理此主机 → 预设（同电脑版 fr-ui/src/presets.rs、preset_form.rs）：列表、默认运行、显示开关、拖动排序、
// 添加和编辑、复制为新预设、添加示例、从其他主机复制。数据和规则在核心（fr-web 的 presets.rs）。
import { Fragment } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { preset_home_choices, preset_lift } from "./core/fr_web";
import { Back } from "./Head";
import { Icon, Logo } from "./icons";
import { t, tf } from "./i18n";
import { call, core, handshake, hostName, link, narrow, otherHosts, storeOf, tick } from "./state";
import { attempt, autofocus, Dialog, Item, Popup, reason } from "./ui";

export interface IconView {
  name: string;
  logo: boolean;
  color: string;
}
interface Row {
  id: string;
  name: string;
  builtin: boolean;
  icon: IconView;
  runs?: string;
  places?: string;
  command: string;
  resume: string;
  resume_auto?: string;
  shown: boolean;
}
interface Page {
  rows: Row[];
  default: string;
  examples: string[];
}
type Place = "commit" | "branch" | "file";
interface Preset {
  id: string;
  name: string;
  command: string;
  resume?: string;
  acp?: string;
  icon: string;
  hue?: number | null;
  shown?: boolean;
  places?: Place[];
  background?: boolean;
  program?: string;
  home?: string;
}
interface FormView {
  program?: string;
  program_name: string;
  program_icon?: IconView;
  program_hint: string;
  config_var?: string;
  home_placeholder: string;
  home_kind: string;
  home_text: string;
  resume_placeholder: string;
  show_acp: boolean;
  acp_placeholder: string;
  auto_icon: string;
  icons: IconView[];
  programs: { id: string; name: string; icon?: IconView }[];
  places: [Place, string][];
}

/** 预设的图标：程序的标志用它的颜色，自己挑的颜色用第几种，线条图标用次要文字的颜色。 */
export function PresetIcon(props: { icon: IconView; class?: string }) {
  const { color } = props.icon;
  const tone = color.startsWith("hue") ? `p${color}` : color === "fg" ? "pfg" : color ? "" : "pmut";
  return (
    <span class={`picon ${tone} ${props.class ?? ""}`} style={color.startsWith("#") ? { color } : undefined}>
      <Logo name={props.icon.name} />
    </span>
  );
}

function apply(ops: unknown): Promise<boolean> {
  return attempt(() => call("state.apply", { ops }));
}

export function PresetsSection() {
  void tick.value;
  const host = core();
  const live = link.value.phase === "live";
  const [editing, setEditing] = useState<Preset | null>(null);
  const [copying, setCopying] = useState(false);
  const [drag, setDrag] = useState<{ from: number; over: number | null } | null>(null);
  if (!host) return <div class="empty">{t("主机未连接")}</div>;
  const page = JSON.parse(host.presets_page()) as Page;
  const draft = (id: string, copy: boolean) => setEditing(JSON.parse(host.preset_draft(id, copy)) as Preset);
  const others = otherHosts();
  const defaultRow = page.rows.find((row) => row.id === page.default);
  const drop = (index: number) => {
    if (drag) void apply(JSON.parse(host.preset_move(drag.from, index)));
    setDrag(null);
  };
  return (
    <div class="pg mpg mpre">
      <h2>
        {narrow.value && <Back to="/manage" />}
        {t("预设|列表")}
        <span class="sp" />
        <Popup
          button={(open, toggle) => (
            <button class={`btn ${open ? "on" : ""}`} disabled={!live} onClick={toggle}>
              {t("添加示例")}
              <Icon name="down" />
            </button>
          )}
        >
          {(close) => (
            <>
              {page.examples.map((name, index) => (
                <Item
                  key={name}
                  icon="plus"
                  text={name}
                  onClick={() => {
                    close();
                    void apply(JSON.parse(host.preset_add_example(index)));
                  }}
                />
              ))}
              <p class="pnote">{t("示例显示在提交和文件的右键菜单中。$sha 为提交哈希，$file 为文件路径。")}</p>
            </>
          )}
        </Popup>
        <button class="btn" disabled={!live || others.length === 0} onClick={() => setCopying(true)}>
          {t("从其他主机复制…")}
        </button>
        <button class="btn pri" disabled={!live} onClick={() => draft("", false)}>
          {t("添加预设…")}
        </button>
      </h2>
      <p class="mnote">{tf("{name} · {n} 个预设 · 连接此主机的设备共用", { name: hostName(), n: page.rows.length })}</p>
      <div class="mdef">
        <span class="lb">
          {t("默认运行")}
          <small>{t("「新建会话」页的初始选择。")}</small>
        </span>
        <Popup
          button={(open, toggle) => (
            <button class={`btn sel ${open ? "on" : ""}`} disabled={!live} onClick={toggle}>
              {defaultRow ? <PresetIcon icon={defaultRow.icon} /> : <Icon name="term" />}
              <span class="tx">{defaultRow?.name ?? t("仅 shell")}</span>
              <Icon name="down" />
            </button>
          )}
        >
          {(close) => (
            <>
              <Item
                icon={page.default ? "term" : "check"}
                text={t("仅 shell")}
                on={!page.default}
                onClick={() => {
                  close();
                  void apply(JSON.parse(host.preset_set_default("")));
                }}
              />
              {page.rows.map((row) => (
                <Item
                  key={row.id}
                  icon={row.id === page.default ? "check" : "dot"}
                  text={row.name}
                  on={row.id === page.default}
                  onClick={() => {
                    close();
                    void apply(JSON.parse(host.preset_set_default(row.id)));
                  }}
                />
              ))}
            </>
          )}
        </Popup>
      </div>
      <div class="tbl2 ptbl">
        <div class="trw h">
          <span class="grip" />
          <span class="nm">{t("预设")}</span>
          <span class="cmd">{t("命令")}</span>
          <span class="cmd">{t("继续上次的对话")}</span>
          <span class="pshow">{t("显示")}</span>
          <span class="act" />
        </div>
        {page.rows.map((row, index) => (
          <div
            key={row.id}
            class={`trw prow ${drag?.over === index && drag.from !== index ? "over" : ""} ${drag?.from === index ? "dragging" : ""}`}
            onDragOver={(event) => {
              if (!drag) return;
              event.preventDefault();
              if (drag.over !== index) setDrag({ ...drag, over: index });
            }}
            onDrop={(event) => {
              event.preventDefault();
              drop(index);
            }}
          >
            <span
              class="grip"
              draggable={live}
              title={t("拖动排序")}
              onDragStart={(event) => {
                event.dataTransfer?.setData("text/plain", row.id);
                setDrag({ from: index, over: null });
              }}
              onDragEnd={() => setDrag(null)}
            >
              <Icon name="grip" />
            </span>
            <span class="nm">
              <span class="l1">
                <PresetIcon icon={row.icon} />
                <span class="tx" title={row.name}>
                  {row.name}
                </span>
                {row.builtin && <span class="tagb">{t("内置")}</span>}
              </span>
              {row.runs && (
                <small class="l2" title={row.runs}>
                  {row.runs}
                </small>
              )}
              {row.places && (
                <small class="l2" title={row.places}>
                  {row.places}
                </small>
              )}
            </span>
            <span class="cmd mono" title={row.command}>
              {row.command}
            </span>
            <span class={`cmd ${row.resume ? "mono" : "mut"}`} title={row.resume || row.resume_auto || undefined}>
              {row.resume || (row.resume_auto ? t("自动") : "—")}
            </span>
            <span class="pshow">
              <button
                class={`sw ${row.shown ? "on" : ""}`}
                role="switch"
                aria-checked={row.shown}
                title={t("在「新建终端」菜单中显示")}
                disabled={!live}
                onClick={() => void apply(JSON.parse(host.preset_set_shown(row.id, !row.shown)))}
              >
              </button>
            </span>
            <span class="act">
              {row.builtin ? (
                <button class="ib" title={t("复制为新预设")} disabled={!live} onClick={() => draft(row.id, true)}>
                  <Icon name="copy" />
                </button>
              ) : (
                <>
                  <button class="ib" title={t("编辑")} disabled={!live} onClick={() => draft(row.id, false)}>
                    <Icon name="pen" />
                  </button>
                  <button class="ib" title={t("删除")} disabled={!live} onClick={() => void apply(JSON.parse(host.preset_delete(row.id)))}>
                    <Icon name="trash" />
                  </button>
                </>
              )}
            </span>
          </div>
        ))}
        <div
          class={`trw pfoot ${drag?.over === page.rows.length ? "over" : ""}`}
          onDragOver={(event) => {
            if (!drag) return;
            event.preventDefault();
            if (drag.over !== page.rows.length) setDrag({ ...drag, over: page.rows.length });
          }}
          onDrop={(event) => {
            event.preventDefault();
            drop(page.rows.length);
          }}
        >
          {t("在仓库目录中运行，程序退出后返回 shell。")}
        </div>
      </div>
      {editing && <PresetForm draft={editing} onClose={() => setEditing(null)} />}
      {copying && <CopyDialog onClose={() => setCopying(false)} />}
    </div>
  );
}

/** 添加、编辑的表单。 */
function PresetForm(props: { draft: Preset; onClose: () => void }) {
  // 只在主机连着、核心在的时候打开
  const host = core()!;
  const [draft, setDraft] = useState<Preset>(props.draft);
  const [iconSet, setIconSet] = useState(Boolean(props.draft.id));
  const [lifted, setLifted] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [homes, setHomes] = useState<Record<string, unknown[]>>({});
  const [asking, setAsking] = useState(false);
  const [found, setFound] = useState<{ command: string; file: string; program?: string; home?: string } | null>(null);
  const homeVar = useRef<string | undefined>(undefined);
  const can = handshake()?.capabilities.includes("preset_program") ?? false;
  // 程序只看填的；认出程序以后带上主机上它的配置目录再算一次
  const first = JSON.parse(host.preset_form(JSON.stringify(draft), "", asking)) as FormView;
  const listed = first.program ? homes[first.program] : undefined;
  const view = listed ? (JSON.parse(host.preset_form(JSON.stringify(draft), JSON.stringify(listed), asking)) as FormView) : first;
  const set = (patch: Partial<Preset>) => setDraft((now) => ({ ...now, ...patch }));
  const icon = iconSet ? draft.icon : view.auto_icon;

  // 换成配置目录变量不一样的程序：原来填的不再适用
  useEffect(() => {
    const next = view.config_var;
    if (next && homeVar.current && homeVar.current !== next && (draft.home ?? "").trim()) set({ home: "" });
    if (next) homeVar.current = next;
  }, [view.config_var]);

  // 主机上这家程序的配置目录：换了程序马上问，填的目录不在里面停一下再问
  const program = view.program;
  const typedHome = (draft.home ?? "").trim();
  useEffect(() => {
    if (!can || !program || !view.config_var) return;
    const listed = homes[program] as { dir: string }[] | undefined;
    const inList = listed?.some((home) => home.dir.replace(/\\/g, "/").replace(/\/+$/, "") === typedHome.replace(/\\/g, "/").replace(/\/+$/, ""));
    if (listed && (typedHome === "" || inList)) return;
    let alive = true;
    const timer = window.setTimeout(
      () => {
        setAsking(true);
        void call<{ items: unknown[] }>("preset.homes", { program, ...(typedHome ? { home: typedHome } : {}), refresh: false })
          .then((got) => alive && setHomes((now) => ({ ...now, [program]: got.items })))
          .catch(() => undefined)
          .finally(() => alive && setAsking(false));
      },
      listed ? 350 : 0,
    );
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [program, typedHome, view.config_var]);

  // 认不出的命令（包装脚本、别名）：停一下请主机看看它运行的是哪家
  const command = draft.command.trim();
  useEffect(() => {
    setFound(null);
    if (!can || !command || program || draft.program) return;
    let alive = true;
    const timer = window.setTimeout(() => {
      void call<{ file: string; program?: string; home?: string }>("preset.inspect", { command })
        .then((got) => alive && got.program && setFound({ command, ...got }))
        .catch(() => undefined);
    }, 350);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [command, program, draft.program]);

  /** 命令前面写了配置目录变量：挪进「配置目录」。 */
  const lift = (now: Preset): Preset => {
    const got = preset_lift(now.command);
    if (!got) return now;
    const [rest, variable, home] = JSON.parse(got) as [string, string, string];
    setLifted(variable);
    return { ...now, command: rest, home };
  };
  const save = async () => {
    const next = lift({ ...draft, icon });
    setDraft(next);
    let ops: unknown;
    try {
      ops = JSON.parse(host.preset_save(JSON.stringify(next)));
    } catch (err) {
      setProblem(reason(err));
      return;
    }
    if (await apply(ops)) props.onClose();
  };
  const programName = (id?: string) => view.programs.find((one) => one.id === (id ?? ""))?.name;
  const homeList = program && homes[program] && view.config_var ? (JSON.parse(preset_home_choices(JSON.stringify(homes[program]), typedHome)) as { text: string; value: string; on: boolean }[]) : [];
  const places = draft.places ?? [];
  const togglePlace = (place: Place, on: boolean) =>
    set({ places: on ? [...places, place] : places.filter((one) => one !== place) });
  const hues: (number | null)[] = [null, 0, 1, 2, 3, 4, 5];
  return (
    <Dialog title={draft.id ? t("编辑预设") : t("添加预设")} onClose={props.onClose} wide>
      <div
        class="pform"
        onKeyDown={(event) => {
          if (event.key === "Enter" && !event.isComposing && (event.target as HTMLElement).tagName === "INPUT") {
            event.preventDefault();
            void save();
          }
        }}
      >
        <label class="dfield">
          <span>{t("名称")}</span>
          <input class="field" ref={autofocus} placeholder={t("例如 开发服务器")} value={draft.name} onInput={(event) => set({ name: event.currentTarget.value })} />
        </label>
        <label class="dfield">
          <span>{t("命令")}</span>
          <input
            class="field mono"
            placeholder={t("例如 npm run dev")}
            value={draft.command}
            onInput={(event) => set({ command: event.currentTarget.value })}
            onBlur={() => setDraft((now) => lift(now))}
          />
          <small>{lifted ? tf("已将 {var} 移入「配置目录」。", { var: lifted }) : t("在仓库目录中运行。")}</small>
          {found && found.command === command && found.program && (
            <div class="psug">
              <span>
                {found.home && view.config_var
                  ? tf("{file} 运行 {program}，设置 {var}={home}", { file: found.file, program: programName(found.program) ?? found.program, var: view.config_var, home: found.home })
                  : tf("{file} 运行 {program}", { file: found.file, program: programName(found.program) ?? found.program })}
              </span>
              <button class="btn sm" onClick={() => set({ program: found.program, home: found.home ?? "" })}>
                {t("采用")}
              </button>
            </div>
          )}
        </label>
        <div class="prow2">
          <div class="dfield">
            <span>{t("程序")}</span>
            <Popup
              align="left"
              button={(open, toggle) => (
                <button class={`btn sel ${open ? "on" : ""}`} onClick={toggle}>
                  {view.program_icon ? <PresetIcon icon={view.program_icon} /> : <Icon name="term" />}
                  <span class="tx">{view.program_name}</span>
                  <Icon name="down" />
                </button>
              )}
            >
              {(close) => (
                <>
                  {view.programs.map((one, index) => (
                    <Fragment key={one.id}>
                      {(index === 1 || index === view.programs.length - 1) && <div class="psep" />}
                      <button
                        class={`mi ${(draft.program ?? "") === one.id ? "on" : ""}`}
                        onClick={() => {
                          close();
                          set({ program: one.id });
                        }}
                      >
                        {one.icon ? <PresetIcon icon={one.icon} /> : <Icon name={(draft.program ?? "") === one.id ? "check" : "term"} />}
                        <span class="mt">{one.name}</span>
                      </button>
                    </Fragment>
                  ))}
                </>
              )}
            </Popup>
            <small>{view.program_hint}</small>
          </div>
          {view.config_var && (
            <div class="dfield pgrow">
              <span>
                {t("配置目录")} <code>{view.config_var}</code>
              </span>
              <div class="rab">
                <input class="field mono" placeholder={view.home_placeholder} value={draft.home ?? ""} onInput={(event) => set({ home: event.currentTarget.value })} />
                <Popup
                  button={(open, toggle) => (
                    <button class={`ib ${open ? "on" : ""}`} title={t("此主机上的配置目录")} disabled={homeList.length === 0} onClick={toggle}>
                      <Icon name="down" />
                    </button>
                  )}
                >
                  {(close) => (
                    <>
                      {homeList.map((one) => (
                        <Item
                          key={one.text}
                          icon={one.on ? "check" : "folder"}
                          text={one.text}
                          on={one.on}
                          onClick={() => {
                            close();
                            set({ home: one.value });
                          }}
                        />
                      ))}
                    </>
                  )}
                </Popup>
              </div>
              {view.home_text && (
                <small class={`hs ${view.home_kind}`}>
                  {view.home_kind === "in" && <Icon name="check" />}
                  {view.home_text}
                </small>
              )}
            </div>
          )}
        </div>
        <label class="dfield">
          <span>{t("继续上次的对话（可选）")}</span>
          <input class="field mono" placeholder={view.resume_placeholder} value={draft.resume ?? ""} onInput={(event) => set({ resume: event.currentTarget.value })} />
        </label>
        {view.show_acp && (
          <label class="dfield">
            <span>{t("ACP 命令（可选）")}</span>
            <input class="field mono" placeholder={view.acp_placeholder} value={draft.acp ?? ""} onInput={(event) => set({ acp: event.currentTarget.value })} />
            <small>{t("以对话会话打开时运行。")}</small>
          </label>
        )}
        <div class="dfield">
          <span>{t("图标和颜色")}</span>
          <div class="picons">
            {view.icons.map((one) => (
              <button
                key={one.name}
                class={`pick ${one.name === icon ? "on" : ""}`}
                onClick={() => {
                  setIconSet(true);
                  set({ icon: one.name });
                }}
              >
                <PresetIcon icon={{ ...one, color: draft.hue != null ? `hue${draft.hue}` : one.color }} />
              </button>
            ))}
          </div>
          <div class="phues">
            {hues.map((hue) => (
              <button
                key={String(hue)}
                class={`hue ${(draft.hue ?? null) === hue ? "on" : ""}`}
                title={hue === null ? t("默认颜色") : undefined}
                onClick={() => set({ hue })}
              >
                <i class={hue === null ? "def" : `phue${hue}`} />
              </button>
            ))}
          </div>
        </div>
        <div class="dfield">
          <span>{t("出现在")}</span>
          <div class="pplaces">
            <label class="chk">
              <input type="checkbox" checked={draft.shown ?? true} onChange={(event) => set({ shown: event.currentTarget.checked })} />
              {t("新建终端")}
            </label>
            {view.places.map(([place, label]) => (
              <label key={place} class="chk">
                <input type="checkbox" checked={places.includes(place)} onChange={(event) => togglePlace(place, event.currentTarget.checked)} />
                {label}
              </label>
            ))}
          </div>
          <small>{t("可用变量：$sha、$branch、$file、$repo、$remote")}</small>
          {places.length > 0 && (
            <label class="chk">
              <input type="checkbox" checked={draft.background ?? false} onChange={(event) => set({ background: event.currentTarget.checked })} />
              {t("右键菜单命令在后台运行并显示输出")}
            </label>
          )}
        </div>
        {problem && <p class="rnote bad">{problem}</p>}
        <div class="dbtns">
          <button class="btn" onClick={props.onClose}>
            {t("取消")}
          </button>
          <button class="btn pri" onClick={() => void save()}>
            {t("保存")}
          </button>
        </div>
      </div>
    </Dialog>
  );
}

interface CopyRow {
  preset: Preset;
  icon: IconView;
  state: "same" | "replace" | "new";
}

/** 从其他主机复制：挑那边自己加的预设复制到这台。同名的替换，没有的加上。 */
function CopyDialog(props: { onClose: () => void }) {
  const host = core();
  const sources = otherHosts();
  const [source, setSource] = useState(sources[0]?.chain ?? "");
  const [stores, setStores] = useState<Record<string, { store?: unknown; error?: string }>>({});
  const [picked, setPicked] = useState<string[] | null>(null);
  useEffect(() => {
    for (const one of sources) {
      void storeOf(one.chain).then(
        (store) => setStores((now) => ({ ...now, [one.chain]: { store } })),
        (err) => setStores((now) => ({ ...now, [one.chain]: { error: reason(err) } })),
      );
    }
  }, []);
  if (!host) return null;
  const got = stores[source];
  const rows = got?.store ? (JSON.parse(host.presets_compare(JSON.stringify(got.store))) as CopyRow[]) : [];
  const counts = (chain: string) => {
    const store = stores[chain]?.store;
    return store ? (JSON.parse(host.presets_compare(JSON.stringify(store))) as CopyRow[]).length : null;
  };
  const chosen = picked ?? rows.filter((row) => row.state === "new").map((row) => row.preset.id);
  const toggle = (id: string, on: boolean) => setPicked(on ? [...chosen, id] : chosen.filter((one) => one !== id));
  const copy = async () => {
    const picks = rows.filter((row) => chosen.includes(row.preset.id)).map((row) => row.preset);
    if (picks.length === 0) return;
    if (await apply(JSON.parse(host.presets_copy(JSON.stringify(picks))))) props.onClose();
  };
  const name = sources.find((one) => one.chain === source)?.name ?? "";
  return (
    <Dialog title={t("从其他主机复制预设")} onClose={props.onClose} wide>
      <div class="pcopy">
        <div class="pcopy-h">
          <span class="lb">{t("来源")}</span>
          <Popup
            align="left"
            button={(open, toggle) => (
              <button class={`btn sel ${open ? "on" : ""}`} onClick={toggle}>
                <Icon name="server" />
                <span class="tx">{name}</span>
                <Icon name="down" />
              </button>
            )}
          >
            {(close) => (
              <>
                {sources.map((one) => {
                  const n = counts(one.chain);
                  return (
                    <Item
                      key={one.chain}
                      icon="server"
                      text={n === null ? one.name : tf("{name} · {n} 个预设", { name: one.name, n })}
                      on={one.chain === source}
                      onClick={() => {
                        close();
                        setSource(one.chain);
                        setPicked(null);
                      }}
                    />
                  );
                })}
              </>
            )}
          </Popup>
          <span class="sp" />
          <span class="mut">{tf("复制到 {name}", { name: hostName() })}</span>
        </div>
        <div class="pcopy-list">
          {!got && <div class="trw empty2">{t("正在读取…")}</div>}
          {got?.error && <div class="trw empty2 bad">{got.error}</div>}
          {got?.store !== undefined && rows.length === 0 && <div class="trw empty2">{t("暂无自定义预设")}</div>}
          {rows.map((row) => (
            <label key={row.preset.id} class={`trw pcrow ${row.state}`}>
              <input
                type="checkbox"
                disabled={row.state === "same"}
                checked={row.state !== "same" && chosen.includes(row.preset.id)}
                onChange={(event) => toggle(row.preset.id, event.currentTarget.checked)}
              />
              <PresetIcon icon={row.icon} />
              <span class="tx">{row.preset.name}</span>
              <span class="cmd mono" title={row.preset.command}>
                {row.preset.command}
              </span>
              <span class={`st ${row.state}`}>{row.state === "same" ? t("相同") : row.state === "replace" ? t("替换") : t("新增")}</span>
            </label>
          ))}
        </div>
        <p class="rnote">{t("同名预设将被替换。")}</p>
        <div class="dbtns">
          <button class="btn" onClick={props.onClose}>
            {t("取消")}
          </button>
          <button class="btn pri" disabled={chosen.filter((id) => rows.some((row) => row.preset.id === id && row.state !== "same")).length === 0} onClick={() => void copy()}>
            {tf("复制 {n} 个", { n: chosen.filter((id) => rows.some((row) => row.preset.id === id && row.state !== "same")).length })}
          </button>
        </div>
      </div>
    </Dialog>
  );
}
