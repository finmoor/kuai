// 设置（同电脑版 fr-app/src/settings_page.rs）：左栏顶上是几台主机共用、搜索，下面各页分几组，右边是一页一页的分
// 组。外观、终端、快捷键这几页和主机存的那份对着改（look.ts）；预设、插件这些见 sections.ts，由它们各自的文件画。
import { signal } from "@preact/signals";
import { Fragment, type ComponentChildren } from "preact";
import { useEffect } from "preact/hooks";
import type { Me } from "./api";
import { auto_fetch_choices, auto_fetch_label, core_version, shell_name, term_palette } from "./core/fr_web";
import { Icon } from "./icons";
import { languageOptions } from "./languages";
import { ZoneDrop } from "./HostClock";
import { lang, langChoice, setLangChoice, t, tf, tk } from "./i18n";
import { autoFetchMinutes, setAutoFetch } from "./gitFetch";
import { findSettings, openSetting, type Found } from "./findSetting";
import { FilterField } from "./lay";
import { Mark } from "./marks";
import { canNotify, notifying, setNotifying } from "./notify";
import { KeysPage } from "./KeysPage";
import { PhonesSection } from "./ManagePhones";
import { SectionButton } from "./Manage";
import { loadMcp } from "./ManageMcp";
import { loadMemory } from "./ManageMemory";
import { NotifyChannels } from "./ManageNotify";
import { loadSkills } from "./ManageSkills";
import { loadForges } from "./forge";
import { loadPlugins } from "./plugins";
import { OWN, SHARED } from "./sections";
import { hostsBoard, useSync } from "./sync";
import { Aside, Btn, Card, Choice, Drop, Free, Line, PrefPage, Section, Stepper } from "./prefs";
import { call, can, core, generation, go, handshake, hostName, link, narrow, route, tick } from "./state";
import { CURSORS, LINE_HEIGHTS, SCROLLBACKS, SIZE, TERM_DEFAULTS, setTermPrefs, termPrefs, type TermCursor, type TermPrefs } from "./termPrefs";
import { CHAT_SIZES, fontChoices, isLight, look, setLook, setTheme, theme, UI_SIZE, UI_SIZES, type Theme } from "./theme";
import { attempt, fail, Switch } from "./ui";
import "./settings.css";

/** 浏览器说「可以装成应用」时给的事件：留着，点「安装」时用。 */
interface InstallPrompt extends Event {
  prompt(): Promise<void>;
}

const installer = signal<InstallPrompt | null>(null);
window.addEventListener("beforeinstallprompt", (event) => {
  event.preventDefault();
  installer.value = event as InstallPrompt;
});
window.addEventListener("appinstalled", () => (installer.value = null));

/** 左栏的搜索 */
const query = signal("");

/** 休眠的几项（同 ManageDaemon.tsx 读的那一份）。 */
interface SleepView {
  sleep?: boolean;
  sleep_after: number;
  sleep_text: string;
  sleep_choices: [number, string][];
}

interface Item {
  label: string;
  note?: string;
  control?: () => ComponentChildren;
  /** 整行自己画的（预览） */
  whole?: () => ComponentChildren;
  /** 改过的才有：恢复成默认的 */
  reset?: () => void;
}
interface Group {
  title?: string;
  /** 不要那块底，里面整块自己画 */
  plain?: boolean;
  items: Item[];
}
interface Page {
  key: string;
  title: string;
  /** 左栏这一页的图标 */
  icon: string;
  /** 页头标题后面的一句 */
  note?: string;
  groups: Group[];
  /** 整页自己画（快捷键、手机） */
  custom?: () => ComponentChildren;
}

/** 终端设置的一项改过了：怎么恢复。 */
function termReset(key: keyof TermPrefs): (() => void) | undefined {
  return termPrefs.value[key] === TERM_DEFAULTS[key] ? undefined : () => setTermPrefs({ [key]: TERM_DEFAULTS[key] });
}

