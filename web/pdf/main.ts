// 看 PDF 的一页（pdf.js）：连续滚动，可选中文字、查找，右边是大纲和缩略图。网页版放在 iframe 里，Windows 电脑版放在
// 内嵌的网页里，Linux 电脑版在浏览器里打开，是同一页。
//
// 打开它的一方把配色、文字写在网址的 `#` 后面（[`Setup`]）。内容有两种来法：
// - 写了 `url` 的直接去取（电脑版：本机网页服务里的那个文件）
// - 没写的问外面要（网页版，内容在 WebSocket 那头）：这边发 `ready`，外面回 `open` 和大小，之后要哪一段发 `read`，外面回
//   `bytes`、`lost`。文件变了外面再发一次 `open`，停在原处重新读
import { AnnotationMode, getDocument, GlobalWorkerOptions, PDFDataRangeTransport, type PDFDocumentLoadingTask, type PDFDocumentProxy, PasswordResponses } from "pdfjs-dist";
import workerUrl from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import { EventBus, FindState, LinkTarget, PDFFindController, PDFLinkService, PDFViewer } from "pdfjs-dist/web/pdf_viewer.mjs";

/** 外面给的（`fr_core::pdf::setup`）。 */
interface Setup {
  url?: string;
  /** 记位置用的名字：哪个文件 */
  name: string;
  dark: boolean;
  /** 配色、字体：CSS 变量名 → 值 */
  look: Record<string, string>;
  words: Record<string, string>;
}
interface Place {
  page: number;
  top: number;
  scale: string;
  turn: number;
  side: "" | "outline" | "thumbs";
}
type Outline = NonNullable<Awaited<ReturnType<PDFDocumentProxy["getOutline"]>>>;

const setup = JSON.parse(decodeURIComponent(location.hash.slice(1)) || "{}") as Setup;
const words = setup.words ?? {};
const say = (key: string) => words[key] ?? "";
const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
const [box, bar, find, needle, side, state, pageBox] = [$("box"), $("bar"), $("find"), $<HTMLInputElement>("needle"), $("side"), $("state"), $<HTMLInputElement>("page")];
const button = (name: string) => document.querySelector<HTMLButtonElement>(`[data-do="${name}"]`)!;

/** 一段一段地读，一次这么多 */
const CHUNK = 256 * 1024;
const [LEAST, MOST] = [0.25, 6];

// ---------- 样子 ----------

function dress(look: Record<string, string>, dark: boolean): void {
  document.documentElement.style.colorScheme = dark ? "dark" : "light";
  for (const [name, value] of Object.entries(look)) if (name.startsWith("--")) document.documentElement.style.setProperty(name, value);
}

const ICONS: Record<string, string> = {
  prev: '<path d="m18 15-6-6-6 6"/>',
  next: '<path d="m6 9 6 6 6-6"/>',
  shut: '<path d="M18 6 6 18M6 6l12 12"/>',
  less: '<path d="M5 12h14"/>',
  more: '<path d="M12 5v14M5 12h14"/>',
  turn: '<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>',
  find: '<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>',
  side: '<path d="M21 12h-8M21 6H8M21 18h-8M3 6v4c0 1.1.9 2 2 2h3M3 10v6c0 1.1.9 2 2 2h3"/>',
};
ICONS.unside = ICONS.shut;
for (const [name, body] of Object.entries(ICONS)) {
  button(name).innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true">${body}</svg>`;
  button(name).title = say(name === "unside" ? "shut" : name);
}
for (const name of ["fit", "outline", "thumbs"]) button(name).textContent = say(name);
needle.placeholder = say("needle");
pageBox.setAttribute("aria-label", say("page"));
bar.setAttribute("aria-label", "PDF");
dress(setup.look ?? {}, setup.dark ?? true);

// ---------- 阅读 ----------

GlobalWorkerOptions.workerSrc = workerUrl;
const bus = new EventBus();
const links = new PDFLinkService({ eventBus: bus, externalLinkTarget: LinkTarget.BLANK, externalLinkRel: "noopener noreferrer nofollow" });
const finder = new PDFFindController({ eventBus: bus, linkService: links });
/** 它自己要写的几个字（读屏念的）用不上 */
const l10n = {
  getLanguage: () => navigator.language,
  getDirection: () => "ltr",
  get: async (_ids: unknown, _args: unknown, fallback?: string) => fallback ?? "",
  translate: async () => {},
  translateOnce: async () => {},
  destroy: async () => {},
  pause: () => {},
  resume: () => {},
};
const viewer = new PDFViewer({
  container: box as HTMLDivElement,
  viewer: $<HTMLDivElement>("pages"),
  eventBus: bus,
  linkService: links,
  findController: finder,
  // 表单只显示填好的样子，不能填
  annotationMode: AnnotationMode.ENABLE,
  removePageBorders: true,
  l10n: l10n as never,
});
links.setViewer(viewer);

