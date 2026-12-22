//! 网页访问的设置和登录：存盘的那一份（开没开、端口、外部地址、登录着的浏览器），登录码，连续输错
//! 的计数。
//!
//! 浏览器登录后拿到一个随机的口令（Cookie），这里只存它的 SHA-256；登录码同样只存散列。口令、登录码
//! 都是随机的大数，散列不用加盐。

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use fr_core::web::{self, Browser, CODE_LEN, CODE_TTL, LOCK_SECS, MAX_FAILS, SESSION_TTL};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::private::Stored;
use crate::sync::LockExt as _;

/// 「最近一次用」隔这么久才存一次盘：不为每个请求写文件
const SEEN_STEP: u64 = 600;
/// 没用过的登录码最多留这么多个
const CODES_MAX: usize = 8;

/// 存在 `web.json` 里的。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Saved {
    #[serde(default)]
    enabled: bool,
    /// 0：用默认端口
    #[serde(default)]
    port: u16,
    #[serde(default)]
    origin: String,
    #[serde(default)]
    browsers: Vec<Entry>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Entry {
    id: String,
    name: String,
    /// 口令的 SHA-256（十六进制）
    hash: String,
    created: u64,
    seen: u64,
}

impl Entry {
    fn expires(&self) -> u64 {
        self.seen + SESSION_TTL
    }
}

/// 登录没成。
#[derive(Debug, PartialEq, Eq)]
pub enum Denied {
    /// 不对；还能试几次
    Wrong { left: u32 },
    /// 错太多次了，还要等多少秒
    Locked { wait: u64 },
    /// 核对不了（原因）
    Failed(String),
}

/// 登录成了：给浏览器的口令，和它在名单里的编号。
#[derive(Debug)]
pub struct Granted {
    pub token: String,
    pub id: String,
}

pub struct Settings {
    pub enabled: bool,
    pub port: u16,
    pub origin: String,
}

pub struct Auth {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    saved: Stored<Saved>,
    /// 没用过的登录码：散列、到什么时候失效
    codes: Vec<(String, u64)>,
    fails: u32,
    locked: Option<Instant>,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn hash(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|err| anyhow::anyhow!("{err}"))?;
    Ok(bytes)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 猜不出的一串，64 个字。
pub fn token() -> Result<String> {
    Ok(hex(&random::<32>()?))
}

impl Auth {
    pub fn load(path: PathBuf) -> Auth {
        Auth {
            inner: Mutex::new(Inner {
                saved: Stored::open(path),
                ..Default::default()
            }),
        }
    }

    pub fn settings(&self) -> Settings {
        let mut inner = self.inner.locked();
        let saved = inner.saved.get();
        Settings {
            enabled: saved.enabled,
            port: match saved.port {
                0 => web::DEFAULT_PORT,
                port => port,
            },
            origin: saved.origin.clone(),
        }
    }

    /// 改设置，没给的不变。
    pub fn set(&self, set: &web::Set) -> Result<()> {
        self.inner.locked().saved.change(|saved| {
            if let Some(enabled) = set.enabled {
                saved.enabled = enabled;
            }
            if let Some(port) = set.port {
                saved.port = port;
            }
            if let Some(origin) = &set.origin {
                saved.origin = origin.clone();
            }
        })
    }

    /// 出一个登录码（不带横线的写法）和它的失效时间。
    pub fn new_code(&self) -> Result<(String, u64)> {
        let code = web::code_from(&random::<CODE_LEN>()?);
        let expires = now() + CODE_TTL;
        let mut inner = self.inner.locked();
        let now = now();
        inner.codes.retain(|(_, expires)| *expires > now);
        if inner.codes.len() >= CODES_MAX {
            inner.codes.remove(0);
        }
        inner.codes.push((hash(&code), expires));
        Ok((code, expires))
    }

    /// 还锁着的话要等多少秒。
    pub fn locked_for(&self) -> Option<u64> {
        Self::wait_of(&mut self.inner.locked())
    }

    fn wait_of(inner: &mut Inner) -> Option<u64> {
        let until = inner.locked?;
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            inner.locked = None;
            inner.fails = 0;
            return None;
        }
        Some(left.as_secs().max(1))
    }

