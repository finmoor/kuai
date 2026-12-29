// 打包以后：文本类的文件压成 .gz（原文件删掉），kuaid 的网关直接发压好的。
import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";

const dist = path.resolve(import.meta.dirname, "../dist");
const text = /\.(html|js|css|svg|json|webmanifest|wasm|txt|map|mjs|bcmap|pfb)$/;
let before = 0;
let after = 0;

function walk(dir) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      walk(full);
      continue;
    }
    const data = fs.readFileSync(full);
    before += data.length;
    if (!text.test(entry.name)) {
      after += data.length;
      continue;
    }
    const packed = zlib.gzipSync(data, { level: 9 });
    fs.writeFileSync(full + ".gz", packed);
    fs.unlinkSync(full);
    after += packed.length;
  }
}

walk(dist);
const kb = (size) => `${(size / 1024).toFixed(0)} KB`;
console.log(`web/dist: ${kb(before)} -> ${kb(after)}`);
