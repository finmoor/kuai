// 设置 → 快捷键（同电脑版 keys_page.rs）：上面是键盘图（看全局、找空着的键），下面分组列出全部快捷键（看清楚、改）。
// 两边联动：鼠标停在下面一项上，键盘图换到它那一层、圈出它的键；点键盘上用了的键，下面滚到那一项；点空着的键，
// 就地分给一个还没有快捷键的操作；录新的键时键盘图跟着亮出按下的键。改过的存在这个浏览器里。
import type { ComponentChildren } from "preact";
import { useEffect, useState } from "preact/hooks";
import { Back } from "./Head";
import { Icon } from "./icons";
import { t, tf } from "./i18n";
import { browserTakes, changed, check, comboOf, display, ENTRIES, GROUPS, keymap, keysOf, ownerOf, recording, resetAll, setKeys, split, terminalUse, type KeyEntry, type KeyGroup } from "./keys";
import { narrow } from "./state";
import "./keys.css";

/** 键盘图的一层：按着哪几个修饰键 */
type Layer = "ctrl-" | "ctrl-shift-" | "alt-" | "ctrl-alt-" | "";
const LAYERS: [Layer, string][] = [
  ["ctrl-", "Ctrl +"],
  ["ctrl-shift-", "Ctrl+Shift +"],
  ["alt-", "Alt +"],
  ["ctrl-alt-", "Ctrl+Alt +"],
  ["", "无修饰键"],
];

/** 一个键在哪一层；画不出来的（Shift+Alt……）是 null。写法见 keys.ts 的 `norm`（ctrl、alt、shift 的先后）。 */
function layerOf(keys: string): Layer | null {
  const [mods] = split(keys);
  if (mods.ctrl && !mods.alt && !mods.shift) return "ctrl-";
  if (mods.ctrl && !mods.alt && mods.shift) return "ctrl-shift-";
  if (!mods.ctrl && mods.alt && !mods.shift) return "alt-";
  if (mods.ctrl && mods.alt && !mods.shift) return "ctrl-alt-";
  if (!mods.ctrl && !mods.alt && !mods.shift) return "";
  return null;
}

/** 这一层的键（keys.ts 的写法：ctrl、alt、shift 的先后）。 */
const keyIn = (layer: Layer, name: string) => (layer === "ctrl-shift-" ? `ctrl-shift-${name}` : `${layer}${name}`);

/** 键盘图（同电脑版 ROWS）：键名（空的是空位或修饰键）、键上的字、几格宽；每行 15 格。 */
type Cap = [string, string, number];
const MODIFIERS = ["Ctrl", "Shift", "Alt", "Win", "Caps"];
const ROWS: Cap[][] = [
  [
    ["escape", "Esc", 1],
    ["", "", 1],
    ["f1", "F1", 1],
    ["f2", "F2", 1],
    ["f3", "F3", 1],
    ["f4", "F4", 1],
    ["", "", 0.5],
    ["f5", "F5", 1],
    ["f6", "F6", 1],
    ["f7", "F7", 1],
    ["f8", "F8", 1],
    ["", "", 0.5],
    ["f9", "F9", 1],
    ["f10", "F10", 1],
    ["f11", "F11", 1],
    ["f12", "F12", 1],
  ],
  [
    ["`", "`", 1],
    ["1", "1", 1],
    ["2", "2", 1],
    ["3", "3", 1],
    ["4", "4", 1],
    ["5", "5", 1],
    ["6", "6", 1],
    ["7", "7", 1],
    ["8", "8", 1],
    ["9", "9", 1],
    ["0", "0", 1],
    ["-", "-", 1],
    ["=", "=", 1],
    ["backspace", "Backspace", 2],
  ],
  [
    ["tab", "Tab", 1.5],
    ["q", "Q", 1],
    ["w", "W", 1],
    ["e", "E", 1],
    ["r", "R", 1],
    ["t", "T", 1],
    ["y", "Y", 1],
    ["u", "U", 1],
    ["i", "I", 1],
    ["o", "O", 1],
    ["p", "P", 1],
    ["[", "[", 1],
    ["]", "]", 1],
    ["\\", "\\", 1.5],
  ],
  [
    ["", "Caps", 1.75],
    ["a", "A", 1],
    ["s", "S", 1],
    ["d", "D", 1],
    ["f", "F", 1],
    ["g", "G", 1],
    ["h", "H", 1],
    ["j", "J", 1],
    ["k", "K", 1],
    ["l", "L", 1],
    [";", ";", 1],
    ["'", "'", 1],
    ["enter", "Enter", 2.25],
  ],
  [
    ["", "Shift", 2.25],
    ["z", "Z", 1],
    ["x", "X", 1],
    ["c", "C", 1],
    ["v", "V", 1],
    ["b", "B", 1],
    ["n", "N", 1],
    ["m", "M", 1],
    [",", ",", 1],
    [".", ".", 1],
    ["/", "/", 1],
    ["", "Shift", 2.75],
  ],
  [
    ["", "Ctrl", 1.25],
    ["", "Win", 1.25],
    ["", "Alt", 1.25],
    ["space", "Space", 4.75],
    ["left", "←", 1],
    ["up", "↑", 1],
    ["down", "↓", 1],
    ["right", "→", 1],
    ["", "Alt", 1.25],
    ["", "Ctrl", 1.25],
  ],
];