/** 终端设置里的一个开关。 */
function termSwitch(key: "blink" | "copyOnSelect" | "ctrlV" | "lastLine", label: string, note?: string): Item {
  return { label, note, reset: termReset(key), control: () => <Switch small label={label} on={termPrefs.value[key]} onChange={(on) => setTermPrefs({ [key]: on })} /> };
}

/** 连着的这台 Windows 主机上装着的 shell：编号、名称。 */
const shells = signal<[string, string][]>([]);

/** 新终端用哪个 shell。在别的主机上选的、这台没有的照样写着。 */
function ShellPick() {
  const now = termPrefs.value.shell;
  useEffect(() => {
    call<{ shells: { id: string; label: string }[] }>("term.shells").then(
      (got) => (shells.value = got.shells.map((one) => [one.id, one.label])),
      () => undefined,
    );
  }, [generation.value]);
  const listed = shells.value.some(([id]) => id === now) || !now ? shells.value : [...shells.value, [now, shell_name(now)] as [string, string]];
  return <Choice label={t("默认 shell")} options={[["", t("自动")], ...listed]} value={now} onPick={(shell) => setTermPrefs({ shell })} />;
}

/** 选字体：每一项用它自己的字体显示；存着的这台电脑上没有的照样列出来。`first` 是空着时叫什么。 */
function fontItem(first: string, value: string, pick: (name: string) => void): Item {
  const names = fontChoices();
  const all = value && !names.includes(value) ? [value, ...names] : names;
  return {
    label: t("字体"),
    reset: value ? () => pick("") : undefined,
    control: () => <Choice label={t("字体")} options={[["", first], ...all.map((name): [string, string] => [name, name])]} value={value} font={(name) => name || undefined} onPick={pick} />,
  };
}

const px = (size: number): [number, string] => [size, `${size} px`];

