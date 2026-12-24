// 管理此主机 → 预设（同电脑版 fr-ui/src/presets.rs、preset_form.rs，技能卡同 fr-app/src/skill.rs）：列表、默认运行、
// 显示开关、拖动排序、添加和编辑、复制为新预设、添加示例、从其他主机复制、kuai 技能。数据和规则在核心（fr-web 的 presets.rs）。
import { Fragment, type ComponentChildren } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { preset_home_choices, preset_home_ok, preset_lift, preset_suggest, skill_rows } from "./core/fr_web";
import { DirBrowser } from "./DirBrowser";
import { Back } from "./Head";
import { Icon, Logo } from "./icons";
import { lang, t, tf, tk } from "./i18n";
import { PluginForm, sourceOf, typedOf, type FormCell } from "./PluginForm";
import { focusWrong, pickRunner, runnerErrors, runnerItems, type Boxes, type RunnerLook, type RunnerMark } from "./Runner";
import { call, can, core, generation, go, handshake, hostName, link, narrow, otherHosts, reconnect, storeOf, tick } from "./state";
import { Lacking, Mark, type Filling } from "./taskParts";
import { attempt, autofocus, Dialog, menu, Popup, reason, say, Switch } from "./ui";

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
  runner: RunnerMark | null;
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
  icon: string;
  hue?: number | null;
  shown?: boolean;
  places?: Place[];
  background?: boolean;
  program?: string;
  home?: string;
  /** 在哪种运行环境里；空的是主机 */
  runner?: Filling | null;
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
  auto_icon: string;
  icons: IconView[];
  programs: { id: string; name: string; icon?: IconView }[];
  places: [Place, string][];
  runner: RunnerLook;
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

/** 下拉菜单里的一项（同电脑版 PopupMenuItem）：选中的在左边打勾，别的留出勾的位置。 */
function PickItem(props: { text: string; on: boolean; onClick: () => void }) {
  return (
    <button class="mi pmi" onClick={props.onClick}>
      <span class="pmck">{props.on && <Icon name="check" />}</span>
      <span class="mt">{props.text}</span>
    </button>
  );
}

/** 勾选框（同电脑版 Checkbox：16 的框、圆角 4，和字隔 8）。 */
export function PCheck(props: { label: string; on: boolean; disabled?: boolean; onChange: (on: boolean) => void }) {
  return (
    <button
      class="pchk"
      role="checkbox"
      aria-checked={props.on}
      aria-label={props.label || undefined}
      disabled={props.disabled}
      onClick={() => props.onChange(!props.on)}
    >
      <i class={`pchk-b ${props.on ? "on" : ""}`}>{props.on && <Icon name="check" />}</i>
      {props.label && <span>{props.label}</span>}
    </button>
  );
}

/** 带下拉箭头的按钮的内容：字，后面一个箭头。 */
function Caret(props: { children: ComponentChildren }) {
  return (
    <>
      {props.children}
      <Icon name="down" class="pcaret" />
    </>
  );
}

/** 拖动排序时跟着鼠标的那一块：预设的名字。 */
export function dragImage(event: DragEvent, name: string): void {
  if (!event.dataTransfer) return;
  const ghost = document.createElement("div");
  ghost.className = "pdragimg";
  ghost.textContent = name;
  document.body.appendChild(ghost);
  event.dataTransfer.setDragImage(ghost, 12, 12);
  window.setTimeout(() => ghost.remove(), 0);
}

