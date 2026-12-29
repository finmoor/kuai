// 文件页的编辑器：CodeMirror 6。用到时才加载（见 FilesPage 的 import()）。每个打开着的文件留着自己的
// 编辑状态（内容、光标、撤销记录），切换标签时换上去。
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { bracketMatching, HighlightStyle, indentOnInput, indentUnit, LanguageDescription, syntaxHighlighting } from "@codemirror/language";
import { languages } from "@codemirror/language-data";
import { highlightSelectionMatches, openSearchPanel, search, searchKeymap } from "@codemirror/search";
import { Compartment, EditorState, Text, type Extension } from "@codemirror/state";
import { drawSelection, EditorView, highlightActiveLine, highlightActiveLineGutter, highlightSpecialChars, keymap, lineNumbers } from "@codemirror/view";
import { tags } from "@lezer/highlight";
import { useEffect, useRef } from "preact/hooks";
import { bump, edited, ftick, moved, named, save, split, type Doc } from "./filesState";
import { lang, t } from "./i18n";

const colors = HighlightStyle.define([
  { tag: [tags.keyword, tags.modifier, tags.operatorKeyword, tags.typeName, tags.className, tags.namespace, tags.bool, tags.null, tags.atom, tags.self, tags.meta, tags.processingInstruction], color: "var(--trk)" },
  { tag: [tags.string, tags.regexp, tags.character, tags.special(tags.string), tags.inserted], color: "var(--str)" },
  { tag: [tags.comment, tags.quote], color: "var(--cmt)" },
  { tag: tags.heading, fontWeight: "600" },
  { tag: tags.strong, fontWeight: "600" },
  { tag: tags.emphasis, fontStyle: "italic" },
  { tag: tags.strikethrough, textDecoration: "line-through" },
  { tag: [tags.link, tags.url], color: "var(--act)" },
  { tag: tags.deleted, color: "var(--gd)" },
  { tag: tags.invalid, color: "var(--bad)" },
]);

const look = EditorView.theme({
  "&": { height: "100%", fontSize: "13px", color: "var(--fg)", backgroundColor: "transparent" },
  "&.cm-focused": { outline: "none" },
  ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "21px", overflow: "auto" },
  // 光标正文色、选中主色 40%、活动行号次要色（同电脑版配色的 caret、selection、editor_active_line_number）
  ".cm-content": { caretColor: "var(--fg)", padding: "10px 0" },
  ".cm-line": { padding: "0 16px 0 12px" },
  ".cm-gutters": { backgroundColor: "var(--bg)", color: "var(--dim)", border: "none" },
  ".cm-lineNumbers .cm-gutterElement": { padding: "0 10px 0 14px", minWidth: "46px" },
  ".cm-activeLine": { backgroundColor: "color-mix(in srgb, var(--pri) 8%, transparent)" },
  ".cm-activeLineGutter": { backgroundColor: "color-mix(in srgb, var(--pri) 8%, transparent)", color: "var(--mute)" },
  ".cm-cursor, .cm-dropCursor": { borderLeftColor: "var(--fg)", borderLeftWidth: "1.5px" },
  ".cm-selectionBackground, &.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground": { backgroundColor: "var(--mark)" },
  ".cm-selectionMatch": { backgroundColor: "var(--cur)" },
  ".cm-searchMatch": { backgroundColor: "color-mix(in srgb, var(--wdot) 26%, transparent)", borderRadius: "2px" },
  ".cm-searchMatch.cm-searchMatch-selected": { backgroundColor: "color-mix(in srgb, var(--wdot) 50%, transparent)" },
  "&.cm-focused .cm-matchingBracket": { backgroundColor: "var(--cur)", outline: "1px solid var(--line)" },
  ".cm-specialChar": { color: "var(--bad)" },
  ".cm-panels": { backgroundColor: "var(--bg)", color: "var(--fg)" },
  ".cm-panels.cm-panels-top": { border: "none" },
  // 查找一行，替换一行（中间的 br 是它自己的）
  ".cm-panel.cm-search": { padding: "3px 40px 5px 20px", fontFamily: "var(--ui, inherit)", fontSize: "13px" },
  ".cm-panel.cm-search label": { display: "inline-flex", alignItems: "center", gap: "4px", margin: "3px 8px 3px 0", fontSize: "12.5px", color: "var(--mute)", verticalAlign: "middle" },
  ".cm-panel.cm-search .cm-textfield": { height: "28px", padding: "0 9px", margin: "3px 6px 3px 0", fontSize: "13px", color: "var(--fg)", backgroundColor: "var(--hov)", border: "none", borderRadius: "8px", outline: "none", width: "240px", maxWidth: "100%", verticalAlign: "middle" },
  ".cm-panel.cm-search .cm-textfield:focus": { backgroundColor: "var(--cur)" },
  ".cm-panel.cm-search .cm-button": { height: "26px", padding: "0 9px", margin: "3px 6px 3px 0", verticalAlign: "middle", fontSize: "12.5px", color: "var(--fg)", backgroundImage: "none", backgroundColor: "var(--cur)", border: "none", borderRadius: "8px" },
  ".cm-panel.cm-search .cm-button:hover": { backgroundColor: "var(--press)" },
  ".cm-panel.cm-search [name=close]": { position: "absolute", top: "8px", right: "8px", width: "26px", height: "26px", fontSize: "18px", color: "var(--mute)", backgroundColor: "transparent", border: "none", borderRadius: "7px" },
});

