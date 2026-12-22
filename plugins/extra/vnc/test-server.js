// 测试用的 VNC 服务器：一块渐变的画面，收到的按键、剪贴板记下来。也能单独运行：
// node test-server.js '{"password": "secret"}'，第一行写出端口，后面一行一样收到的。
"use strict";

const crypto = require("node:crypto");
const net = require("node:net");

const { answer } = require("./vnc.js");

/**
 * `how`：`password` 不写是不用登录；`version` 3、7、8；`name` 桌面的名字；`types` 报另外的登录方式；
 * `tell(what)` 收到了什么：`{key, down}`、`{cut}`、`{size}`。
 */
async function serve(how = {}) {
  const { password, version = 8, name = "测试桌面", tell = () => {} } = how;
  const [width, height] = [320, 200];
  const sockets = new Set();

  const client = async (socket) => {
    let got = Buffer.alloc(0);
    let wake;
    socket.on("data", (chunk) => ((got = Buffer.concat([got, chunk])), wake?.()));
    const read = async (size) => {
      while (got.length < size) await new Promise((resolve) => (wake = resolve));
      const part = got.subarray(0, size);
      got = got.subarray(size);
      return part;
    };
    const word = (n) => Buffer.from([n >>> 24, (n >> 16) & 255, (n >> 8) & 255, n & 255]);
    const text = (what) => Buffer.concat([word(Buffer.byteLength(what)), Buffer.from(what)]);

    socket.write(`RFB 003.00${version}\n`);
    await read(12);
    const types = how.types ?? [password ? 2 : 1];
    if (version === 3) socket.write(word(types[0]));
    else {
      socket.write(Buffer.from([types.length, ...types]));
      await read(1);
    }
    if (types.includes(2)) {
      const challenge = crypto.randomBytes(16);
      socket.write(challenge);
      if (!(await read(16)).equals(answer(password, challenge))) {
        socket.write(word(1));
        return socket.end(version === 8 ? text("password check failed!") : undefined);
      }
      socket.write(word(0));
    } else if (version === 8) socket.write(word(0));
    await read(1);
    // 32 位、小端、RGB 各 8 位
    let format = { bits: 32, big: 0, red: 16, green: 8, blue: 0 };
    const pixel = Buffer.from([32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
    const size = Buffer.from([width >> 8, width & 255, height >> 8, height & 255]);
    socket.write(Buffer.concat([size, pixel, text(name)]));
    let drawn = false;
    for (;;) {
      const kind = (await read(1))[0];
      if (kind === 0) {
        const body = (await read(19)).subarray(3);
        format = { bits: body[0], big: body[2], red: body[10], green: body[11], blue: body[12] };
      } else if (kind === 2) await read((await read(3)).readUInt16BE(1) * 4);
      else if (kind === 3) {
        await read(9);
        if (drawn) continue;
        drawn = true;
        const out = Buffer.alloc(width * height * 4);
        for (let y = 0; y < height; y += 1) {
          for (let x = 0; x < width; x += 1) {
            const value = ((x * 255) / width) << format.red | ((y * 255) / height) << format.green | 128 << format.blue;
            out[format.big ? "writeUInt32BE" : "writeUInt32LE"](value >>> 0, (y * width + x) * 4);
          }
        }
        socket.write(Buffer.concat([Buffer.from([0, 0, 0, 1, 0, 0, 0, 0]), size, word(0), out]));
      } else if (kind === 4) {
        const body = await read(7);
        tell({ key: body.readUInt32BE(3), down: Boolean(body[0]) });
      } else if (kind === 5) await read(5);
      else if (kind === 6) {
        const cut = (await read((await read(7)).readUInt32BE(3))).toString("latin1");
        tell({ cut });
        // 收到什么也当成那边复制了什么
        socket.write(Buffer.concat([Buffer.from([3, 0, 0, 0]), word(cut.length), Buffer.from(cut, "latin1")]));
      } else return socket.destroy();
    }
  };
  const server = net.createServer((socket) => {
    sockets.add(socket);
    socket.on("error", () => {}).on("close", () => sockets.delete(socket));
    void client(socket);
  });
  await new Promise((resolve) => server.listen(how.port ?? 0, "127.0.0.1", resolve));
  return {
    port: server.address().port,
    /** 掐掉连着的。 */
    cut: () => sockets.forEach((socket) => socket.destroy()),
    close() {
      server.close();
      this.cut();
    },
  };
}

if (require.main === module) {
  const how = JSON.parse(process.argv[2] ?? "{}");
  serve({ ...how, tell: (what) => console.log(JSON.stringify(what)) }).then(({ port }) => console.log(port));
}

module.exports = { serve };