/** 这一层按着这个修饰键（键盘图上点亮） */
function holds(layer: Layer, cap: string): boolean {
  if (cap === "Ctrl") return layer.startsWith("ctrl-");
  if (cap === "Shift") return layer === "ctrl-shift-";
  if (cap === "Alt") return layer === "alt-" || layer === "ctrl-alt-";
  return false;
}

/** 每一组在键盘图上的颜色（同电脑版 group_color，工作区那一组颜色里挑；终端里的用次要文字色）。 */
const GROUP_HUE: Record<KeyGroup, string> = {
  window: "var(--whue0)",
  page: "var(--whue1)",
  new: "var(--whue4)",
  hub: "var(--whue2)",
  git: "var(--whue3)",
  file: "var(--whue5)",
  terminal: "var(--mute)",
};

/** 键帽：Ctrl、Shift、B 一个一块；`big` 是录键时的大号。 */
function Caps(props: { keys: string; big?: boolean }) {
  return (
    <span class={`kcaps ${props.big ? "big" : ""}`}>
      {display(props.keys)
        .split("+")
        .map((part, at) => (
          <kbd key={at}>{part}</kbd>
        ))}
    </span>
  );
}

/** 一项现在的键：几个之间写「或」，没有写「未设置」。 */
function KeysView(props: { keys: string[] }) {
  if (props.keys.length === 0) return <span class="kunset">{t("未设置")}</span>;
  return (
    <span class="kview">
      {props.keys.map((keys, at) => (
        <>
          {at > 0 && <span class="kor">{t("或")}</span>}
          <Caps keys={keys} />
        </>
      ))}
    </span>
  );
}

/** 键盘图上一个键的提示：谁在用、终端程序常用来做什么、没人用。 */
function keyTip(keys: string): string {
  const owner = ownerOf(keys);
  if (owner) return `${display(keys)}：${t(owner.name)}`;
  const use = terminalUse(keys);
  return use
    ? tf("{keys}：终端程序常用（{what}）", {
        keys: display(keys),
        what: t(use),
      })
    : tf("{keys}：未使用", { keys: display(keys) });
}

