// 网关的几个 HTTP 接口：登录前后问一声、登录、退出、给这个浏览器改名。别的都走 WebSocket。

export interface Browser {
  id: string;
  name: string;
  created: number;
  seen: number;
  expires: number;
}

/** 登录着。 */
export interface Me {
  host: string;
  user: string;
  version: string;
  build: string;
  os: string;
  browser: Browser;
}

/** 没登录：登录页上写的。`wait`：输错太多次，还要等多少秒。 */
export interface Guest {
  host: string;
  user: string;
  wait: number | null;
}

async function post(path: string, body: object): Promise<Response> {
  return fetch(path, {
    method: "POST",
    // 自定义的头：别的网站带不上，网关据此认是这个网页自己发的
    headers: { "Content-Type": "application/json", "X-Kuai": "1" },
    body: JSON.stringify(body),
  });
}

/** 登录着没有。连不上网关是 `null`。 */
export async function whoami(): Promise<{ me: Me } | { guest: Guest } | null> {
  try {
    const response = await fetch("/api/me", { cache: "no-store" });
    if (response.ok) return { me: (await response.json()) as Me };
    if (response.status === 401) return { guest: (await response.json()) as Guest };
    return null;
  } catch {
    return null;
  }
}

export type LoginResult =
  | { ok: true }
  /** 不对，还能试 `left` 次 */
  | { ok: false; left: number }
  /** 要等 `wait` 秒 */
  | { ok: false; wait: number }
  /** 核对不了（原因），或者连不上 */
  | { ok: false; message: string };

export async function login(secret: { password: string } | { code: string }): Promise<LoginResult> {
  try {
    const response = await post("/api/login", secret);
    if (response.ok) return { ok: true };
    const body = (await response.json().catch(() => ({}))) as Record<string, unknown>;
    if (typeof body.left === "number") return { ok: false, left: body.left };
    if (typeof body.wait === "number") return { ok: false, wait: body.wait };
    return { ok: false, message: typeof body.message === "string" ? body.message : "" };
  } catch {
    return { ok: false, message: "" };
  }
}

export async function logout(): Promise<void> {
  await post("/api/logout", {}).catch(() => undefined);
}

export async function rename(name: string): Promise<void> {
  await post("/api/me", { name }).catch(() => undefined);
}
