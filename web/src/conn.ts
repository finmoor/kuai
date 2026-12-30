// 到 kuaid 的一条连接：WebSocket 上跑和别的客户端一样的消息（一行 JSON 头，后面跟 `bytes` 个原始字节）。
// 一条流上并发请求、订阅和终端数据，按请求编号分开。WebSocket 的消息不要求和协议的消息对齐：
// 收到的当字节流接起来再切。

/** 接口报的错。程序只认 `code`，`message` 是照握手时的语言写的。 */
export class ApiError extends Error {
  readonly code: string;
  readonly details?: unknown;

  constructor(code: string, message: string, details?: unknown) {
    super(message);
    this.code = code;
    this.details = details;
  }
}

/** 连接断了，请求没有结果。 */
export class Disconnected extends Error {
  constructor() {
    super("disconnected");
  }
}

/** 一条消息的头。 */
export interface Head {
  id: number;
  chunk?: boolean;
  err?: boolean;
  result?: unknown;
  error?: { code: string; message: string; details?: unknown };
  ask?: Ask;
  bytes?: number;
}

/** 插件做到一半要人填的几样（同核心 `AskForm`）。 */
export interface AskForm {
  plugin: string;
  title: string;
  /** 说明，纯文字，可以有几行 */
  text?: string;
  /** 清单里那样的字段；没有就是只要人确认 */
  fields?: (Record<string, unknown> & { id: string })[];
  /** 先填上的 */
  values?: Record<string, string | number | boolean>;
  /** 上次填的哪几格不对：字段的编号 → 原因 */
  errors?: Record<string, string>;
  /** 按钮上的字；没有的是「确定」 */
  confirm?: string;
}

/** kuaid 问这一端要密码、要确认主机密钥。 */
export interface Ask {
  id: number;
  request: number;
  kind: "password" | "passphrase" | "host_key" | "text" | "form";
  prompt: string;
  /** 主机密钥是哪台的；问密码、口令的是 `~/.ssh/config` 里的跳板机时是它的地址 */
  host?: string;
  key_type?: string;
  fingerprint?: string;
  server?: string;
  retry?: boolean;
  /** `kind` 是 `form` 的 */
  form?: AskForm;
}

type Chunk = (head: Head, payload: Uint8Array) => void;

interface Pending {
  resolve: (value: { head: Head; payload: Uint8Array }) => void;
  reject: (reason: Error) => void;
  chunk?: Chunk;
}

/** 一个流式请求：一块块来，`done` 是最后一条。 */
export interface Stream {
  id: number;
  done: Promise<{ head: Head; payload: Uint8Array }>;
  /** 叫 kuaid 停下，`done` 照常等最后一条。 */
  cancel(): void;
  /** 不看了：叫 kuaid 停下，之后来的都不要，`done` 不再了结。订阅（`events.subscribe`、`chat.watch`）、接着的
   *  终端停下时 kuaid 不回最后一条，用这个：等着的话，收它的函数连同带着的整个终端、对话一直留到断开。 */
  leave(): void;
}

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/** 握过手的连接：换界面语言时逐个告诉 kuaid（见 [relang]）。 */
const greeted = new Set<Conn>();

/** 换了界面语言：开着的连接都告诉 kuaid，它之后写的话（出错、提示）照新的语言。 */
export function relang(lang: string): void {
  for (const conn of greeted) conn.call("lang.set", { lang }).catch(() => {});
}

export class Conn {
  private next = 1;
  private pending = new Map<number, Pending>();
  private buffer = new Uint8Array(0);
  private closed = false;
  /** kuaid 发问时叫它（没设的当作取消）。 */
  onAsk: ((ask: Ask) => void) | null = null;
  /** 请求 `request` 有了结果，它问的不用答了；null 是断开了，全都不用。 */
  onEnd: ((request: number | null) => void) | null = null;
  /** 经这台连的另一台主机断了：kuaid 先说原因（一条 `id` 为 0 的错误），再关连接。 */
  onDown: ((message: string) => void) | null = null;
  /** 断开时叫一次。`code` 是 WebSocket 的关闭码。 */
  onClose: ((code: number) => void) | null = null;

  private ws: WebSocket;

  private constructor(ws: WebSocket) {
    this.ws = ws;
    ws.binaryType = "arraybuffer";
    ws.onmessage = (event) => this.feed(new Uint8Array(event.data as ArrayBuffer));
    ws.onclose = (event) => this.shut(event.code);
  }

  /** 连上。握手没成（没登录、网关关了）是 reject。 */
  static open(url: string): Promise<Conn> {
    return new Promise((resolve, reject) => {
      const ws = new WebSocket(url);
      const conn = new Conn(ws);
      ws.onopen = () => resolve(conn);
      ws.onerror = () => reject(new Disconnected());
    });
  }

  get open(): boolean {
    return !this.closed;
  }

