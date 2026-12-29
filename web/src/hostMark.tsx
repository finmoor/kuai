// 远程页的主机前面的标志（同电脑版 `ui::host_mark`）：知道是什么系统的是圆角的底加系统标志，不知道的是灰底加连接方式的图标。
import { os_marks } from "./core/fr_web";
import { PluginMark } from "./pluginMark";
import { WayIcon } from "./ServerList";
import type { HostLook, HostWay } from "./sshState";

/** 一个系统标志（核心的 `os::Mark`）。 */
interface OsMark {
  id: string;
  name: string;
  back: number;
  tint: number;
  svg: string;
}

let marks: Map<string, OsMark> | null = null;

function osMark(id: string): OsMark | undefined {
  marks ??= new Map((JSON.parse(os_marks()) as OsMark[]).map((mark) => [mark.id, mark]));
  return marks.get(id);
}

const hex = (color: number) => `#${color.toString(16).padStart(6, "0")}`;

/** 系统标志；没有这个的不画。 */
export function OsBadge(props: { id: string }) {
  const mark = osMark(props.id);
  if (!mark) return null;
  return (
    <span class="osm" style={{ background: hex(mark.back), color: hex(mark.tint) }}>
      <PluginMark svg={mark.svg} />
    </span>
  );
}

export function HostMark(props: { look: HostLook; way: HostWay }) {
  if (osMark(props.look.mark)) return <OsBadge id={props.look.mark} />;
  return (
    <span class="osm no">
      <WayIcon way={props.way} />
    </span>
  );
}

/** 用什么连的小牌。方块里已经是连接方式的图标时只写字。 */
export function WayTag(props: { look: HostLook; way: HostWay }) {
  return (
    <span class="wayt">
      {props.look.mark && <WayIcon way={props.way} />}
      {props.look.way}
    </span>
  );
}