/** 查找栏里的字。 */
function phrases(): Record<string, string> {
  void lang.value;
  return {
    Find: t("查找"),
    Replace: t("替换"),
    next: t("下一处"),
    previous: t("上一处"),
    all: t("全选"),
    "match case": t("区分大小写"),
    regexp: t("正则表达式"),
    "by word": t("全词匹配"),
    replace: t("替换"),
    "replace all": t("全部替换"),
    close: t("关闭"),
  };
}

const wrapping = new Compartment();
const locked = new Compartment();
const language = new Compartment();
const wording = new Compartment();

interface Kept {
  state: EditorState;
  /** 存好了的文字：和它一样就不算改过 */
  saved: Text;
  version: number;
}

const kept = new WeakMap<Doc, Kept>();
/** 编辑器现在显示的是哪个文件 */
let shown: Doc | null = null;

function lines(text: string): Text {
  return Text.of(text.split("\n"));
}

/** 缩进用制表符还是空格、几个：看文件开头 400 行（同电脑版 `files::indent_of`）。 */
function indentOf(text: string): { unit: string; size: number } {
  let [tabs, twos, fours] = [0, 0, 0];
  for (const line of text.split("\n", 400)) {
    const spaces = /^ */.exec(line)![0].length;
    if (line.startsWith("\t")) tabs += 1;
    else if (spaces === 2) twos += 1;
    else if (spaces === 4) fours += 1;
  }
  const size = twos > 0 && twos * 2 >= fours ? 2 : 4;
  return { unit: tabs > twos + fours ? "\t" : " ".repeat(size), size };
}

/** 记下最上面看得见的是第几行。不是 Markdown 的没有大纲，不用记。 */
function above(doc: Doc, made: EditorView): void {
  if (!doc.markdown || shown !== doc) return;
  const block = made.lineBlockAtHeight(made.scrollDOM.scrollTop - made.documentPadding.top + 4);
  const top = made.state.doc.lineAt(block.from).number;
  if (doc.top === top) return;
  doc.top = top;
  bump();
}

function build(doc: Doc, selection?: number): EditorState {
  const indent = indentOf(doc.text);
  const base: Extension[] = [
    lineNumbers(),
    highlightActiveLineGutter(),
    highlightSpecialChars(),
    history(),
    drawSelection(),
    EditorState.allowMultipleSelections.of(true),
    indentOnInput(),
    bracketMatching(),
    highlightActiveLine(),
    highlightSelectionMatches(),
    search({ top: true }),
    syntaxHighlighting(colors),
    look,
    EditorState.tabSize.of(indent.size),
    indentUnit.of(indent.unit),
    EditorView.contentAttributes.of({ spellcheck: "false", autocapitalize: "off", autocorrect: "off" }),
    keymap.of([
      {
        key: "Mod-s",
        preventDefault: true,
        run: () => {
          if (shown) void save(shown);
          return true;
        },
      },
      ...searchKeymap,
      ...defaultKeymap,
      ...historyKeymap,
      indentWithTab,
    ]),
    wrapping.of(doc.wrap ? EditorView.lineWrapping : []),
    locked.of(EditorState.readOnly.of(!!doc.readonly)),
    language.of([]),
    wording.of(EditorState.phrases.of(phrases())),
    EditorView.domEventHandlers({ scroll: (_, made) => above(doc, made) }),
    EditorView.updateListener.of((update) => {
      const mine = kept.get(doc);
      if (!mine || shown !== doc) return;
      if (update.geometryChanged) above(doc, update.view);
      mine.state = update.state;
      if (update.docChanged) edited(doc, !update.state.doc.eq(mine.saved));
      if (update.docChanged || update.selectionSet) {
        const head = update.state.selection.main.head;
        const line = update.state.doc.lineAt(head);
        moved(doc, line.number, head - line.from + 1);
      }
    }),
  ];
  const text = lines(doc.text);
  const at = Math.min(selection ?? 0, text.length);
  return EditorState.create({ doc: text, extensions: base, selection: { anchor: at } });
}