export function KeysPage() {
  void keymap.value;
  const [query, setQuery] = useState("");
  const [byKey, setByKey] = useState(false);
  const [keyQuery, setKeyQuery] = useState<string | null>(null);
  const [onlyChanged, setOnlyChanged] = useState(false);
  const [layer, setLayer] = useState<Layer>("ctrl-");
  const [folded, setFolded] = useState(false);
  const [hover, setHover] = useState<string | null>(null);
  const [free, setFree] = useState<string | null>(null);
  const [rec, setRec] = useState<{ id: string; keys: string | null } | null>(null);
  const [flash, setFlash] = useState<string | null>(null);

  // 录键、按键搜索时：按什么都送到这里，不分给动作
  useEffect(() => {
    recording.on = rec !== null || byKey;
    if (!recording.on) return;
    const key = (event: KeyboardEvent) => {
      if (event.isComposing) return;
      const combo = comboOf(event);
      if (!combo) return;
      event.preventDefault();
      event.stopPropagation();
      if (rec) {
        if (combo === "escape") return setRec(null);
        if (combo === "enter" && rec.keys) return commit(rec.id, rec.keys);
        if (combo === "backspace" || combo === "delete") {
          const entry = ENTRIES.find((one) => one.id === rec.id);
          if (entry) setKeys(entry, []);
          return setRec(null);
        }
        return setRec({ ...rec, keys: combo });
      }
      if (combo === "escape") {
        setByKey(false);
        setKeyQuery(null);
      } else setKeyQuery(combo);
    };
    window.addEventListener("keydown", key, true);
    return () => {
      recording.on = false;
      window.removeEventListener("keydown", key, true);
    };
  }, [rec, byKey]);

  const commit = (id: string, keys: string) => {
    const entry = ENTRIES.find((one) => one.id === id);
    if (!entry) return;
    const verdict = check(id, keys);
    if (!verdict.ok && !("taken" in verdict)) return;
    // 别的操作在用：从那一项去掉
    if (!verdict.ok && "taken" in verdict)
      setKeys(
        verdict.taken,
        keysOf(verdict.taken).filter((one) => one !== keys),
      );
    setKeys(entry, [keys]);
    setRec(null);
    setFree(null);
    shine(id);
  };
  const shine = (id: string) => {
    setFlash(id);
    window.setTimeout(() => setFlash((now) => (now === id ? null : now)), 1200);
  };
  const jump = (id: string) => {
    setQuery("");
    setOnlyChanged(false);
    setKeyQuery(null);
    requestAnimationFrame(() => document.getElementById(`key-${id}`)?.scrollIntoView({ block: "nearest" }));
    shine(id);
  };

  // 键盘图看哪一层：正在录的、点了的空键、鼠标停着的那一项的键在哪层就看哪层
  const focusKeys = rec?.keys ?? free ?? (hover ? keysOf(ENTRIES.find((one) => one.id === hover)!)[0] : undefined);
  const shown = (focusKeys !== undefined ? layerOf(focusKeys) : null) ?? layer;
  const hovered = hover ? keysOf(ENTRIES.find((one) => one.id === hover)!)[0] : undefined;
  const recTone = (() => {
    if (!rec?.keys) return "";
    const verdict = check(rec.id, rec.keys);
    if (verdict.ok) return "ok";
    return "taken" in verdict ? "warn" : "bad";
  })();

  const needle = query.trim().toLowerCase();
  const visible = ENTRIES.filter((entry) => {
    if (onlyChanged && !changed(entry)) return false;
    if (keyQuery) return keysOf(entry).includes(keyQuery);
    if (!needle) return true;
    return `${t(entry.name)} ${entry.desc ? t(entry.desc) : ""} ${keysOf(entry).map(display).join(" ")}`.toLowerCase().includes(needle);
  });
  const anyChanged = ENTRIES.some((entry) => changed(entry));

  const keyboard = (
    <div class="kbd-panel">
      <div class="kbd-top">
        <button class="kbd-fold" onClick={() => (setFolded(!folded), setFree(null))}>
          <Icon name={folded ? "right" : "down"} />
          {t("键盘图")}
          {folded && <span class="kbd-foldn">{t("查看未使用的键")}</span>}
        </button>
        {!folded && (
          <>
            <span class="kbd-tabs">
              {LAYERS.map(([one, label]) => (
                <button key={one} class={one === shown ? "on" : ""} onClick={() => (setLayer(one), setFree(null))}>
                  {one === "" ? t(label) : label}
                </button>
              ))}
            </span>
            <span class="kbd-legend">
              <span>
                <i class="used" />
                {t("已使用")}
              </span>
              <span>
                <i class="tu" />
                {t("终端程序常用")}
              </span>
              <span>
                <i />
                {t("未使用")}
              </span>
            </span>
          </>
        )}
      </div>
      {!folded && (
        <>
          <div class="kbd-rows">
            {ROWS.map((row, rowAt) => (
              <div key={rowAt} class={`kbd-row ${rowAt === 0 ? "fn" : ""}`}>
                {row.map(([name, cap, units], at) => {
                  const width = { flex: `${units} ${units} 0` };
                  if (!name && !cap) return <span key={at} class="kk gap" style={width} />;
                  if (!name && MODIFIERS.includes(cap)) {
                    return (
                      <span key={at} class={`kk mod ${holds(shown, cap) ? "lit" : ""}`} style={width}>
                        {cap}
                      </span>
                    );
                  }
                  const keys = keyIn(shown, name);
                  const owner = ownerOf(keys);
                  const pass = !owner && terminalUse(keys) !== null;
                  const lit = hovered === keys || free === keys;
                  const recHere = rec?.keys === keys;
                  return (
                    <button
                      key={at}
                      class={`kk ${owner ? "used" : pass ? "tu" : ""} ${lit ? "lit" : ""} ${recHere ? `rec ${recTone}` : ""}`}
                      style={{
                        ...width,
                        ...(owner ? { "--kc": GROUP_HUE[owner.group] } : {}),
                      }}
                      title={keyTip(keys)}
                      onClick={() => {
                        if (owner) {
                          setFree(null);
                          setHover(null);
                          jump(owner.id);
                        } else {
                          setRec(null);
                          setFree(free === keys ? null : keys);
                        }
                      }}
                    >
                      <b>{cap}</b>
                      {owner && rowAt > 0 && <small>{t(owner.name)}</small>}
                    </button>
                  );
                })}
              </div>
            ))}
          </div>
          <Status free={free} hover={hover} onAssign={commit} onCancel={() => setFree(null)} />
        </>
      )}
    </div>
  );

  return (
    <div class="setpg">
      <div class="setpage kp">
        <h2>
          {narrow.value && <Back to="/settings" />}
          {t("快捷键")}
        </h2>
        <div class="kp-body">
          <p class="kp-note">{t("终端有焦点时，Kuai 只处理终端快捷键，其余按键交给终端程序。")}</p>
          <div class="kp-bar">
            {byKey ? (
              <span class="kp-bykey">
                <Icon name="keyboard" />
                {keyQuery ? (
                  <>
                    <Caps keys={keyQuery} />
                    {t("Esc 退出按键搜索")}
                  </>
                ) : (
                  t("按组合键查询…")
                )}
              </span>
            ) : (
              <label class="kp-search">
                <Icon name="search" />
                <input type="text" value={query} spellcheck={false} onInput={(event) => setQuery(event.currentTarget.value)} />
                {query && (
                  <button class="ib" onClick={() => setQuery("")}>
                    <Icon name="x" />
                  </button>
                )}
              </label>
            )}
            <button class={`btn sm ${byKey ? "on" : ""}`} title={t("按组合键查询用途")} onClick={() => (setByKey(!byKey), setKeyQuery(null), setRec(null))}>
              <Icon name="keyboard" />
              {t("按键搜索")}
            </button>
            <button class={`btn sm ${onlyChanged ? "on" : ""}`} onClick={() => setOnlyChanged(!onlyChanged)}>
              {t("仅显示已修改")}
            </button>
            <button class="btn sm" disabled={!anyChanged} onClick={() => resetAll()}>
              {t("全部恢复默认")}
            </button>
          </div>
          {keyboard}
          <div class="kp-scroll">
            {GROUPS.map((group) => {
              const rows = visible.filter((entry) => entry.group === group.key);
              if (rows.length === 0) return null;
              const allKeep = ENTRIES.filter((entry) => entry.group === group.key).every((entry) => entry.scope === "keep");
              return (
                <div key={group.key} class="kp-grp">
                  <h5>
                    <i style={{ background: GROUP_HUE[group.key] }} />
                    {t(group.title)}
                    {group.note && <span>{t(group.note)}</span>}
                  </h5>
                  <div class="kp-list">
                    {rows.map((entry) => (
                      <Row
                        key={entry.id}
                        entry={entry}
                        allKeep={allKeep}
                        rec={rec?.id === entry.id ? rec : null}
                        lit={hover === entry.id}
                        flash={flash === entry.id}
                        onHover={(on) => !rec && !free && setHover(on ? entry.id : hover === entry.id ? null : hover)}
                        onRecord={() => (setByKey(false), setFree(null), setRec({ id: entry.id, keys: null }))}
                        onCommit={commit}
                        onCancel={() => setRec(null)}
                      />
                    ))}
                  </div>
                </div>
              );
            })}
            {visible.length === 0 && <div class="kp-none">{t("没有匹配的快捷键")}</div>}
          </div>
        </div>
      </div>
    </div>
  );
}