let doc: PDFDocumentProxy | null = null;
let task: PDFDocumentLoadingTask | null = null;
/** 打开以后回到这里 */
const PLACE = `pdf ${setup.name}`;
let place = JSON.parse(sessionStorage.getItem(PLACE) ?? "null") as Place | null;

function keep(): void {
  if (!doc) return;
  place = { page: viewer.currentPageNumber, top: box.scrollTop, scale: viewer.currentScaleValue, turn: viewer.pagesRotation, side: shown };
  sessionStorage.setItem(PLACE, JSON.stringify(place));
}

function note(text: string, more?: HTMLElement): void {
  state.replaceChildren(Object.assign(document.createElement("p"), { textContent: text }), ...(more ? [more] : []));
  state.hidden = false;
}

async function open(from: { url: string } | { range: PDFDataRangeTransport }): Promise<void> {
  void task?.destroy();
  const mine = (task = getDocument({
    ...from,
    rangeChunkSize: CHUNK,
    disableAutoFetch: true,
    disableStream: "range" in from,
    cMapUrl: new URL("./cmaps/", location.href).href,
    standardFontDataUrl: new URL("./fonts/", location.href).href,
    wasmUrl: new URL("./wasm/", location.href).href,
    // 没带字体的（中文文档常见）用这台设备上的
    useSystemFonts: true,
  }));
  mine.onPassword = (answer: (password: string) => void, why: number) => askPassword(answer, why === PasswordResponses.INCORRECT_PASSWORD);
  try {
    const got = await mine.promise;
    if (mine !== task) return;
    doc = got;
  } catch (err) {
    if (mine !== task) return;
    doc = null;
    bar.hidden = true;
    console.warn(err);
    return note(say("failed"));
  }
  viewer.setDocument(doc);
  links.setDocument(doc, null);
  // 查着的重新查
  if (!find.hidden) void viewer.pagesPromise?.then(() => seek(""));
  $("count").textContent = `/ ${doc.numPages}`;
  tell({ pages: doc.numPages });
  await Promise.all([drawOutline(doc), drawThumbs(doc)]);
}

bus.on("pagesinit", () => {
  viewer.pagesRotation = place?.turn ?? 0;
  viewer.currentScaleValue = place?.scale || "auto";
  if (place) {
    viewer.currentPageNumber = Math.min(place.page, viewer.pagesCount);
    box.scrollTop = place.top;
  }
  state.hidden = true;
  bar.hidden = false;
  marks();
  box.focus({ preventScroll: true });
});
bus.on("pagechanging", marks);
bus.on("scalechanging", marks);
let resting = 0;
bus.on("updateviewarea", () => {
  clearTimeout(resting);
  resting = window.setTimeout(keep, 300);
});
addEventListener("pagehide", keep);
new ResizeObserver(() => {
  const now = viewer.currentScaleValue;
  if (doc && (now === "auto" || now === "page-width")) viewer.currentScaleValue = now;
}).observe(box);

/** 页码、放大几倍、大纲里在哪一节。 */
function marks(): void {
  if (document.activeElement !== pageBox) pageBox.value = String(viewer.currentPageNumber);
  $("scale").textContent = `${Math.round(viewer.currentScale * 100)}%`;
  button("fit").classList.toggle("on", viewer.currentScaleValue === "page-width");
  let last: Element | null = null;
  for (const row of $("outline").querySelectorAll<HTMLElement>("button")) if (Number(row.dataset.page) <= viewer.currentPageNumber) last = row;
  for (const row of [last, $("thumbs").children[viewer.currentPageNumber - 1]]) {
    if (!row || row.classList.contains("on")) continue;
    row.parentElement?.querySelector(":scope > .on")?.classList.remove("on");
    row.classList.add("on");
    row.scrollIntoView({ block: "nearest" });
  }
}

function zoom(times: number): void {
  viewer.currentScaleValue = String(Math.min(MOST, Math.max(LEAST, Math.round(viewer.currentScale * times * 100) / 100)));
}