function pages(me: Me): Page[] {
  // 连上了才知道主机能不能添加手机、是哪一版
  void generation.value;
  const shook = handshake();
  const term = termPrefs.value;
  const now = look.value;
  return [
    {
      key: "general",
      icon: "sliders",
      title: t("常规"),
      groups: [
        {
          title: t("语言和时区"),
          items: [
            {
              label: t("界面语言"),
              note: t("立即生效，已显示的通知不受影响。"),
              control: () => (
                <Choice
                  label={t("界面语言")}
                  options={[
                    ["system", t("跟随系统")],
                    ...languageOptions,
                  ]}
                  value={langChoice()}
                  onPick={setLangChoice}
                />
              ),
            },
            {
              label: t("时区"),
              note: t("界面中的时间按此时区显示，主机时区不同时附主机时间。"),
              control: () => <ZoneDrop />,
            },
          ],
        },
        {
          title: "Git",
          items: [
            {
              label: t("自动获取"),
              note: t("定时后台获取当前仓库（git fetch --all），需密码时跳过。"),
              control: () => <Choice label={t("自动获取")} options={Array.from(auto_fetch_choices(), (minutes): [number, string] => [minutes, auto_fetch_label(minutes)])} value={autoFetchMinutes()} onPick={setAutoFetch} />,
            },
          ],
        },
      ],
    },
    {
      key: "appearance",
      icon: "palette",
      title: t("外观"),
      groups: [
        {
          title: t("主题"),
          items: [
            {
              label: t("颜色模式"),
              control: () => (
                <Choice<Theme>
                  label={t("颜色模式")}
                  options={[
                    ["system", t("跟随系统")],
                    ["light", t("浅色")],
                    ["dark", t("深色")],
                  ]}
                  value={theme.value}
                  onPick={setTheme}
                />
              ),
            },
          ],
        },
        {
          title: t("界面"),
          items: [
            fontItem(t("默认"), now.uiFont, (uiFont) => setLook({ uiFont })),
            {
              label: t("字号"),
              reset: now.uiSize === UI_SIZE ? undefined : () => setLook({ uiSize: UI_SIZE }),
              control: () => <Choice label={t("字号")} options={UI_SIZES.map(px)} value={now.uiSize} onPick={(uiSize) => setLook({ uiSize })} />,
            },
          ],
        },
        { title: t("左栏"), items: [termSwitch("lastLine", t("显示最后一行输出"), t("在会话页的终端名称下显示。同屏显示的终端将减少。"))] },
      ],
    },
    {
      key: "terminal",
      icon: "term",
      title: t("终端"),
      note: t("改动立即作用于所有已打开的终端。"),
      groups: [
        {
          items: [
            { label: "", whole: () => <TermPreview /> },
            {
              label: t("字号"),
              note: t("终端内：Ctrl+加号或 Ctrl+减号调整，Ctrl+0 恢复默认。"),
              reset: termReset("size"),
              control: () => <Stepper label={t("字号")} value={term.size} min={SIZE.min} max={SIZE.max} onChange={(size) => setTermPrefs({ size })} />,
            },
            {
              label: t("行高"),
              reset: termReset("lineHeight"),
              control: () => <Choice label={t("行高")} options={LINE_HEIGHTS.map((one): [number, string] => [one, lineHeightLabel(one)])} value={term.lineHeight} onPick={(lineHeight) => setTermPrefs({ lineHeight })} />,
            },
          ],
        },
        {
          title: t("光标"),
          items: [
            {
              label: t("光标样式"),
              note: t("终端程序可临时更改光标样式。"),
              reset: termReset("cursor"),
              control: () => <Choice label={t("光标样式")} options={CURSORS.map((one): [TermCursor, string] => [one, cursorLabel(one)])} value={term.cursor} onPick={(cursor) => setTermPrefs({ cursor })} />,
            },
            termSwitch("blink", t("光标闪烁")),
          ],
        },
        {
          title: t("滚动和复制"),
          items: [
            {
              label: t("回滚行数"),
              note: t("每个终端保留的输出行数。远程主机重连后可查看最近 2,000 行。"),
              reset: termReset("scrollback"),
              control: () => (
                <Choice
                  label={t("回滚行数")}
                  options={SCROLLBACKS.map((one): [number, string] => [one, tf(one === TERM_DEFAULTS.scrollback ? tk("{n} 行（默认）") : tk("{n} 行"), { n: one.toLocaleString("en-US") })])}
                  value={term.scrollback}
                  onPick={(scrollback) => setTermPrefs({ scrollback })}
                />
              ),
            },
            termSwitch("copyOnSelect", t("选中即复制")),
            {
              label: t("右键"),
              reset: termReset("rightClick"),
              control: () => (
                <Choice
                  label={t("右键")}
                  options={[
                    ["paste", t("有选中时复制，否则粘贴")],
                    ["menu", t("显示菜单")],
                  ]}
                  value={term.rightClick}
                  onPick={(rightClick) => setTermPrefs({ rightClick })}
                />
              ),
            },
            termSwitch("ctrlV", t("Ctrl+V 交给程序"), t("启用后，使用 Ctrl+Shift+V 或 Shift+Insert 粘贴。")),
          ],
        },
        ...(shook?.os === "windows"
          ? [
              {
                title: t("新建终端"),
                items: [
                  {
                    label: t("默认 shell"),
                    note: [t("仅对新终端生效，用于所有 Windows 主机。"), core()?.shell_note()].filter(Boolean).join("\n"),
                    reset: termReset("shell"),
                    control: () => <ShellPick />,
                  },
                ],
              },
            ]
          : []),
      ],
    },
    {
      key: "alerts",
      icon: "bell",
      title: t("通知"),
      groups: [
        {
          title: t("Kuai 打开时"),
          items: [
            {
              label: t("会话待查看时发送浏览器通知"),
              note: t("等待确认、提问、出错时通知；此页面在前台时不通知。"),
              control: () => (
                <Switch
                  small
                  label={t("会话待查看时发送浏览器通知")}
                  on={notifying.value}
                  onChange={(on) =>
                    void setNotifying(on).then((done) => {
                      if (!done) fail(canNotify() ? t("浏览器未允许此网站发送通知。") : t("此浏览器不支持通知。"));
                    })
                  }
                />
              ),
            },
          ],
        },
        ...(can("notify") ? [{ title: t("Kuai 未打开时也发送"), plain: true, items: [{ label: "", whole: () => <NotifyChannels /> }] }] : []),
      ],
    },
    {
      key: "chat",
      icon: "messageSquare",
      title: t("对话"),
      groups: [
        {
          items: [
            {
              label: t("AI 会话默认显示"),
              note: t("终端中的 AI 程序关联了对话时生效，可在会话顶栏切换。"),
              reset: termReset("sessionShow"),
              control: () => (
                <Choice
                  label={t("AI 会话默认显示")}
                  options={[
                    ["terminal", t("终端")],
                    ["chat", t("对话")],
                  ]}
                  value={term.sessionShow}
                  onPick={(sessionShow) => setTermPrefs({ sessionShow })}
                />
              ),
            },
          ],
        },
        {
          title: t("字体"),
          items: [
            fontItem(t("跟随界面"), now.chatFont, (chatFont) => setLook({ chatFont })),
            {
              label: t("字号"),
              reset: now.chatSize ? () => setLook({ chatSize: 0 }) : undefined,
              control: () => <Choice label={t("字号")} options={[[0, t("跟随界面")], ...CHAT_SIZES.map(px)]} value={now.chatSize} onPick={(chatSize) => setLook({ chatSize })} />,
            },
            { label: "", whole: () => <ChatPreview /> },
          ],
        },
      ],
    },
    powerPage(),
    { key: "keys", icon: "keyboard", title: t("快捷键"), groups: [], custom: () => <KeysPage /> },
    ...(can("pair") ? [{ key: "phones", icon: "phone", title: t("手机"), groups: [], custom: () => <PhonesSection /> }] : []),
    {
      key: "about",
      icon: "info",
      title: t("关于"),
      groups: [
        {
          plain: true,
          items: [
            {
              label: "",
              whole: () => (
                <div class="st-ver">
                  <Mark size={56} />
                  <div>
                    <b>Kuai</b>
                    <span>{tf("版本 {version}", { version: core_version() })}</span>
                  </div>
                  <small>{`kuaid ${shook ? `${shook.version} · ${shook.os}` : me.version}`}</small>
                </div>
              ),
            },
          ],
        },
        ...(installer.value
          ? [
              {
                items: [
                  {
                    label: t("安装为应用"),
                    note: t("在独立窗口中打开，Ctrl+W、Ctrl+T 等按键可传入终端。"),
                    control: () => <Btn onClick={() => void installer.value?.prompt()}>{t("安装")}</Btn>,
                  },
                ],
              },
            ]
          : []),
        { title: t("更新"), items: [{ label: t("更新记录"), control: () => <OpenLink url={`${REPO}/blob/main/${lang.value.startsWith("zh") ? "CHANGELOG.zh-CN.md" : "CHANGELOG.md"}`} /> }] },
        {
          title: t("支持"),
          items: [
            {
              label: t("报告问题"),
              note: t("在 GitHub 新建 Issue。安全问题请通过仓库 Security 页的「Report a vulnerability」私下报告，勿公开提 Issue。"),
              control: () => <OpenLink url={`${REPO}/issues/new`} />,
            },
          ],
        },
        {
          title: t("关于"),
          items: [
            { label: t("源代码"), note: REPO.replace("https://", ""), control: () => <OpenLink url={REPO} /> },
            {
              label: t("许可证"),
              note: `Copyright © 2026 Finn\n${t("按 GNU GPL 3.0 或更高版本发布，可自由使用、修改和再分发，不提供任何担保。")}`,
              control: () => <OpenLink url={`${REPO}/blob/main/LICENSE`} />,
            },
          ],
        },
      ],
    },
  ];
}

