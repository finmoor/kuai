// 存到这台电脑：一个文件，或者打包成 zip（不压缩）的目录。文件页、远程页的下载共用。

export interface Sink {
  write(chunk: Uint8Array): Promise<void>;
  close(): Promise<void>;
  abort(): Promise<void>;
}

interface SavePicker {
  showSaveFilePicker?: (options: { suggestedName: string }) => Promise<{
    createWritable(): Promise<{ write(data: BufferSource): Promise<void>; close(): Promise<void>; abort(): Promise<void> }>;
  }>;
}

/** 攒在内存里下载的上限 */
export const MEMORY_MAX = 2 * 1024 ** 3;
/** 这么大以上的才问存到哪（边下边写） */
export const STREAM_FROM = 64 << 20;
/** 不带 ZIP64：整个包、项数的上限 */
export const ZIP_BYTES_MAX = 0xf000_0000;
export const ZIP_ITEMS_MAX = 65000;

/** 存到这台电脑：能选位置的浏览器边下边写，别的攒在内存里，最后交给浏览器下载。取消了是 null。 */
export async function sink(name: string, stream: boolean): Promise<Sink | null> {
  const picker = (window as unknown as SavePicker).showSaveFilePicker;
  if (stream && picker) {
    try {
      const handle = await picker({ suggestedName: name });
      const out = await handle.createWritable();
      return { write: (chunk) => out.write(chunk as BufferSource), close: () => out.close(), abort: () => out.abort() };
    } catch (err) {
      if ((err as Error).name === "AbortError") return null;
      // 这个环境不让用（不是安全的地址）：走下面的
    }
  }
  const parts: Uint8Array[] = [];
  return {
    write: async (chunk) => void parts.push(chunk),
    close: async () => {
      const url = URL.createObjectURL(new Blob(parts as BlobPart[]));
      const link = document.createElement("a");
      link.href = url;
      link.download = name;
      link.click();
      window.setTimeout(() => URL.revokeObjectURL(url), 60_000);
    },
    abort: async () => undefined,
  };
}

const CRC = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

function crc(state: number, bytes: Uint8Array): number {
  let c = state;
  for (let at = 0; at < bytes.length; at++) c = CRC[(c ^ bytes[at]) & 0xff] ^ (c >>> 8);
  return c >>> 0;
}

/** zip 里的一项：路径用 `/`、相对包的根；目录以 `/` 结尾，`read` 是 null。`mtime` 是毫秒。 */
export interface ZipItem {
  path: string;
  mtime: number;
  read: (() => AsyncGenerator<Uint8Array>) | null;
  /** 轮到它时先问：false 是读不了，不放进包里 */
  ready?: () => Promise<boolean>;
}

/** 几项写成一个不压缩的 zip。不带 ZIP64：调用的先照 [`ZIP_BYTES_MAX`]、[`ZIP_ITEMS_MAX`] 查。 */
export async function writeZip(out: Sink, items: ZipItem[]): Promise<void> {
  const encoder = new TextEncoder();
  const central: Uint8Array[] = [];
  let offset = 0;
  let count = 0;
  const stamp = (mtime: number): [time: number, date: number] => {
    const when = new Date(mtime || Date.now());
    return [
      (when.getHours() << 11) | (when.getMinutes() << 5) | (when.getSeconds() >> 1),
      (Math.max(when.getFullYear() - 1980, 0) << 9) | ((when.getMonth() + 1) << 5) | when.getDate(),
    ];
  };
  // 一项：本地文件头（大小、校验写在数据后面的描述里）+ 数据 + 描述；目录没有数据
  for (const item of items) {
    if (item.ready && !(await item.ready())) continue;
    const body = item.read;
    const nameBytes = encoder.encode(item.path);
    const [time, date] = stamp(item.mtime);
    const local = new DataView(new ArrayBuffer(30));
    local.setUint32(0, 0x04034b50, true);
    local.setUint16(4, 20, true);
    local.setUint16(6, body ? 0x0808 : 0x0800, true);
    local.setUint16(10, time, true);
    local.setUint16(12, date, true);
    local.setUint16(26, nameBytes.length, true);
    const start = offset;
    await out.write(new Uint8Array(local.buffer));
    await out.write(nameBytes);
    offset += 30 + nameBytes.length;
    let sum = 0xffffffff;
    let size = 0;
    if (body) {
      for await (const chunk of body()) {
        sum = crc(sum, chunk);
        size += chunk.length;
        await out.write(chunk);
      }
      offset += size;
      const tail = new DataView(new ArrayBuffer(16));
      tail.setUint32(0, 0x08074b50, true);
      tail.setUint32(4, (sum ^ 0xffffffff) >>> 0, true);
      tail.setUint32(8, size, true);
      tail.setUint32(12, size, true);
      await out.write(new Uint8Array(tail.buffer));
      offset += 16;
    }
    const head = new DataView(new ArrayBuffer(46));
    head.setUint32(0, 0x02014b50, true);
    head.setUint16(4, 20, true);
    head.setUint16(6, 20, true);
    head.setUint16(8, body ? 0x0808 : 0x0800, true);
    head.setUint16(12, time, true);
    head.setUint16(14, date, true);
    head.setUint32(16, body ? (sum ^ 0xffffffff) >>> 0 : 0, true);
    head.setUint32(20, size, true);
    head.setUint32(24, size, true);
    head.setUint16(28, nameBytes.length, true);
    head.setUint32(38, body ? 0 : 0x10, true);
    head.setUint32(42, start, true);
    central.push(new Uint8Array(head.buffer), nameBytes);
    count += 1;
  }
  const size = central.reduce((sum, part) => sum + part.length, 0);
  for (const part of central) await out.write(part);
  const end = new DataView(new ArrayBuffer(22));
  end.setUint32(0, 0x06054b50, true);
  end.setUint16(8, count, true);
  end.setUint16(10, count, true);
  end.setUint32(12, size, true);
  end.setUint32(16, offset, true);
  await out.write(new Uint8Array(end.buffer));
}
