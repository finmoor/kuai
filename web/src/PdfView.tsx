// 看 PDF：里面是单独打包的一页（web/pdf，pdf.js），放在 iframe 里。文件在 WebSocket 那头，页面要哪一段这边就读哪一段
// 给它，上百 MB 的不用整个读完。约定见 web/pdf/main.ts 开头。
import { useEffect, useMemo, useRef } from "preact/hooks";
import { connection } from "./state";
import { light } from "./theme";
import { pdf_words } from "./core/fr_web";
import { bump, ftick, type Doc, type FsStat } from "./filesState";
import { lang } from "./i18n";
import { forwardKeys } from "./PreviewView";

/** 页面用的配色：和这边的同名变量一样 */
const LOOK = ["--bg", "--fg", "--mute", "--dim", "--field", "--pop", "--code", "--pri", "--act", "--sel", "--line", "--hov", "--cur", "--edge", "--k", "--ui"];

function look(): Record<string, string> {
  const style = getComputedStyle(document.documentElement);
  return Object.fromEntries(LOOK.map((name) => [name, style.getPropertyValue(name).trim()]).filter(([, value]) => value));
}

export default function PdfView(props: { doc: Doc }) {
  void ftick.value;
  const { doc } = props;
  const frame = useRef<HTMLIFrameElement>(null);
  const ready = useRef(false);
  const words = lang.value;
  const isDark = !light.value;
  // 换了语言才重开；深浅色、字号换了说一声就行
  const src = useMemo(() => {
    const setup = { name: `${doc.repo}/${doc.path}`, dark: !light.peek(), look: look(), words: JSON.parse(pdf_words()) as object };
    return `/pdf/index.html#${encodeURIComponent(JSON.stringify(setup))}`;
  }, [doc.repo, doc.path, words]);
  const tell = (said: object, moved: Transferable[] = []) => frame.current?.contentWindow?.postMessage(said, location.origin, moved);
  const open = () => ready.current && tell({ do: "open", size: doc.stat?.size ?? 0, turn: doc.version });

  useEffect(() => {
    ready.current = false;
    const read = async (turn: number, begin: number, end: number) => {
      const stat = doc.stat;
      try {
        const live = connection();
        if (!live) throw new Error("offline");
        const bytes = new Uint8Array(end - begin);
        for (let done = 0; done < bytes.length; ) {
          const { result, payload } = await live.fetch<FsStat>("fs.read", { repo: doc.repo, path: doc.path, offset: begin + done, len: bytes.length - done });
          // 读着读着文件换了：这一段和前面的对不上，等着重新打开
          if (result.mtime !== stat?.mtime || result.size !== stat?.size || !payload.length) throw new Error("changed");
          bytes.set(payload, done);
          done += payload.length;
        }
        tell({ do: "bytes", turn, begin, bytes }, [bytes.buffer]);
      } catch {
        tell({ do: "lost", turn });
      }
    };
    const heard = (event: MessageEvent) => {
      const said = event.data as { from?: string; ask?: string; turn: number; begin: number; end: number; pages?: number } | null;
      if (event.source !== frame.current?.contentWindow || said?.from !== "pdf") return;
      if (said.ask === "ready") {
        ready.current = true;
        open();
      } else if (said.ask === "read") void read(said.turn, said.begin, said.end);
      else if (said.pages !== undefined) {
        doc.pages = said.pages;
        bump();
      }
    };
    window.addEventListener("message", heard);
    return () => window.removeEventListener("message", heard);
  }, [doc, src]);
  // 磁盘上的变了：重新读
  useEffect(() => void open(), [doc.version]);
  useEffect(() => tell({ do: "look", look: look(), dark: isDark }), [isDark]);
  return (
    <iframe
      key={src}
      ref={frame}
      class="pdfv"
      src={src}
      aria-label={doc.path}
      // 页面自己不认的快捷键（切换标签……）交给这边
      onLoad={(event) => forwardKeys(event.currentTarget.contentWindow)}
    />
  );
}