/** 额度和休眠：各台主机的常驻进程都照着做，存在连着的这台上，由它同步给别的。 */
function powerPage(): Page {
  void tick.value;
  const host = core();
  const off = link.value.phase !== "live";
  const apply = (ops: string) => void attempt(() => call("state.apply", { ops: JSON.parse(ops) as unknown[] }));
  const items: { quota: Item[]; sleep: Item[] } = { quota: [], sleep: [] };
  if (host) {
    const now = JSON.parse(host.quota_setting()) as { on: boolean; every: number; text: string; go_on: boolean; choices: [number, string][] };
    const view = JSON.parse(host.daemon_view("", hostName(), handshake()?.os === "windows", JSON.stringify(handshake()?.capabilities ?? []))) as SleepView;
    if (can("quota_set"))
      items.quota.push({
        label: t("定时查询用量"),
        note: t("Claude Code、Codex、Antigravity CLI 的订阅；查询不消耗额度，关闭后不显示额度。"),
        control: () => (
          <>
            {now.on && <Drop text={now.text} disabled={off} items={() => now.choices.map(([minutes, text]) => ({ text, on: minutes === now.every, run: () => apply(host.set_quota(true, minutes)) }))} />}
            <Switch small on={now.on} label={t("定时查询用量")} disabled={off} onChange={(on) => apply(host.set_quota(on, 0))} />
          </>
        ),
      });
    if (can("go_on"))
      items.quota.push({
        label: t("额度重置后自动继续"),
        note: t("会话因额度用完停下的，重置后自动发送“继续”；可在会话中单独开关。"),
        control: () => <Switch small on={now.go_on} label={t("额度重置后自动继续")} disabled={off} onChange={(on) => apply(host.set_go_on(on))} />,
      });
    if (view.sleep !== undefined)
      items.sleep.push({
        label: t("休眠闲置的 AI 会话"),
        note: t("结束程序以释放内存，可随时恢复。"),
        control: () => (
          <>
            {view.sleep && <Drop text={view.sleep_text} disabled={off} items={() => view.sleep_choices.map(([minutes, text]) => ({ text, on: minutes === view.sleep_after, run: () => apply(host.set_sleep(true, minutes)) }))} />}
            <Switch small on={view.sleep ?? false} label={t("休眠闲置的 AI 会话")} disabled={off} onChange={(on) => apply(host.set_sleep(on, 0))} />
          </>
        ),
      });
  }
  return {
    key: "power",
    icon: "gauge",
    title: t("额度和休眠"),
    groups: [
      { title: t("额度"), items: items.quota },
      { title: t("休眠"), items: items.sleep },
    ].filter((group) => group.items.length > 0),
  };
}