function askPassword(answer: (password: string) => void, wrong: boolean): void {
  const form = document.createElement("form");
  const input = Object.assign(document.createElement("input"), { type: "password", autocomplete: "off", placeholder: say("password") });
  form.append(input, Object.assign(document.createElement("button"), { textContent: say("open") }));
  form.onsubmit = (event) => {
    event.preventDefault();
    state.replaceChildren(Object.assign(document.createElement("b"), { className: "spin" }));
    answer(input.value);
  };
  note(say(wrong ? "wrong" : "locked"), form);
  input.focus();
}

// ---------- 大纲和缩略图 ----------

let shown: Place["side"] = "";

function show(which: Place["side"]): void {
  shown = which;
  side.hidden = !which;
  $("outline").hidden = which !== "outline";
  $("thumbs").hidden = which !== "thumbs";
  button("side").classList.toggle("on", which !== "");
  button("outline").classList.toggle("on", which === "outline");
  button("thumbs").classList.toggle("on", which === "thumbs");
  document.querySelector<HTMLElement>("#side nav:not([hidden]) .on")?.scrollIntoView({ block: "nearest" });
}

async function drawOutline(of: PDFDocumentProxy): Promise<void> {
  const list = await of.getOutline().catch(() => null);
  if (of !== doc) return;
  const nav = $("outline");
  nav.replaceChildren();
  const walk = async (items: Outline, level: number): Promise<void> => {
    for (const item of items) {
      const row = document.createElement("button");
      row.type = "button";
      row.style.paddingLeft = `${8 + Math.min(level, 6) * 14}px`;
      row.append(Object.assign(document.createElement("span"), { textContent: item.title, title: item.title }));
      const page = await pageOf(of, item.dest);
      if (page) {
        row.dataset.page = String(page);
        row.append(Object.assign(document.createElement("em"), { textContent: String(page) }));
      }
      row.onclick = () => (item.dest ? void links.goToDestination(item.dest) : item.url && window.open(item.url, "_blank", "noopener"));
      nav.append(row);
      await walk(item.items as Outline, level + 1);
    }
  };
  await walk(list ?? [], 0);
  if (of !== doc) return;
  if (!list?.length) nav.append(Object.assign(document.createElement("p"), { textContent: say("none") }));
  button("side").title = say("side");
  // 有大纲的打开就看得到；窄的不占地方
  show(place?.side ?? (list?.length && innerWidth > 900 ? "outline" : ""));
  marks();
}

async function pageOf(of: PDFDocumentProxy, dest: unknown): Promise<number> {
  try {
    const at = typeof dest === "string" ? await of.getDestination(dest) : (dest as unknown[] | null);
    const page = at?.[0];
    if (typeof page === "number") return page + 1;
    return page ? (await of.getPageIndex(page as never)) + 1 : 0;
  } catch {
    return 0;
  }
}

/** 缩略图：滚到附近才画。 */
async function drawThumbs(of: PDFDocumentProxy): Promise<void> {
  const nav = $("thumbs");
  nav.replaceChildren();
  const first = (await of.getPage(1)).getViewport({ scale: 1 });
  if (of !== doc) return;
  const near = new IntersectionObserver(
    (seen) => {
      for (const one of seen) {
        if (!one.isIntersecting) continue;
        near.unobserve(one.target);
        void drawThumb(of, one.target as HTMLElement);
      }
    },
    { root: nav, rootMargin: "300px 0px" },
  );
  for (let page = 1; page <= of.numPages; page++) {
    const row = document.createElement("button");
    row.type = "button";
    row.dataset.page = String(page);
    const sheet = document.createElement("canvas");
    sheet.style.aspectRatio = `${first.width} / ${first.height}`;
    row.append(sheet, Object.assign(document.createElement("em"), { textContent: String(page) }));
    row.onclick = () => (viewer.currentPageNumber = page);
    nav.append(row);
    near.observe(row);
  }
}

async function drawThumb(of: PDFDocumentProxy, row: HTMLElement): Promise<void> {
  const page = await of.getPage(Number(row.dataset.page)).catch(() => null);
  const sheet = row.querySelector("canvas");
  if (!page || !sheet || of !== doc) return;
  const whole = page.getViewport({ scale: 1 });
  const view = page.getViewport({ scale: (150 * Math.min(devicePixelRatio, 2)) / whole.width });
  [sheet.width, sheet.height] = [Math.round(view.width), Math.round(view.height)];
  sheet.style.aspectRatio = `${view.width} / ${view.height}`;
  await page.render({ canvas: sheet, viewport: view }).promise.catch(() => {});
}

// ---------- 查找 ----------

function seek(type: "" | "again" | "back"): void {
  bus.dispatch("find", {
    source: window,
    type: type ? "again" : "",
    query: needle.value,
    caseSensitive: false,
    entireWord: false,
    highlightAll: true,
    findPrevious: type === "back",
    matchDiacritics: false,
  });
}