/** 键盘图下面那一行：鼠标停在一项上时写它的键；点了空键时列能分给谁。 */
function Status(props: { free: string | null; hover: string | null; onAssign: (id: string, keys: string) => void; onCancel: () => void }) {
  const { free, hover } = props;
  if (free) {
    const candidates = ENTRIES.filter((entry) => entry.scope !== "fixed" && keysOf(entry).length === 0);
    const use = terminalUse(free);
    return (
      <div class="kbd-status free">
        <Caps keys={free} />
        <b>{t("未使用")}</b>
        <span class={use ? "warn" : ""}>
          {use
            ? tf("终端常用此键（{what}）。分配后也会在终端中触发此操作。", {
                what: t(use),
              })
            : t("分配给尚无快捷键的操作：")}
        </span>
        {candidates.map((entry) => (
          <button key={entry.id} class="btn sm" onClick={() => props.onAssign(entry.id, free)}>
            {t(entry.name)}
          </button>
        ))}
        <button class="btn sm" onClick={props.onCancel}>
          {t("取消")}
        </button>
      </div>
    );
  }
  const entry = hover ? ENTRIES.find((one) => one.id === hover) : undefined;
  const keys = entry ? keysOf(entry)[0] : undefined;
  if (entry && keys) {
    const offMap = layerOf(keys) === null || !ROWS.some((row) => row.some(([name]) => name && split(keys)[1] === name));
    return (
      <div class="kbd-status">
        {offMap
          ? tf("{keys} · {name}（键盘图未列出）", {
              keys: display(keys),
              name: t(entry.name),
            })
          : `${display(keys)} · ${t(entry.name)}`}
      </div>
    );
  }
  return <div class="kbd-status">{t("点击已使用的键定位操作，点击未使用的键分配。")}</div>;
}

