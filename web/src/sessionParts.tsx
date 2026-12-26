// 新建会话页里共用的单选行（同电脑版 session_parts.rs 的 `choice`）。
import { PickMark } from "./pick";

/** 单选的一行：圆圈、名字，下面一行小字。 */
export function Choice(props: { name: string; small?: string; title?: string; on: boolean; disabled?: boolean; onClick: () => void }) {
  return (
    <button class={`ns-choice ${props.on ? "on" : ""}`} role="radio" aria-checked={props.on} disabled={props.disabled} title={props.title} onClick={() => !props.on && props.onClick()}>
      <PickMark on={props.on} />
      <span>
        <span>{props.name}</span>
        {props.small && <small>{props.small}</small>}
      </span>
    </button>
  );
}
