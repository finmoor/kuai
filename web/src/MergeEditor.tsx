// 合并编辑器下半的结果（CodeMirror 6，同文件页的编辑器，用到时才加载）：可以直接改；没解决的几处标底色。
// 按钮改内容走 `replace`，不算手动编辑；手动编辑一次报一次改了哪几段（旧位置、新长度）。
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { StateEffect, StateField, type Range as CmRange } from "@codemirror/state";
import { Decoration, drawSelection, EditorView, highlightActiveLine, keymap, lineNumbers, type DecorationSet } from "@codemirror/view";
import { useEffect, useRef } from "preact/hooks";

/** 改了的一段：旧内容里的 `from..to` 换成了长 `len` 的新内容。 */
export interface Change {
  from: number;
  to: number;
  len: number;
}

export interface ResultApi {
  value(): string;
  /** 按钮换掉一段（不报给 `onEdit`） */
  replace(from: number, to: number, text: string): void;
  /** 几处冲突标底色 */
  mark(ranges: Mark[]): void;
  /** 滚到这一处并把光标放过去 */
  reveal(at: number): void;
}

/** 一处冲突：没解决的是琥珀色，当前这一处（`now`）深一些；解决了的只标当前这一处。 */
export interface Mark {
  start: number;
  end: number;
  open: boolean;
  now: boolean;
}

const setMarks = StateEffect.define<Mark[]>();
const tint = (one: Mark) => Decoration.mark({ class: one.open ? (one.now ? "mg-open mg-now" : "mg-open") : "mg-now" });
const marks = StateField.define<DecorationSet>({
  create: () => Decoration.none,
  update(value, tr) {
    let next = value.map(tr.changes);
    for (const effect of tr.effects) {
      if (!effect.is(setMarks)) continue;
      const list: CmRange<Decoration>[] = effect.value.filter((one) => one.end > one.start && (one.open || one.now)).map((one) => tint(one).range(one.start, one.end));
      next = Decoration.set(list, true);
    }
    return next;
  },
  provide: (field) => EditorView.decorations.from(field),
});

const look = EditorView.theme({
  "&": { height: "100%", fontSize: "13px", color: "var(--fg)", backgroundColor: "transparent" },
  "&.cm-focused": { outline: "none" },
  ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "20px", overflow: "auto" },
  ".cm-content": { caretColor: "var(--fg)", padding: "6px 0" },
  ".cm-line": { padding: "0 16px 0 10px" },
  ".cm-gutters": { backgroundColor: "var(--code)", color: "var(--dim)", border: "none" },
  ".cm-lineNumbers .cm-gutterElement": { padding: "0 8px 0 12px", minWidth: "40px" },
  ".cm-activeLine": { backgroundColor: "color-mix(in srgb, var(--pri) 8%, transparent)" },
  ".cm-cursor": { borderLeftColor: "var(--fg)", borderLeftWidth: "1.5px" },
  ".cm-selectionBackground, &.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground": { backgroundColor: "var(--mark)" },
  ".mg-now": { backgroundColor: "color-mix(in srgb, var(--pri) 12%, transparent)" },
  ".mg-open": { backgroundColor: "color-mix(in srgb, var(--wdot) 16%, transparent)" },
  ".mg-open.mg-now": { backgroundColor: "color-mix(in srgb, var(--wdot) 28%, transparent)" },
});

export default function MergeResult(props: { value: string; onReady: (api: ResultApi) => void; onEdit: (changes: Change[], value: string) => void }) {
  const box = useRef<HTMLDivElement>(null);
  const edit = useRef(props.onEdit);
  edit.current = props.onEdit;
  useEffect(() => {
    let quiet = false;
    const view = new EditorView({
      parent: box.current!,
      doc: props.value,
      extensions: [
        lineNumbers(),
        history(),
        drawSelection(),
        highlightActiveLine(),
        keymap.of([...defaultKeymap, ...historyKeymap, indentWithTab]),
        marks,
        look,
        EditorView.updateListener.of((update) => {
          if (!update.docChanged || quiet) return;
          const changes: Change[] = [];
          update.changes.iterChanges((fromA, toA, fromB, toB) => changes.push({ from: fromA, to: toA, len: toB - fromB }));
          edit.current(changes, update.state.doc.toString());
        }),
      ],
    });
    props.onReady({
      value: () => view.state.doc.toString(),
      replace: (from, to, text) => {
        quiet = true;
        try {
          view.dispatch({ changes: { from, to, insert: text } });
        } finally {
          quiet = false;
        }
      },
      mark: (ranges) => view.dispatch({ effects: setMarks.of(ranges) }),
      reveal: (at) => view.dispatch({ selection: { anchor: Math.min(at, view.state.doc.length) }, effects: EditorView.scrollIntoView(at, { y: "center" }) }),
    });
    return () => view.destroy();
  }, []);
  return <div class="mg-result" ref={box} />;
}