/** 这个文件的编辑状态：没有就建；磁盘上的重新读进来了（`version` 变了）就照新的建，光标留在原处。 */
function stateOf(doc: Doc): EditorState {
  const mine = kept.get(doc);
  if (mine && mine.version === doc.version) return mine.state;
  const state = build(doc, mine?.state.selection.main.head);
  kept.set(doc, { state, saved: state.doc, version: doc.version });
  doc.read = () => kept.get(doc)?.state.doc.toString() ?? doc.text;
  doc.saved = (text) => {
    const now = kept.get(doc);
    if (now) now.saved = lines(text);
  };
  return state;
}

async function loadLanguage(view: EditorView, doc: Doc): Promise<void> {
  const found = LanguageDescription.matchFilename(languages, split(doc.path)[1]);
  named(doc, found?.name ?? t("纯文本"));
  if (!found) return;
  try {
    const support = await found.load();
    if (shown === doc) view.dispatch({ effects: language.reconfigure(support) });
  } catch (err) {
    console.warn("language", err);
  }
}

/** 编辑器挂上后要做的（还没挂上时要的查找、焦点） */
let pending: ((view: EditorView) => void) | null = null;

function withView(run: (view: EditorView) => void): void {
  if (current && shown) run(current);
  else pending = run;
}

/** 打开查找栏。 */
export function find(): void {
  withView((view) => openSearchPanel(view));
}

/** 焦点给编辑器。 */
export function focus(): void {
  withView((view) => view.focus());
}

let current: EditorView | null = null;

export default function Editor(props: { doc: Doc }) {
  // 文件对象是原地改的（重新读进来时 `version` 变）：订阅 ftick 才看得到
  void ftick.value;
  const { doc } = props;
  const box = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  useEffect(() => {
    const made = new EditorView({ parent: box.current! });
    view.current = made;
    current = made;
    return () => {
      made.destroy();
      view.current = null;
      if (current === made) current = null;
      shown = null;
    };
  }, []);
  // 换文件、磁盘上的重新读进来：换上它的状态，设置照现在的。重读的留住滚动的位置
  const isWrap = doc.wrap;
  const words = lang.value;
  const last = useRef<Doc | null>(null);
  useEffect(() => {
    const made = view.current;
    if (!made) return;
    const top = last.current === doc ? made.scrollDOM.scrollTop : null;
    last.current = doc;
    shown = null;
    const state = stateOf(doc);
    made.setState(state);
    shown = doc;
    if (top !== null) made.scrollDOM.scrollTop = top;
    made.dispatch({
      effects: [
        wrapping.reconfigure(isWrap ? EditorView.lineWrapping : []),
        locked.reconfigure(EditorState.readOnly.of(!!doc.readonly)),
        wording.reconfigure(EditorState.phrases.of(phrases())),
      ],
    });
    void loadLanguage(made, doc);
    const head = made.state.selection.main.head;
    const line = made.state.doc.lineAt(head);
    moved(doc, line.number, head - line.from + 1);
    if (pending) {
      const run = pending;
      pending = null;
      run(made);
    }
  }, [doc, doc.version, doc.readonly, words]);
  // 自动换行：只改这一项，不重设状态
  useEffect(() => {
    view.current?.dispatch({ effects: wrapping.reconfigure(isWrap ? EditorView.lineWrapping : []) });
  }, [isWrap]);
  // 别的页要跳到的行列（对话里带行号的路径）。排在上面那个之后（换好了状态再跳）；不重设状态（重设会
  // 回到顶上）。刚建的编辑器还没量过尺寸：下一帧再跳
  const goto = doc.goto;
  useEffect(() => {
    const made = view.current;
    if (!goto || !made) return;
    doc.goto = undefined;
    requestAnimationFrame(() => {
      if (shown !== doc || view.current !== made) return;
      const text = made.state.doc;
      const line = text.line(Math.max(1, Math.min(goto.line, text.lines)));
      const at = line.from + Math.max(0, Math.min(goto.col - 1, line.length));
      made.dispatch({ selection: { anchor: at }, effects: EditorView.scrollIntoView(at, { y: goto.top ? "start" : "center" }) });
      made.focus();
    });
  }, [doc, goto]);
  return <div class="cmbox" ref={box} />;
}