    /// 记一次输错。
    fn failed(inner: &mut Inner) -> Denied {
        inner.fails += 1;
        if inner.fails >= MAX_FAILS {
            inner.locked = Some(Instant::now() + Duration::from_secs(LOCK_SECS));
            return Denied::Locked { wait: LOCK_SECS };
        }
        Denied::Wrong {
            left: MAX_FAILS - inner.fails,
        }
    }

    /// 登记一个浏览器，给它口令。
    fn grant(&self, inner: &mut Inner, agent: &str) -> Result<Granted, Denied> {
        let failed = |err: anyhow::Error| Denied::Failed(format!("{err:#}"));
        inner.saved.ready().map_err(failed)?;
        let token = token().map_err(failed)?;
        let id = hex(&random::<6>().map_err(failed)?);
        let now = now();
        inner.fails = 0;
        let entry = Entry {
            id: id.clone(),
            name: web::browser_name(agent),
            hash: hash(&token),
            created: now,
            seen: now,
        };
        inner.saved.apply(|saved| {
            saved.browsers.retain(|entry| entry.expires() > now);
            saved.browsers.push(entry);
        });
        Ok(Granted { token, id })
    }

    /// 用登录码登录：对了就作废这个码。
    pub fn login_code(&self, typed: &str, agent: &str) -> Result<Granted, Denied> {
        let mut inner = self.inner.locked();
        if let Some(wait) = Self::wait_of(&mut inner) {
            return Err(Denied::Locked { wait });
        }
        let now = now();
        inner.codes.retain(|(_, expires)| *expires > now);
        let wanted = web::code_typed(typed).map(|code| hash(&code));
        let found =
            wanted.and_then(|wanted| inner.codes.iter().position(|(hash, _)| *hash == wanted));
        match found {
            Some(at) => {
                inner.codes.remove(at);
                self.grant(&mut inner, agent)
            }
            None => Err(Self::failed(&mut inner)),
        }
    }

    /// 用密码登录：`verify` 核对密码（慢，不在锁里做）。
    pub fn login_password(
        &self,
        password: &str,
        agent: &str,
        verify: impl FnOnce(&str) -> Result<bool>,
    ) -> Result<Granted, Denied> {
        if let Some(wait) = self.locked_for() {
            return Err(Denied::Locked { wait });
        }
        let passed = verify(password).map_err(|err| Denied::Failed(format!("{err:#}")))?;
        let mut inner = self.inner.locked();
        match passed {
            true => self.grant(&mut inner, agent),
            false => Err(Self::failed(&mut inner)),
        }
    }

    /// 这个口令是哪个浏览器的；过期的、没有的是 None。顺带记「最近一次用」。
    pub fn check(&self, token: &str) -> Option<String> {
        if token.len() != 64 {
            return None;
        }
        let wanted = hash(token);
        let mut inner = self.inner.locked();
        let now = now();
        let entry = (inner.saved.get().browsers.iter())
            .find(|entry| entry.hash == wanted && entry.expires() > now)?;
        let id = entry.id.clone();
        if now.saturating_sub(entry.seen) >= SEEN_STEP {
            self.put(&mut inner, &id, |entry| entry.seen = now);
        }
        Some(id)
    }

    /// 改 `id` 这个浏览器记着的。
    fn put(&self, inner: &mut Inner, id: &str, change: impl FnOnce(&mut Entry)) {
        if (inner.saved.get().browsers.iter()).any(|entry| entry.id == id) {
            inner.saved.apply(|saved| {
                if let Some(entry) = saved.browsers.iter_mut().find(|entry| entry.id == id) {
                    change(entry);
                }
            });
        }
    }

    pub fn browsers(&self) -> Vec<Browser> {
        let now = now();
        (self.inner.locked().saved.get().browsers.iter())
            .filter(|entry| entry.expires() > now)
            .map(|entry| Browser {
                id: entry.id.clone(),
                name: entry.name.clone(),
                created: entry.created,
                seen: entry.seen,
                expires: entry.expires(),
                online: false,
            })
            .collect()
    }

    /// 移除一个浏览器；本来就没有是 false。
    pub fn revoke(&self, id: &str) -> bool {
        let mut inner = self.inner.locked();
        let known = (inner.saved.get().browsers.iter()).any(|entry| entry.id == id);
        if known {
            (inner.saved).apply(|saved| saved.browsers.retain(|entry| entry.id != id));
        }
        known
    }

