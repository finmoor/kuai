// Git、文件各页共用的几样（同电脑版 fr-ui/src/lay.rs、history/view.rs 的 pane_bar）：尺寸都在 lay.css。
import type { ComponentChildren, Ref } from "preact";
import { Icon } from "./icons";
import { t } from "./i18n";

/** 列表、一块面里没有东西可列时居中写的一句话。 */
export function Note(props: { text: string; bad?: boolean; children?: ComponentChildren }) {
  return (
    <div class={`ly-note ${props.bad ? "bad" : ""}`}>
      <span>{props.text}</span>
      {props.children}
    </div>
  );
}

/** 过滤框；`search` 是搜索框（放大镜）。 */
export function FilterField(props: {
  value: string;
  placeholder: string;
  onInput: (text: string) => void;
  search?: boolean;
  class?: string;
  box?: Ref<HTMLInputElement>;
  onKeyDown?: (event: KeyboardEvent) => void;
}) {
  return (
    <label class={`gfilter ${props.class ?? ""}`}>
      <Icon name={props.search ? "search" : "listFilter"} />
      <input
        ref={props.box}
        type="text"
        placeholder={props.placeholder}
        value={props.value}
        spellcheck={false}
        onInput={(event) => props.onInput(event.currentTarget.value)}
        onKeyDown={props.onKeyDown}
      />
      {props.value && (
        <button class="gclear" title={t("清除")} onClick={() => props.onInput("")}>
          <Icon name="x" />
        </button>
      )}
    </label>
  );
}