/** 对话页底下的预览：一句话、一段回答，按现在的字体和字号画（同电脑版 `font_preview`）。 */
function ChatPreview() {
  return (
    <div class="st-chat">
      <p class="mine">{t("运行测试，修复发现的问题。")}</p>
      <p>{t("已修复 3 处问题，测试全部通过。")}</p>
    </div>
  );
}

const [RED, GREEN, BLUE, DIM] = [1, 2, 4, 8];
type Seg = string | [color: number, text: string];
const PROMPT: Seg[] = [[GREEN, "PS"], " ", [BLUE, "C:\\work\\kuai"], "> "];
/** 终端预览里的内容（同电脑版 terminal/preview.rs）：提示符、彩色、中文、表格线 */
const SAMPLE: Seg[][] = [
  [...PROMPT, "git status -sb"],
  [[GREEN, "## main"], "...", [RED, "origin/main"], " [ahead 1]"],
  [" ", [RED, "M"], " crates/fr-app/src/terminal/mod.rs"],
  [[RED, "??"], " docs/终端设置.md"],
  [...PROMPT, "ls docs"],
  [[DIM, "名称              大小    修改时间"]],
  ["架构.md           48 KB   11-13 21:05"],
  ["界面文案规范.md   6 KB    11-13 10:12"],
  ["┌──────────┬─────────┐"],
  ["│ 构建     │ ", [GREEN, "52.8s"], "   │"],
  ["│ 测试     │ ", [GREEN, "146 项"], "  │"],
  ["└──────────┴─────────┘"],
  PROMPT,
];