    /// 给浏览器改名（空的不改）。
    pub fn rename(&self, id: &str, name: &str) {
        let name: String = name.trim().chars().take(60).collect();
        if name.is_empty() {
            return;
        }
        self.put(&mut self.inner.locked(), id, |entry| entry.name = name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth() -> (Auth, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "kuaid-web-auth-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (Auth::load(dir.join("web.json")), dir)
    }

    const UA: &str = "Mozilla/5.0 (Windows NT 10.0) Chrome/131.0 Safari/537.36";

    #[test]
    fn 登录码只能用一次() {
        let (auth, dir) = auth();
        let (code, expires) = auth.new_code().unwrap();
        assert!(expires > now());
        let granted = auth
            .login_code(&web::code_shown(&code).to_lowercase(), UA)
            .unwrap();
        assert_eq!(
            auth.check(&granted.token).as_deref(),
            Some(granted.id.as_str())
        );
        assert_eq!(
            auth.login_code(&code, UA).unwrap_err(),
            Denied::Wrong { left: 4 }
        );
        // 存盘的是散列，不是口令；重新读出来照样认
        let text = std::fs::read_to_string(dir.join("web.json")).unwrap();
        assert!(!text.contains(&granted.token), "{text}");
        let again = Auth::load(dir.join("web.json"));
        assert_eq!(again.check(&granted.token), Some(granted.id.clone()));
        assert_eq!(again.browsers()[0].name, "Chrome · Windows");
        // 移除以后不认
        assert!(again.revoke(&granted.id));
        assert!(!again.revoke(&granted.id));
        assert_eq!(again.check(&granted.token), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn 连续输错要等() {
        let (auth, dir) = auth();
        for left in (1..MAX_FAILS).rev() {
            let denied = auth.login_password("x", UA, |_| Ok(false)).unwrap_err();
            assert_eq!(denied, Denied::Wrong { left });
        }
        let denied = auth.login_password("x", UA, |_| Ok(false)).unwrap_err();
        assert_eq!(denied, Denied::Locked { wait: LOCK_SECS });
        // 锁着的时候对的密码也不核对，登录码也不收
        let denied = auth
            .login_password("right", UA, |_| panic!("锁着不该核对"))
            .unwrap_err();
        assert!(matches!(denied, Denied::Locked { .. }), "{denied:?}");
        let (code, _) = auth.new_code().unwrap();
        assert!(matches!(
            auth.login_code(&code, UA),
            Err(Denied::Locked { .. })
        ));
        assert!(auth.locked_for().is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn 密码对了清掉输错的次数() {
        let (auth, dir) = auth();
        auth.login_password("x", UA, |_| Ok(false)).unwrap_err();
        auth.login_password("x", UA, |_| Ok(false)).unwrap_err();
        let granted = auth
            .login_password("right", UA, |typed| Ok(typed == "right"))
            .unwrap();
        assert!(auth.check(&granted.token).is_some());
        let denied = auth.login_password("x", UA, |_| Ok(false)).unwrap_err();
        assert_eq!(
            denied,
            Denied::Wrong {
                left: MAX_FAILS - 1
            }
        );
        // 核对不了不算输错
        let denied = auth
            .login_password("x", UA, |_| anyhow::bail!("没有 su"))
            .unwrap_err();
        assert_eq!(denied, Denied::Failed("没有 su".into()));
        let denied = auth.login_password("x", UA, |_| Ok(false)).unwrap_err();
        assert_eq!(
            denied,
            Denied::Wrong {
                left: MAX_FAILS - 2
            }
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn 设置存盘_改名() {
        let (auth, dir) = auth();
        assert_eq!(auth.settings().port, web::DEFAULT_PORT);
        assert!(!auth.settings().enabled);
        auth.set(&web::Set {
            enabled: Some(true),
            port: Some(6000),
            origin: None,
        })
        .unwrap();
        let granted = auth.login_password("p", UA, |_| Ok(true)).unwrap();
        auth.rename(&granted.id, "  公司电脑  ");
        auth.rename(&granted.id, "   ");
        let again = Auth::load(dir.join("web.json"));
        let settings = again.settings();
        assert!(settings.enabled);
        assert_eq!(settings.port, 6000);
        assert_eq!(again.browsers()[0].name, "公司电脑");
        let _ = std::fs::remove_dir_all(dir);
    }
}