function finding(on: boolean): void {
  find.hidden = !on;
  button("find").classList.toggle("on", on);
  if (on) {
    needle.focus();
    needle.select();
    if (needle.value) seek("");
  } else {
    bus.dispatch("findbarclose", { source: window });
    box.focus({ preventScroll: true });
  }
}

function hits(count: { current: number; total: number } | undefined, none = false): void {
  $("hits").textContent = none ? say("nothing") : count?.total ? `${count.current} / ${count.total}` : "";
}
bus.on("updatefindmatchescount", (event: { matchesCount: { current: number; total: number } }) => hits(event.matchesCount));
bus.on("updatefindcontrolstate", (event: { state: number; matchesCount: { current: number; total: number } }) => hits(event.matchesCount, event.state === FindState.NOT_FOUND && needle.value !== ""));
needle.oninput = () => seek("");
find.onsubmit = (event) => {
  event.preventDefault();
  seek("again");
};

// ---------- 按钮和键盘 ----------

const acts: Record<string, () => unknown> = {
  prev: () => seek("back"),
  shut: () => finding(false),
  less: () => zoom(1 / 1.2),
  more: () => zoom(1.2),
  fit: () => (viewer.currentScaleValue = "page-width"),
  turn: () => (viewer.pagesRotation = (viewer.pagesRotation + 90) % 360),
  find: () => finding(find.hidden === true),
  side: () => show(shown ? "" : "outline"),
  unside: () => show(""),
  outline: () => show("outline"),
  thumbs: () => show("thumbs"),
};
document.addEventListener("click", (event) => {
  const act = (event.target as Element).closest<HTMLElement>("[data-do]")?.dataset.do;
  if (!act || !acts[act]) return;
  acts[act]();
  marks();
  keep();
});
pageBox.onfocus = () => pageBox.select();
pageBox.onchange = () => {
  const page = Number(pageBox.value);
  if (page >= 1 && page <= viewer.pagesCount) viewer.currentPageNumber = Math.floor(page);
  box.focus({ preventScroll: true });
  marks();
};
addEventListener("keydown", (event) => {
  const held = event.ctrlKey || event.metaKey;
  const typing = event.target instanceof HTMLInputElement;
  const act = held
    ? { f: () => finding(true), "=": acts.more, "+": acts.more, "-": acts.less, "0": () => (viewer.currentScaleValue = "auto") }[event.key.toLowerCase()]
    : event.key === "Escape" && !find.hidden
      ? acts.shut
      : event.key === "Enter" && event.shiftKey && event.target === needle
        ? acts.prev
        : typing
          ? undefined
          : { Home: () => (viewer.currentPageNumber = 1), End: () => (viewer.currentPageNumber = viewer.pagesCount) }[event.key];
  if (!act) return;
  event.preventDefault();
  act();
  marks();
});
box.addEventListener(
  "wheel",
  (event) => {
    if (!event.ctrlKey && !event.metaKey) return;
    event.preventDefault();
    zoom(event.deltaY < 0 ? 1.1 : 1 / 1.1);
    marks();
  },
  { passive: false },
);

// ---------- 内容从哪来 ----------

function tell(said: object): void {
  if (parent !== window) parent.postMessage({ from: "pdf", ...said }, location.origin);
}

/** 要一段内容，外面用 `postMessage` 给。 */
class Outside extends PDFDataRangeTransport {
  constructor(
    size: number,
    readonly turn: number,
  ) {
    super(size, null);
  }
  override requestDataRange(from: number, to: number): void {
    tell({ ask: "read", turn: this.turn, begin: from, end: to });
  }
}

let outside: Outside | null = null;
if (setup.url) {
  void open({ url: setup.url });
} else {
  addEventListener("message", (event) => {
    if (event.source !== parent || event.origin !== location.origin) return;
    const said = event.data as { do?: string; size: number; turn: number; begin: number; bytes: ArrayBuffer; look: Record<string, string>; dark: boolean };
    if (said.do === "open") {
      keep();
      outside = new Outside(said.size, said.turn);
      void open({ range: outside });
    }
    if (said.do === "bytes" && said.turn === outside?.turn) outside.onDataRange(said.begin, new Uint8Array(said.bytes));
    if (said.do === "lost" && said.turn === outside?.turn && !doc) note(say("failed"));
    if (said.do === "find") finding(true);
    if (said.do === "look") dress(said.look, said.dark);
  });
  tell({ ask: "ready" });
}