/** 中文占两格，和终端里一样对得齐。 */
function cells(text: string): ComponentChildren {
  return text.split(/([\u2e80-\u9fff\uff00-\uff60])/).map((part, index) => (index % 2 ? <i key={index}>{part}</i> : part));
}

/** 终端的预览：字号、行高、光标改了以后终端里就是这个样子。 */
function TermPreview() {
  const { size, lineHeight, cursor, blink } = termPrefs.value;
  const colors = term_palette(!isLight());
  return (
    <pre class="st-term" aria-hidden="true" style={{ fontSize: `${size}px`, lineHeight: String(lineHeight) }}>
      {SAMPLE.map((line, at) => (
        <Fragment key={at}>
          {line.map((seg, index) =>
            typeof seg === "string" ? (
              cells(seg)
            ) : (
              <span key={index} style={{ color: colors[seg[0]] }}>
                {cells(seg[1])}
              </span>
            ),
          )}
          {at < SAMPLE.length - 1 ? "\n" : <u class={`${cursor} ${blink ? "blink" : ""}`} />}
        </Fragment>
      ))}
    </pre>
  );
}

/** 公开仓库（同电脑版 update::repo_url） */
const REPO = "https://github.com/finmoor/kuai";

function OpenLink(props: { url: string }) {
  return (
    <a class="btn h24" href={props.url} target="_blank" rel="noreferrer">
      <Icon name="ext" />
      {t("打开")}
    </a>
  );
}

/** 行高的写法（同电脑版：1.0 紧凑、1.25 默认、1.6 宽松）。 */
function lineHeightLabel(height: number): string {
  if (height === 1) return t("1.0（紧凑）");
  if (height === 1.25) return t("1.25（默认）");
  if (height === 1.6) return t("1.6（宽松）");
  return String(height);
}

function cursorLabel(cursor: TermCursor): string {
  return cursor === "block" ? t("方块") : cursor === "bar" ? t("竖线") : t("下划线");
}

/** 设置自己的几页，看着的那一页。 */
function shown(me: Me): { all: Page[]; now: Page } {
  const all = pages(me);
  const at = route.value;
  const key = (at.page === "settings" ? at.section : undefined) ?? "general";
  return { all, now: all.find((page) => page.key === key) ?? all[0] };
}

/** 搜索时点开的那一条 */
const picked = signal("");
const keyOf = (one: Found) => `${one.page} ${one.name}`;

function openFound(one: Found): void {
  picked.value = keyOf(one);
  openSetting(one);
}

/** 搜到的各项：共用的在上，这台主机自己的在它的名字下面。 */
function FoundList(props: { found: Found[]; all: Page[] }) {
  const { found, all } = props;
  if (found.length === 0) return <div class="st-nohit">{t("没有匹配的设置")}</div>;
  const icon = (page: string) => all.find((one) => one.key === page)?.icon ?? [...SHARED.flat(), ...OWN].find((one) => one.key === page)?.icon ?? "gear";
  const row = (one: Found) => (
    <button key={keyOf(one)} class={`nr ${picked.value === keyOf(one) ? "on" : ""}`} onClick={() => openFound(one)}>
      <Icon name={icon(one.page)} />
      <span class="nt">{one.name}</span>
      {one.at && <span class="n">{one.at}</span>}
    </button>
  );
  const own = found.filter((one) => one.host);
  return (
    <>
      <div class="st-group">{found.filter((one) => !one.host).map(row)}</div>
      {own.length > 0 && (
        <div class="st-group">
          <div class="st-host">{hostName()}</div>
          {own.map(row)}
        </div>
      )}
    </>
  );
}