  close(): void {
    this.ws.close();
  }

  private shut(code: number): void {
    if (this.closed) return;
    this.closed = true;
    greeted.delete(this);
    for (const waiting of this.pending.values()) waiting.reject(new Disconnected());
    this.pending.clear();
    this.onEnd?.(null);
    this.onClose?.(code);
  }

  private write(head: object, payload?: Uint8Array): void {
    if (this.closed) throw new Disconnected();
    const line = encoder.encode(JSON.stringify(head) + "\n");
    if (!payload || payload.length === 0) {
      this.ws.send(line);
      return;
    }
    const frame = new Uint8Array(line.length + payload.length);
    frame.set(line);
    frame.set(payload, line.length);
    this.ws.send(frame);
  }

  private feed(data: Uint8Array): void {
    let buffer = data;
    if (this.buffer.length > 0) {
      buffer = new Uint8Array(this.buffer.length + data.length);
      buffer.set(this.buffer);
      buffer.set(data, this.buffer.length);
    }
    let at = 0;
    for (;;) {
      const end = buffer.indexOf(10, at);
      if (end < 0) break;
      let head: Head;
      try {
        head = JSON.parse(decoder.decode(buffer.subarray(at, end))) as Head;
      } catch {
        // 读不懂的一行：后面没法对齐，断开重连
        this.ws.close();
        return;
      }
      const size = head.bytes ?? 0;
      if (buffer.length < end + 1 + size) break;
      const payload = buffer.slice(end + 1, end + 1 + size);
      at = end + 1 + size;
      this.dispatch(head, payload);
    }
    this.buffer = at === buffer.length ? new Uint8Array(0) : buffer.slice(at);
  }

  private dispatch(head: Head, payload: Uint8Array): void {
    if (head.ask) {
      if (this.onAsk) this.onAsk(head.ask);
      else this.answer(head.ask.id, null);
      return;
    }
    if (head.id === 0 && head.error) {
      this.onDown?.(head.error.message);
      return;
    }
    const waiting = this.pending.get(head.id);
    if (!waiting) return;
    if (head.chunk) {
      waiting.chunk?.(head, payload);
      return;
    }
    this.pending.delete(head.id);
    this.onEnd?.(head.id);
    if (head.error) {
      waiting.reject(new ApiError(head.error.code, head.error.message, head.error.details));
    } else {
      waiting.resolve({ head, payload });
    }
  }

  private request(method: string, params: object, payload: Uint8Array | undefined, chunk?: Chunk) {
    const id = this.next++;
    const done = new Promise<{ head: Head; payload: Uint8Array }>((resolve, reject) => {
      this.pending.set(id, { resolve, reject, chunk });
    });
    try {
      this.write({ id, method, params, bytes: payload?.length ?? 0 }, payload);
    } catch (err) {
      this.pending.delete(id);
      return { id, done: Promise.reject(err as Error) };
    }
    return { id, done };
  }

  /** 一问一答：结果是回应里的 `result`。 */
  async call<T = unknown>(method: string, params: object = {}, payload?: Uint8Array): Promise<T> {
    const { head } = await this.request(method, params, payload).done;
    if (method === "hello" && !this.closed) greeted.add(this);
    return head.result as T;
  }

  /** 一问一答，连回应带的原始字节一起要。 */
  async fetch<T = unknown>(method: string, params: object = {}): Promise<{ result: T; payload: Uint8Array }> {
    const { head, payload } = await this.request(method, params, undefined).done;
    return { result: head.result as T, payload };
  }

  /** 流式请求：每来一块叫一次 `chunk`。`payload` 是随请求带上的字节（写进文件的内容、补丁）。 */
  stream(method: string, params: object, chunk: Chunk, payload?: Uint8Array): Stream {
    const { id, done } = this.request(method, params, payload, chunk);
    return {
      id,
      done,
      cancel: () => {
        if (this.pending.has(id)) this.send("cancel", { id });
      },
      leave: () => {
        if (!this.pending.delete(id)) return;
        this.send("cancel", { id });
        this.onEnd?.(id);
      },
    };
  }

  /** 不要回应的消息（终端输入、改大小、取消、回答）。 */
  send(method: string, params: object, payload?: Uint8Array): void {
    try {
      this.write({ id: 0, method, params, bytes: payload?.length ?? 0 }, payload);
    } catch {
      // 断了：发不出去的输入丢掉，重连以后画面会还原
    }
  }

  /** 回答 kuaid 的发问；`null` 是取消。 */
  answer(id: number, answer: string | null): void {
    this.send("answer", { id, answer });
  }
}

/** 文字编成字节（终端输入）。 */
export function bytes(text: string): Uint8Array {
  return encoder.encode(text);
}

/** 字节当 UTF-8 读成文字。 */
export function text(data: Uint8Array): string {
  return decoder.decode(data);
}