function Row(props: {
  entry: KeyEntry;
  allKeep: boolean;
  rec: { id: string; keys: string | null } | null;
  lit: boolean;
  flash: boolean;
  onHover: (on: boolean) => void;
  onRecord: () => void;
  onCommit: (id: string, keys: string) => void;
  onCancel: () => void;
}) {
  const { entry, rec } = props;
  const keys = keysOf(entry);
  const edited = changed(entry);
  const scope = props.allKeep ? "" : entry.scope === "keep" ? t("终端中可用") : entry.scope === "pass" ? t("终端中由程序处理") : "";
  const browser = keys.some(browserTakes) ? t("浏览器标签页中由浏览器处理") : "";
  const desc = [entry.desc ? t(entry.desc) : "", scope, browser].filter(Boolean).join(" · ");
  let chip: ComponentChildren;
  if (entry.scope === "fixed") {
    chip = (
      <span class="kchip fixed" title={t("由终端或输入框处理，不可修改")}>
        <KeysView keys={keys} />
      </span>
    );
  } else if (rec) {
    chip = (
      <span class="kchip rec">
        <i />
        {rec.keys ? <Caps keys={rec.keys} /> : <span class="kwait">{t("按下组合键…")}</span>}
      </span>
    );
  } else {
    chip = (
      <button class="kchip" title={t("点击修改")} onClick={props.onRecord}>
        <KeysView keys={keys} />
      </button>
    );
  }
  const reset = edited && !rec && (
    <button
      class="ib"
      title={tf("恢复默认（{keys}）", {
        keys: entry.defaults[0] ? display(entry.defaults[0]) : t("未设置"),
      })}
      onClick={() => setKeys(entry, entry.defaults)}
    >
      <Icon name="undo" />
    </button>
  );
  return (
    <div id={`key-${entry.id}`} class={`kp-item ${props.lit ? "lit" : ""} ${props.flash ? "flash" : ""}`} onMouseEnter={() => props.onHover(true)} onMouseLeave={() => props.onHover(false)}>
      <div class="kp-row">
        <div class="kp-tx">
          <span class="kp-name">
            {t(entry.name)}
            {edited && <i class="kp-dot" />}
          </span>
          {desc && <span class="kp-desc">{desc}</span>}
        </div>
        <span class="kp-keys">
          {reset}
          {chip}
        </span>
      </div>
      {rec && <Recorder entry={entry} rec={rec} onCommit={props.onCommit} onCancel={props.onCancel} />}
    </div>
  );
}