/** 左栏从上到下的几组；共用的几页（sections.ts）接在自己的几页后面。 */
const GROUPS = [["general", "appearance", "terminal", "chat", "keys", "alerts"], ["power"], [], ["phones"], ["about"]];

export function SettingsSide(props: { me: Me }) {
  void lang.value;
  useSync();
  const { all, now } = shown(props.me);
  const at = route.value;
  // 共用的几页后面的数：连上了读一次（各页自己还会再读）
  const phase = link.value.phase;
  useEffect(() => {
    void loadMcp();
    void loadSkills();
    void loadMemory();
    void loadPlugins();
    if (can("forges")) void loadForges();
  }, [phase, generation.value]);
  // 手机宽时列表是单独一页：还没点进哪一页
  const listing = narrow.value && at.page === "settings" && !at.section;
  const board = hostsBoard();
  const own = (key: string) => {
    const page = all.find((one) => one.key === key);
    return page ? [<PageButton key={key} page={page} on={!listing && at.page === "settings" && key === now.key} />] : [];
  };
  const groups = GROUPS.map((keys, index) => {
    const rows = (SHARED[index - 1] ?? []).filter((row) => row.when?.() ?? true);
    return [...rows.map((row) => <SectionButton key={row.key} section={row} on={at.page === "manage" && at.section === row.key} />), ...keys.flatMap(own)];
  }).filter((rows) => rows.length > 0);
  const found = query.value.trim() ? findSettings(query.value) : null;
  return (
    <div class="side">
      {board?.shared && (
        <button class="st-scope" onClick={() => go("/manage/hosts")}>
          {board.note}
        </button>
      )}
      <div class="st-head">
        <FilterField
          search
          placeholder={t("搜索设置")}
          value={query.value}
          onInput={(text) => ((query.value = text), (picked.value = ""))}
          onKeyDown={(event) => {
            if (event.isComposing) return;
            if (event.key === "Enter" && found?.[0]) openFound(found[0]);
            if (event.key === "Escape" && query.value) event.stopPropagation(), (query.value = "");
          }}
        />
      </div>
      <div class="sbody">
        {found ? (
          <FoundList found={found} all={all} />
        ) : (
          groups.map((rows, index) => (
            <div key={index} class="st-group">
              {rows}
            </div>
          ))
        )}
      </div>
    </div>
  );
}

function PageButton(props: { page: Page; on: boolean }) {
  const { page } = props;
  return (
    <button class={`nr ${props.on ? "on" : ""}`} onClick={() => go(`/settings/${page.key}`)}>
      <Icon name={page.icon} />
      <span class="nt">{page.title}</span>
    </button>
  );
}

export function SettingsPage(props: { me: Me }) {
  void lang.value;
  const { now } = shown(props.me);
  if (now.custom) return <>{now.custom()}</>;
  const changed = now.groups.flatMap((group) => group.items).flatMap((item) => item.reset ?? []);
  return (
    <PrefPage key={now.key} title={now.title} note={now.note} back="/settings" side={changed.length > 0 && <Aside onClick={() => changed.forEach((reset) => reset())}>{t("恢复默认")}</Aside>}>
      {now.groups.map((group, index) => {
        const rows = group.items.map((item) =>
          item.whole ? (
            <Fragment key="whole">{group.plain ? item.whole() : <Free>{item.whole()}</Free>}</Fragment>
          ) : (
            <Line key={item.label} title={item.label} note={item.note}>
              {item.control?.()}
            </Line>
          ),
        );
        return (
          <Section key={group.title ?? index} title={group.title}>
            {group.plain ? rows : <Card>{rows}</Card>}
          </Section>
        );
      })}
    </PrefPage>
  );
}
