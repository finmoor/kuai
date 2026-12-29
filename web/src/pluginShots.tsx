// 插件的配图（主机从插件源里取，`plugin.store.shot`）：插件库的封面，介绍里的几张和看大图。没有的、取不到的画插件的图标。
import { useEffect, useRef, useState } from "preact/hooks";
import { Gallery } from "./attach";
import { t } from "./i18n";
import { ViewIcon } from "./PluginBlocks";
import { connection, generation } from "./state";

/** 一张图（同公用层 `StoreShot`）。`id` 一样就是同一张。 */
export interface StoreShot {
  source: string;
  id: string;
  text: string;
  /** 索引没写的是 0 */
  width: number;
  height: number;
}

/** 取来的，页面开着就一直留着；没取成的不留，下次再取 */
const kept = new Map<string, Promise<Blob>>();

function take(shot: StoreShot): Promise<Blob> {
  const had = kept.get(shot.id);
  if (had) return had;
  const got = (async () => {
    const conn = connection();
    if (!conn) throw new Error(t("主机未连接"));
    const { result, payload } = await conn.fetch<{ mime: string }>("plugin.store.shot", { source: shot.source, id: shot.id });
    return new Blob([payload as BlobPart], { type: result.mime });
  })();
  kept.set(shot.id, got);
  got.catch(() => kept.delete(shot.id));
  return got;
}

/** 占着图的地方：滚到附近才取。`icon` 是还没有图时画的。 */
export function Cover(props: { shot: StoreShot | null; icon: string; class?: string }) {
  const { shot } = props;
  const box = useRef<HTMLSpanElement>(null);
  const [near, setNear] = useState(false);
  const [url, setUrl] = useState("");
  useEffect(() => {
    if (near || !shot) return;
    const watch = new IntersectionObserver((seen) => seen.some((one) => one.isIntersecting) && setNear(true), {
      root: box.current!.closest(".pf-scroll"),
      rootMargin: "400px 0px",
    });
    watch.observe(box.current!);
    return () => watch.disconnect();
  }, [near, shot?.id]);
  useEffect(() => {
    if (!near || !shot) return;
    let made = "";
    let gone = false;
    take(shot).then(
      (blob) => {
        if (!gone) setUrl((made = URL.createObjectURL(blob)));
      },
      () => {},
    );
    return () => {
      gone = true;
      if (made) URL.revokeObjectURL(made);
      setUrl("");
    };
    // 重连以后没取到的再取
  }, [near, shot?.id, generation.value]);
  return (
    <span class={`pls-cover ${props.class ?? ""}`} ref={box}>
      {url ? <img src={url} alt="" onError={() => setUrl("")} /> : <ViewIcon name={props.icon} />}
    </span>
  );
}

/** 介绍里的几张：点了看大图。 */
export function Shots(props: { shots: StoreShot[]; icon: string }) {
  const { shots } = props;
  const [at, setAt] = useState(-1);
  if (shots.length === 0) return null;
  const load = async (id: string) => URL.createObjectURL(await take(shots.find((one) => one.id === id)!));
  return (
    <div class={`pls-shots ${shots.length === 1 ? "one" : ""}`}>
      {shots.map((shot, index) => (
        <figure key={shot.id}>
          <button title={t("放大|图片")} aria-label={shot.text || t("放大|图片")} onClick={() => setAt(index)}>
            <Cover shot={shot} icon={props.icon} class="whole" />
          </button>
          {shot.text && <figcaption>{shot.text}</figcaption>}
        </figure>
      ))}
      {at >= 0 && <Gallery load={load} images={shots.map((one) => ({ id: one.id, name: one.text }))} at={at} onClose={() => setAt(-1)} />}
    </div>
  );
}