/** 录键那一行下面：按下的键能不能用、确定、清除、恢复默认、取消（同电脑版 render_recorder）。 */
function Recorder(props: { entry: KeyEntry; rec: { id: string; keys: string | null }; onCommit: (id: string, keys: string) => void; onCancel: () => void }) {
  const { entry, rec } = props;
  let text: string;
  let tone = "";
  let primary: [string, boolean] | null = null;
  if (!rec.keys) text = t("Enter 确定 · Esc 取消 · Backspace 清除");
  else {
    const verdict = check(entry.id, rec.keys);
    if (verdict.ok && verdict.terminal) {
      text = tf("{keys} 为终端常用键（{what}）。改用后也会在终端中触发此操作。", { keys: display(rec.keys), what: t(verdict.terminal) });
      tone = "warn";
      primary = [t("确定"), false];
    } else if (verdict.ok) {
      text = t("Enter 确定 · Esc 取消");
      tone = "ok";
      primary = [t("确定"), false];
    } else if ("taken" in verdict) {
      text = tf("替换后，「{name}」将失去此快捷键。", {
        name: t(verdict.taken.name),
      });
      tone = "warn";
      primary = [t("替换"), true];
    } else if ("fixed" in verdict) {
      text = tf("「{name}」已占用此键，无法替换。", {
        name: t(verdict.fixed.name),
      });
      tone = "bad";
    } else {
      text = t(verdict.why);
      tone = "bad";
    }
  }
  return (
    <div class="kp-rec">
      <span class={`kp-rect ${tone}`}>{text}</span>
      {primary && rec.keys && (
        <button class={`btn sm ${primary[1] ? "warn" : "pri"}`} onClick={() => props.onCommit(entry.id, rec.keys!)}>
          {primary[0]}
        </button>
      )}
      <button class="btn sm" onClick={() => (setKeys(entry, []), props.onCancel())}>
        {t("清除")}
      </button>
      {changed(entry) && (
        <button class="btn sm" onClick={() => (setKeys(entry, entry.defaults), props.onCancel())}>
          {t("恢复默认")}
        </button>
      )}
      <button class="btn sm" onClick={props.onCancel}>
        {t("取消")}
      </button>
    </div>
  );
}
