import { Icon } from "./icons";

/** 插件自己的图标（页面、面板的标签，命令的菜单项）：单色的，照字的颜色上色；没给的画通用的。 */
export function PluginMark(props: { svg: string }) {
  if (!props.svg) return <Icon name="pkg" />;
  const image = `url("data:image/svg+xml,${encodeURIComponent(props.svg)}")`;
  return <i class="pmark" aria-hidden="true" style={{ maskImage: image, WebkitMaskImage: image }} />;
}