export function PresetsSection() {
  void tick.value;
  void lang.value;
  const host = core();
  const live = link.value.phase === "live";
  const [editing, setEditing] = useState<Preset | null>(null);
  const [copying, setCopying] = useState(false);
  const [drag, setDrag] = useState<{ from: number; over: number | null } | null>(null);
  // 按下的是行里的按钮、开关：不拖行
  const pressed = useRef<EventTarget | null>(null);
  const heading = (sub?: string) => (
    <>
      <h2>
        {narrow.value && <Back to="/manage" />}
        {t("预设")}
      </h2>
      {sub && <p class="mnote">{sub}</p>}
    </>
  );
  // 这次还没连上过：只写「主机未连接」（同电脑版）
  if (!host)
    return (
      <div class="pg mpg mpre">
        {heading()}
        <div class="poff">
          <span>{t("主机未连接")}</span>
          <button class="btn sm" onClick={() => reconnect()}>
            {t("连接")}
          </button>
        </div>
      </div>
    );
  const page = JSON.parse(host.presets_page()) as Page;
  const draft = (id: string, copy: boolean) => setEditing(JSON.parse(host.preset_draft(id, copy)) as Preset);
  const others = otherHosts();
  const defaultRow = page.rows.find((row) => row.id === page.default);
  const drop = (index: number) => {
    if (drag) void apply(JSON.parse(host.preset_move(drag.from, index)));
    setDrag(null);
  };
  const over = (index: number) => (event: DragEvent) => {
    if (!drag) return;
    event.preventDefault();
    if (drag.over !== index) setDrag({ ...drag, over: index });
  };
  const end = page.rows.length;
  return (
    <div class="pg mpg mpre">
      {heading(tf("{name} · {n} 个预设 · 连接此主机的设备共用", { name: hostName(), n: page.rows.length }))}
      {/* 断开了：照旧列出来、不能改，上面一条说明（同电脑版） */}
      {!live && (
        <div class="pbanner">
          <span>{tf("{name} 未连接，无法修改。", { name: hostName() })}</span>
          <button class="btn sm" onClick={() => reconnect()}>
            {t("重新连接")}
          </button>
        </div>
      )}
      <div class="pdef">
        <span class="lb">
          <span>{t("默认运行")}</span>
          <small>{t("「新建会话」页的初始选择。")}</small>
        </span>
        <Popup
          button={(open, toggle) => (
            <button class={`btn sm pdd ${open ? "on" : ""}`} disabled={!live} onClick={toggle}>
              <Caret>
                <span class="tx">{defaultRow?.name ?? t("仅 shell")}</span>
              </Caret>
            </button>
          )}
        >
          {(close) => (
            <>
              {[{ id: "", name: t("仅 shell") }, ...page.rows].map((row) => (
                <PickItem
                  key={row.id}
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
      <div class="ptbox">
        <div class="ptrow ph">
          <span class="pgrip" />
          <span class="pnm">{t("预设")}</span>
          <span class="pcmd">{t("命令")}</span>
          <span class="pcmd">{t("继续上次的对话")}</span>
          <span class="pshow">{t("显示")}</span>
          <span class="pact" />
        </div>
        {page.rows.map((row, index) => (
          <div
            key={row.id}
            class={`ptrow ${drag?.over === index && drag.from !== index ? "over" : ""}`}
            draggable={live}
            onPointerDown={(event) => (pressed.current = event.target)}
            onDragStart={(event) => {
              const on = pressed.current;
              if (on instanceof Element && on.closest("button")) {
                event.preventDefault();
                return;
              }
              event.dataTransfer?.setData("text/plain", row.id);
              dragImage(event, row.name);
              setDrag({ from: index, over: null });
            }}
            onDragEnd={() => setDrag(null)}
            onDragOver={over(index)}
            onDrop={(event) => {
              event.preventDefault();
              drop(index);
            }}
          >
            <span class="pgrip">
              <Icon name="grip" />
            </span>
            <span class="pnm">
              <span class="l1">
                <PresetIcon icon={row.icon} />
                <span class="tx" title={row.name}>
                  {row.name}
                </span>
                {row.builtin && <span class="ptag">{t("内置")}</span>}
              </span>
              {row.runs && (
                <small class="l2" title={row.runs}>
                  {row.runs}
                </small>
              )}
              {row.runner && (
                <small class="l2 pl2" title={row.runner.tip}>
                  <Mark mark={row.runner.mark} />
                  <span>{row.runner.label || row.runner.name}</span>
                </small>
              )}
              {row.places && (
                <small class="l2" title={row.places}>
                  {row.places}
                </small>
              )}
            </span>
            <span class="pcmd mono" title={row.command}>
              {row.command}
            </span>
            {row.resume ? (
              <span class="pcmd mono" title={row.resume}>
                {row.resume}
              </span>
            ) : (
              <span class="pcmd mut" title={row.resume_auto || undefined}>
                {row.resume_auto ? t("自动") : "—"}
              </span>
            )}
            <span class="pshow">
              <Switch
                small
                on={row.shown}
                label={t("在「新建终端」菜单中显示")}
                disabled={!live}
                onChange={(on) => void apply(JSON.parse(host.preset_set_shown(row.id, on)))}
              />
            </span>
            <span class={`pact ${row.builtin ? "end" : ""}`}>
              {row.builtin ? (
                <button class="ib xs" title={t("复制为新预设")} disabled={!live} onClick={() => draft(row.id, true)}>
                  <Icon name="copy" />
                </button>
              ) : (
                <>
                  <button class="ib xs" title={t("编辑")} disabled={!live} onClick={() => draft(row.id, false)}>
                    <Icon name="pen" />
                  </button>
                  <button class="ib xs" title={t("删除")} disabled={!live} onClick={() => void apply(JSON.parse(host.preset_delete(row.id)))}>
                    <Icon name="trash" />
                  </button>
                </>
              )}
            </span>
          </div>
        ))}
        {/* 按钮这一行（同电脑版，在框里）：拖到这里排到最后 */}
        <div
          class={`pfoot ${drag?.over === end ? "over" : ""}`}
          onDragOver={over(end)}
          onDrop={(event) => {
            event.preventDefault();
            drop(end);
          }}
        >
          <button class="btn sm" disabled={!live} onClick={() => draft("", false)}>
            <Icon name="plus" />
            {t("添加预设…")}
          </button>
          <Popup
            align="left"
            button={(open, toggle) => (
              <button class={`btn sm ${open ? "on" : ""}`} disabled={!live} onClick={toggle}>
                <Caret>{t("添加示例")}</Caret>
              </button>
            )}
          >
            {(close) => (
              <>
                {page.examples.map((name, index) => (
                  <button
                    key={name}
                    class="mi"
                    onClick={() => {
                      close();
                      void apply(JSON.parse(host.preset_add_example(index)));
                    }}
                  >
                    <span class="mt">{name}</span>
                  </button>
                ))}
                <div class="psep" />
                <p class="pnote">{t("示例显示在提交和文件的右键菜单中。$sha 为提交哈希，$file 为文件路径。")}</p>
              </>
            )}
          </Popup>
          <button class="btn sm" disabled={!live || others.length === 0} onClick={() => setCopying(true)}>
            <Icon name="copy" />
            {t("从其他主机复制…")}
          </button>
        </div>
        <p class="ptail">{t("在仓库目录中运行，程序退出后返回 shell。")}</p>
      </div>
      {can("skill") && <SkillCard presets={page.rows} />}
      {editing && <PresetForm draft={editing} onClose={() => setEditing(null)} />}
      {copying && <CopyDialog onClose={() => setCopying(false)} />}
    </div>
  );
}

/** 添加、编辑的表单（同电脑版 preset_form.rs）。 */
function PresetForm(props: { draft: Preset; onClose: () => void }) {
  // 只在主机连着、核心在的时候打开
  const host = core()!;
  const [draft, setDraft] = useState<Preset>(props.draft);
  // 自己挑过图标：不再跟着程序换。存着的就是自动的那个：照旧跟着（同电脑版）
  const [iconSet, setIconSet] = useState(() => {
    if (!props.draft.id) return false;
    const auto = (JSON.parse(host.preset_form(JSON.stringify(props.draft), "", false)) as FormView).auto_icon;
    return props.draft.icon !== auto;
  });
  const [lifted, setLifted] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [homes, setHomes] = useState<Record<string, unknown[]>>({});
  const [asking, setAsking] = useState(false);
  const [found, setFound] = useState<{ command: string; file: string; program?: string; home?: string } | null>(null);
  const homeVar = useRef<string | undefined>(undefined);
  // 各种运行环境里填着的：换过去再换回来还在
  const boxes = useRef<Boxes>({});
  const can = handshake()?.capabilities.includes("preset_program") ?? false;
  // 程序只看填的；认出程序以后带上主机上它的配置目录再算一次
  const first = JSON.parse(host.preset_form(JSON.stringify(draft), "", asking)) as FormView;
  const listed = first.program ? homes[first.program] : undefined;
  const view = listed ? (JSON.parse(host.preset_form(JSON.stringify(draft), JSON.stringify(listed), asking)) as FormView) : first;
  const set = (patch: Partial<Preset>) => setDraft((now) => ({ ...now, ...patch }));
  // 改了名称、命令、配置目录、程序：上次查出的问题不再挡着（同电脑版）
  const edit = (patch: Partial<Preset>) => {
    set(patch);
    setProblem(null);
  };
  const icon = iconSet ? draft.icon : view.auto_icon;

  // 换成配置目录变量不一样的程序：原来填的不再适用
  useEffect(() => {
    const next = view.config_var;
    if (next && homeVar.current && homeVar.current !== next && (draft.home ?? "").trim()) set({ home: "" });
    if (next) homeVar.current = next;
  }, [view.config_var]);

  // 主机上这家程序的配置目录：换了程序马上问，填的目录不在里面停一下再问；写法不对的不问
  const program = view.program;
  const typedHome = (draft.home ?? "").trim();
  useEffect(() => {
    if (!can || !program || !view.config_var || !preset_home_ok(typedHome)) return;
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
  // 按过几次保存，运行环境里还有没填对的：写在那一格下面，光标放进去
  const [tried, setTried] = useState(0);
  const form = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (tried) focusWrong(form.current);
  }, [tried]);
  const save = async () => {
    if (view.runner.missing) {
      setTried((times) => times + 1);
      return;
    }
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
  const homeList = program && homes[program] && view.config_var ? (JSON.parse(preset_home_choices(JSON.stringify(homes[program]), typedHome)) as { text: string; value: string; on: boolean }[]) : [];
  const places = draft.places ?? [];
  const togglePlace = (place: Place, on: boolean) => set({ places: on ? [...places, place] : places.filter((one) => one !== place) });
  const hues: (number | null)[] = [null, 0, 1, 2, 3, 4, 5];
  // 「默认颜色」那一格：选着的图标自己的颜色
  const ownColor = view.icons.find((one) => one.name === icon)?.color ?? "";
  const programIcon = view.icons.find((one) => one.name === view.auto_icon);
  const suggestion = found && found.command === command && found.program && !draft.program ? preset_suggest(found.file, found.program, found.home ?? "") : undefined;
  return (
    <Dialog title={draft.id ? t("编辑预设") : t("添加预设")} onClose={props.onClose} width={560} class="mdlg">
      <div
        onKeyDown={(event) => {
          // 列表里选一项的回车已经用掉了
          if (event.key === "Enter" && !event.isComposing && !event.defaultPrevented && (event.target as HTMLElement).tagName === "INPUT") {
            event.preventDefault();
            void save();
          }
        }}
      >
        {/* 窗口矮时表单在里面滚，按钮留在下面 */}
        <div class="pform" ref={form}>
          <label class="pf">
            <span class="pfl">{t("名称")}</span>
            <input class="field" ref={autofocus} placeholder={t("例如 开发服务器")} value={draft.name} onInput={(event) => edit({ name: event.currentTarget.value })} />
          </label>
          <div class="pf">
            <span class="pfl">{t("命令")}</span>
            <input
              class="field"
              placeholder={t("例如 npm run dev")}
              value={draft.command}
              onInput={(event) => {
                edit({ command: event.currentTarget.value });
                setLifted(null);
              }}
              onBlur={() => setDraft((now) => lift(now))}
            />
            <small>{lifted ? tf("已将 {var} 移入「配置目录」。", { var: lifted }) : t("在仓库目录中运行。")}</small>
            {suggestion && found && (
              <div class="psug">
                <span>{suggestion}</span>
                <button class="btn sm" onClick={() => edit({ program: found.program, home: found.home ?? "" })}>
                  {t("采用")}
                </button>
              </div>
            )}
          </div>
          <div class="prow2">
            <div class="pf pprog">
              <span class="pfl">{t("程序")}</span>
              <Popup
                align="left"
                button={(open, toggle) => (
                  <button class={`btn psel ${open ? "on" : ""}`} onClick={toggle}>
                    <Caret>
                      {programIcon && <PresetIcon icon={programIcon} />}
                      <span class="tx">{view.program_name}</span>
                    </Caret>
                  </button>
                )}
              >
                {(close) => (
                  <>
                    {view.programs.map((one, index) => (
                      <Fragment key={one.id}>
                        {(index === 1 || index === view.programs.length - 1) && <div class="psep" />}
                        <PickItem
                          text={one.name}
                          on={(draft.program ?? "") === one.id}
                          onClick={() => {
                            close();
                            edit({ program: one.id });
                          }}
                        />
                      </Fragment>
                    ))}
                  </>
                )}
              </Popup>
              <small>{view.program_hint}</small>
            </div>
            {view.config_var && (
              <div class="pf phome">
                <span class="pfl">
                  {t("配置目录")} <code>{view.config_var}</code>
                </span>
                <div class="phin">
                  <input class="field" placeholder={view.home_placeholder} value={draft.home ?? ""} onInput={(event) => edit({ home: event.currentTarget.value })} />
                  {homeList.length > 0 && (
                    <Popup
                      button={(open, toggle) => (
                        <button class={`ib phdd ${open ? "on" : ""}`} title={t("此主机上的配置目录")} onClick={toggle}>
                          <Icon name="down" />
                        </button>
                      )}
                    >
                      {(close) => (
                        <>
                          {homeList.map((one) => (
                            <PickItem
                              key={one.text}
                              text={one.text}
                              on={one.on}
                              onClick={() => {
                                close();
                                edit({ home: one.value });
                              }}
                            />
                          ))}
                        </>
                      )}
                    </Popup>
                  )}
                </div>
                <div class={`phs ${view.home_kind}`}>
                  {view.home_kind === "in" && <Icon name="check" />}
                  <span title={view.home_text}>{view.home_text}</span>
                </div>
              </div>
            )}
          </div>
          {view.runner.shown && (
            <PresetRunner
              look={view.runner}
              now={draft.runner ?? null}
              tried={tried > 0}
              onPick={(key) => {
                setTried(0);
                if (view.runner.key) boxes.current[view.runner.key] = draft.runner?.typed ?? typedOf(view.runner.cells);
                edit({ runner: pickRunner(key, view.runner, boxes.current) });
              }}
              onChange={(runner) => edit({ runner })}
              onLeave={(to) => {
                props.onClose();
                go(to);
              }}
            />
          )}
          <label class="pf">
            <span class="pfl">{t("继续上次的对话（可选）")}</span>
            <input class="field" placeholder={view.resume_placeholder} value={draft.resume ?? ""} onInput={(event) => set({ resume: event.currentTarget.value })} />
          </label>
          <div class="pf pf2">
            <span class="pfl">{t("图标和颜色")}</span>
            <div class="picons">
              {view.icons.map((one) => (
                <button
                  key={one.name}
                  class={`picn ${one.name === icon ? "on" : ""}`}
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
                  class={`phb ${(draft.hue ?? null) === hue ? "on" : ""}`}
                  title={hue === null ? t("默认颜色") : undefined}
                  onClick={() => set({ hue })}
                >
                  {hue === null ? (
                    <i class={ownColor.startsWith("#") ? "" : ownColor === "fg" ? "pfg" : "pmut"} style={ownColor.startsWith("#") ? { color: ownColor } : undefined} />
                  ) : (
                    <i class={`phue${hue}`} />
                  )}
                </button>
              ))}
            </div>
          </div>
          <div class="pf pf2">
            <span class="pfl">{t("出现在")}</span>
            <div class="pplaces">
              <PCheck label={t("新建终端")} on={draft.shown ?? true} onChange={(on) => set({ shown: on })} />
              {view.places.map(([place, label]) => (
                <PCheck key={place} label={label} on={places.includes(place)} onChange={(on) => togglePlace(place, on)} />
              ))}
            </div>
            <small>{t("可用变量：$sha、$branch、$file、$repo、$remote")}</small>
            {places.length > 0 && (
              <PCheck label={t("右键菜单命令在后台运行并显示输出")} on={draft.background ?? false} onChange={(on) => set({ background: on })} />
            )}
          </div>
        </div>
        {problem && <p class="pbad">{problem}</p>}
        <div class="dbtns">
          <button class="btn" onClick={props.onClose}>
            {t("取消")}
          </button>
          <button class="btn pri" disabled={Boolean(view.runner.problem)} title={view.runner.problem || undefined} onClick={() => void save()}>
            {t("保存")}
          </button>
        </div>
      </div>
    </Dialog>
  );
}

/** 「运行环境」：左边选主机或哪一种，头一格在它右边，其余的在下面各占一行。命令放不进去的写在下面。 */
function PresetRunner(props: { look: RunnerLook; now: Filling | null; tried: boolean; onPick: (key: string) => void; onChange: (now: Filling) => void; onLeave: (to: string) => void }) {
  const { look } = props;
  const plain = look.cells.filter((cell) => !cell.advanced);
  const first = plain[0];
  const rest = look.cells.filter((cell) => cell !== first);
  const form = (cells: FormCell[]) => (
    <PluginForm
      key={look.key}
      stack
      cells={cells}
      all={look.cells}
      typed={props.now?.typed ?? typedOf(look.cells)}
      source={sourceOf("runner", look.key)}
      errors={runnerErrors(look, props.tried)}
      onChange={(typed) => props.onChange({ key: look.key, values: {}, typed })}
    />
  );
  const why = look.problem || (look.key ? "" : look.blocked);
  return (
    <>
      <div class="pf penv">
        <div class="prow2">
          <div class="pf pprog">
            <span class="pfl">{t("运行环境|字段")}</span>
            <button
              class="btn psel"
              disabled={!look.key && Boolean(look.blocked)}
              title={look.name}
              onClick={(event) => menu(event.currentTarget, runnerItems(look, props.onPick), { min: event.currentTarget.offsetWidth })}
            >
              <Caret>
                <Mark mark={look.mark} />
                <span class="tx">{look.name}</span>
              </Caret>
            </button>
          </div>
          {first && <div class="pf phome">{form([first])}</div>}
        </div>
        {look.gone && (
          <div class="ns-lack">
            <Lacking kind="runner" plugin={look.plugin} id={look.key} onLeave={props.onLeave} />
          </div>
        )}
        {why && <small class={look.problem ? "bad" : ""}>{why}</small>}
      </div>
      {rest.length > 0 && form(rest)}
    </>
  );
}

interface CopyRow {
  preset: Preset;
  icon: IconView;
  state: "same" | "replace" | "new";
}

/**
 * 从其他主机复制：挑那边自己加的预设复制到这台。同名的替换，没有的加上。来源同电脑版：读到了的（连得上）
 * 才列，登录的这台在最前、其余按名字。
 */
function CopyDialog(props: { onClose: () => void }) {
  const host = core();
  const [stores, setStores] = useState<Record<string, { store?: unknown; error?: string }>>({});
  const [chosenSource, setSource] = useState<string | null>(null);
  const [picked, setPicked] = useState<string[] | null>(null);
  const candidates = otherHosts();
  useEffect(() => {
    for (const one of candidates) {
      void storeOf(one.chain).then(
        (store) => setStores((now) => ({ ...now, [one.chain]: { store } })),
        (err) => setStores((now) => ({ ...now, [one.chain]: { error: reason(err) } })),
      );
    }
  }, []);
  if (!host) return null;
  const sources = candidates
    .filter((one) => stores[one.chain]?.store !== undefined)
    .sort((a, b) => Number(a.chain !== "") - Number(b.chain !== "") || a.name.localeCompare(b.name));
  const pending = candidates.some((one) => !stores[one.chain]);
  const source = chosenSource ?? sources[0]?.chain ?? null;
  const got = source !== null ? stores[source] : undefined;
  const compared = (store: unknown) => JSON.parse(host.presets_compare(JSON.stringify(store))) as CopyRow[];
  const rows = got?.store ? compared(got.store) : [];
  const chosen = picked ?? rows.filter((row) => row.state === "new").map((row) => row.preset.id);
  const toggle = (id: string, on: boolean) => setPicked(on ? [...chosen, id] : chosen.filter((one) => one !== id));
  const picks = rows.filter((row) => row.state !== "same" && chosen.includes(row.preset.id)).map((row) => row.preset);
  const copy = async () => {
    if (picks.length === 0) return;
    if (await apply(JSON.parse(host.presets_copy(JSON.stringify(picks))))) props.onClose();
  };
  const name = sources.find((one) => one.chain === source)?.name ?? "";
  return (
    <Dialog title={t("从其他主机复制预设")} onClose={props.onClose} width={600} class="mdlg">
      <div
        class="pcopy"
        onKeyDown={(event) => {
          if (event.key === "Enter" && !event.isComposing && (event.target as HTMLElement).tagName !== "BUTTON") {
            event.preventDefault();
            void copy();
          }
        }}
        tabIndex={-1}
        ref={autofocus}
      >
        <div class="pcopy-h">
          <span class="mut">{t("来源")}</span>
          {sources.length > 0 && (
            <Popup
              align="left"
              button={(open, toggle) => (
                <button class={`btn sm ${open ? "on" : ""}`} onClick={toggle}>
                  <Caret>
                    <span class="tx">{name}</span>
                  </Caret>
                </button>
              )}
            >
              {(close) => (
                <>
                  {sources.map((one) => (
                    <PickItem
                      key={one.chain}
                      text={tf("{name} · {n} 个预设", { name: one.name, n: compared(stores[one.chain].store).length })}
                      on={one.chain === source}
                      onClick={() => {
                        close();
                        setSource(one.chain);
                        setPicked(null);
                      }}
                    />
                  ))}
                </>
              )}
            </Popup>
          )}
          <span class="sp" />
          <small class="mut">{tf("复制到 {name}", { name: hostName() })}</small>
        </div>
        <div class="pcopy-list">
          {source === null && pending && <div class="pcempty">{t("正在读取…")}</div>}
          {(source !== null || !pending) && rows.length === 0 && <div class="pcempty">{t("暂无自定义预设")}</div>}
          {rows.map((row) => (
            <div key={row.preset.id} class={`pcrow ${row.state}`}>
              <PCheck label="" disabled={row.state === "same"} on={row.state !== "same" && chosen.includes(row.preset.id)} onChange={(on) => toggle(row.preset.id, on)} />
              <span class="pcn">
                <PresetIcon icon={row.icon} />
                <span class="tx" title={row.preset.name}>
                  {row.preset.name}
                </span>
              </span>
              <span class="cmd" title={row.preset.command}>
                {row.preset.command}
              </span>
              <span class={`pcst ${row.state}`}>{row.state === "same" ? t("相同") : row.state === "replace" ? t("替换") : t("新增")}</span>
            </div>
          ))}
        </div>
        <small class="mut">{t("同名预设将被替换。")}</small>
        <div class="dbtns">
          <button class="btn" onClick={props.onClose}>
            {t("取消")}
          </button>
          <button class="btn pri" disabled={picks.length === 0} onClick={() => void copy()}>
            {tf("复制 {n} 个", { n: picks.length })}
          </button>
        </div>
      </div>
    </Dialog>
  );
}

// ---------- kuai 技能（同电脑版 fr-app/src/skill.rs） ----------

interface SkillRow {
  dir: string;
  shown: string;
  error: string;
  who: string;
  state: "installed" | "outdated" | "foreign" | "absent" | "";
  note: string;
}

/** 各台读到过的（断开后照旧显示，只读）：按主机名。 */
const skills = new Map<string, { list?: unknown; failed?: string; key?: string }>();

/** 预设页下面的「kuai 技能」：此主机上的程序读技能的目录、装没装，安装、更新、卸载、添加目录。 */
function SkillCard(props: { presets: Row[] }) {
  void tick.value;
  const live = link.value.phase === "live";
  const name = hostName();
  const hello = handshake();
  const [, redraw] = useState(0);
  const [asking, setAsking] = useState(false);
  const [busy, setBusy] = useState<string[]>([]);
  const [adding, setAdding] = useState(false);
  const here = skills.get(name) ?? {};
  // 目录从预设推出：预设变了、重连了再读一次
  const key = `${generation.value}\n${props.presets.map((row) => `${row.name}\t${row.command}\t${row.runs ?? ""}`).join("\n")}`;
  const load = () => {
    setAsking(true);
    call("skill.list", {})
      .then(
        (list) => skills.set(name, { list, key }),
        (err) => skills.set(name, { ...skills.get(name), failed: reason(err), key }),
      )
      .finally(() => {
        setAsking(false);
        redraw((n) => n + 1);
      });
  };
  useEffect(() => {
    if (live && here.key !== key) load();
  }, [live, key]);
  const run = (dir: string, method: string, params: object, failed: string) => {
    setBusy((now) => [...now, dir]);
    call(method, params)
      .catch((err) => say({ text: tf(failed, { err: reason(err) }), sticky: true }))
      .finally(() => {
        setBusy((now) => now.filter((one) => one !== dir));
        load();
      });
  };
  const install = (dir: string) => run(dir, "skill.install", { dir, lang: lang.value === "en" ? "en" : "zh" }, tk("安装技能失败：{err}"));
  const uninstall = (dir: string) => run(dir, "skill.uninstall", { dir }, tk("卸载技能失败：{err}"));
  const rows = here.list ? (JSON.parse(skill_rows(JSON.stringify(here.list), hello?.home ?? "", hello?.os === "windows")) as SkillRow[]) : null;
  return (
    <div class={`pskill ${live ? "" : "off"}`}>
      <div class="pskh">
        <span class="lb">
          <b>{t("kuai 技能")}</b>
          <small>{t("供 AI 程序调用 kuai，随常驻进程更新。")}</small>
        </span>
        <button class="btn sm" disabled={!live} onClick={() => setAdding(true)}>
          <Icon name="plus" />
          {t("添加目录…")}
        </button>
      </div>
      {!rows && !here.failed && <div class="pskr mut">{t("正在读取…")}</div>}
      {!rows && here.failed && (
        <div class="pskr">
          <span class="pskbad">{tf("无法读取：{err}", { err: here.failed })}</span>
          <button class="btn sm" disabled={!live || asking} onClick={load}>
            {t("重试")}
          </button>
        </div>
      )}
      {rows?.map((row) => {
        const enabled = live && !busy.includes(row.dir);
        return (
          <div key={row.dir || row.who} class="pskr">
            <span class={`pskdir ${row.dir ? "mono" : "warn"}`} title={row.dir ? row.shown : row.error}>
              {row.shown}
            </span>
            <span class="pskwho" title={row.who}>
              {row.who}
            </span>
            <span class="pskst">
              {row.state === "installed" && (
                <>
                  <span class="ok">
                    <Icon name="check" />
                    {t("已安装")}
                  </span>
                  <span class="mut">{row.note}</span>
                  <button class="plink" disabled={!enabled} onClick={() => uninstall(row.dir)}>
                    {t("卸载")}
                  </button>
                </>
              )}
              {row.state === "outdated" && (
                <>
                  <span class="warn">{row.note}</span>
                  <button class="btn sm" disabled={!enabled} onClick={() => install(row.dir)}>
                    {t("更新")}
                  </button>
                </>
              )}
              {row.state === "foreign" && <span class="warn">{row.note}</span>}
              {row.state === "absent" && (
                <button class="btn sm" disabled={!enabled} onClick={() => install(row.dir)}>
                  {t("安装")}
                </button>
              )}
            </span>
          </div>
        );
      })}
      {adding && (
        <SkillAdd
          onClose={() => setAdding(false)}
          onDone={(dir) => {
            setAdding(false);
            install(dir);
          }}
        />
      )}
    </div>
  );
}

/** 「添加目录…」：填一个技能目录，装到其中的 `kuai`；「浏览…」在主机上选。 */
function SkillAdd(props: { onClose: () => void; onDone: (dir: string) => void }) {
  const [dir, setDir] = useState("");
  const [browsing, setBrowsing] = useState(false);
  const submit = () => {
    if (dir.trim()) props.onDone(dir.trim());
  };
  return (
    <Dialog title={t("添加技能目录")} onClose={props.onClose} width={520} class="mdlg">
      <div class="pskadd">
        <div class="pskin">
          <span>{t("目录")}</span>
          <input
            class="field"
            ref={autofocus}
            placeholder={tf("例如 {example}", { example: "~/.codebuddy/skills" })}
            value={dir}
            onInput={(event) => setDir(event.currentTarget.value)}
            onKeyDown={(event) => event.key === "Enter" && !event.isComposing && submit()}
          />
          <button class="btn" onClick={() => setBrowsing(true)}>
            {t("浏览…")}
          </button>
        </div>
        <small class="mut">{t("将安装到其中的 kuai 子目录。")}</small>
      </div>
      <div class="dbtns">
        <button class="btn" onClick={props.onClose}>
          {t("取消")}
        </button>
        <button class="btn pri" onClick={submit}>
          {t("安装")}
        </button>
      </div>
      {browsing && (
        <DirBrowser
          title={t("选择技能目录")}
          start={dir.trim() || undefined}
          onClose={() => setBrowsing(false)}
          onPick={(picked) => {
            setBrowsing(false);
            setDir(picked);
          }}
        />
      )}
    </Dialog>
  );
}
