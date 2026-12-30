//! 登录 MCP 服务要的规则（OAuth 2.1，MCP 授权规范 2025-11-25）：只算，不联网。做协议的是 kuaid 的 `mcp/login.rs`，
//! 收回调的是 [`crate::callback`]。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::mcp::origin;

/// 回调总是先用这个端口：服务器要求事先登记回调地址的，登记的就是它
pub const PORT: u16 = 41873;
pub const PATH: &str = "/callback";

pub fn redirect(port: u16) -> String {
    format!("http://127.0.0.1:{port}{PATH}")
}

/// 密钥、令牌能发去的地址：https，或本机。
pub fn is_safe(url: &str) -> bool {
    let Some(origin) = origin(url) else {
        return false;
    };
    let Some(host) = origin.strip_prefix("http://") else {
        return true;
    };
    let host = match host.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => host.split(':').next().unwrap_or_default(),
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// 地址里的路径：不带查询串，结尾的 `/` 去掉。
fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let path = rest.find('/').map_or("", |at| &rest[at..]);
    path.trim_end_matches('/')
}

/// 401 的 `WWW-Authenticate` 里 `Bearer` 带的各项，名字小写。
pub fn challenge(header: &str) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let lower = header.to_ascii_lowercase();
    // 可能一起写着别的验证方式：从 `Bearer` 开始
    let Some(at) = lower.find("bearer") else {
        return found;
    };
    let mut rest = &header[at + "bearer".len()..];
    loop {
        rest = rest.trim_start_matches([' ', ',', '\t']);
        let Some((name, after)) = rest.split_once('=') else {
            break;
        };
        let name = name.trim();
        // 空格后面又一个词：到下一种验证方式了
        if name.is_empty() || name.contains(' ') {
            break;
        }
        let after = after.trim_start();
        let value = match after.strip_prefix('"') {
            Some(quoted) => {
                let mut value = String::new();
                let mut chars = quoted.char_indices();
                let mut end = quoted.len();
                while let Some((at, c)) = chars.next() {
                    match c {
                        '\\' => value.extend(chars.next().map(|(_, c)| c)),
                        '"' => {
                            end = at + 1;
                            break;
                        }
                        c => value.push(c),
                    }
                }
                rest = &quoted[end..];
                value
            }
            None => {
                let end = after.find([',', ' ']).unwrap_or(after.len());
                rest = &after[end..];
                after[..end].to_string()
            }
        };
        found.entry(name.to_ascii_lowercase()).or_insert(value);
    }
    found
}

/// 服务 `url` 的受保护资源说明在哪几处（RFC 9728），先有路径的。
pub fn resource_places(url: &str) -> Vec<String> {
    let base = origin(url).unwrap_or_default();
    let known = "/.well-known/oauth-protected-resource";
    let path = path_of(url);
    let mut places = vec![format!("{base}{known}{path}")];
    if !path.is_empty() {
        places.push(format!("{base}{known}"));
    }
    places
}

/// 授权服务器 `issuer` 的说明在哪几处（RFC 8414、OpenID）。
pub fn server_places(issuer: &str) -> Vec<String> {
    let base = origin(issuer).unwrap_or_default();
    let path = path_of(issuer);
    let (oauth, openid) = (
        "/.well-known/oauth-authorization-server",
        "/.well-known/openid-configuration",
    );
    let mut places = vec![
        format!("{base}{oauth}{path}"),
        format!("{base}{openid}{path}"),
    ];
    if !path.is_empty() {
        places.push(format!("{base}{path}{openid}"));
    }
    places
}

/// 受保护资源说明里要的。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Resource {
    pub resource: String,
    pub authorization_servers: Vec<String>,
    pub scopes_supported: Vec<String>,
}

impl Resource {
    /// 说的就是 `url`：同一处，路径在它下面。
    pub fn covers(&self, url: &str) -> bool {
        let (own, asked) = (path_of(&self.resource), path_of(url));
        let below = asked
            .strip_prefix(own)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        origin(&self.resource).is_some() && origin(&self.resource) == origin(url) && below
    }
}

/// 授权服务器说明里要的。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Issuer {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub registration_endpoint: String,
    pub revocation_endpoint: String,
    pub scopes_supported: Vec<String>,
    pub code_challenge_methods_supported: Vec<String>,
    pub token_endpoint_auth_methods_supported: Vec<String>,
    /// 回调里一定带 `iss`
    pub authorization_response_iss_parameter_supported: bool,
}

impl Issuer {
    /// 没有说明的服务器：照早先的规范，几个地址是固定的。
    pub fn usual(base: &str) -> Issuer {
        Issuer {
            issuer: base.to_string(),
            authorization_endpoint: format!("{base}/authorize"),
            token_endpoint: format!("{base}/token"),
            registration_endpoint: format!("{base}/register"),
            ..Issuer::default()
        }
    }

    /// 用得了：地址齐全、安全，认 S256。
    pub fn usable(&self) -> bool {
        let methods = &self.code_challenge_methods_supported;
        let others = [&self.registration_endpoint, &self.revocation_endpoint];
        is_safe(&self.authorization_endpoint)
            && is_safe(&self.token_endpoint)
            && others.iter().all(|url| url.is_empty() || is_safe(url))
            && (methods.is_empty() || methods.iter().any(|one| one == "S256"))
    }
}

/// 要什么权限：质询里说的优先，再是资源说明里的；授权服务器给得了 `offline_access` 的加上，不然没有续期令牌。
pub fn scope(asked: Option<&str>, resource: &Resource, issuer: &Issuer) -> String {
    let mut all: Vec<&str> = match asked.filter(|asked| !asked.trim().is_empty()) {
        Some(asked) => asked.split_whitespace().collect(),
        None => (resource.scopes_supported.iter().map(String::as_str)).collect(),
    };
    let offline = "offline_access";
    let gives = issuer.scopes_supported.iter().any(|one| one == offline);
    if gives && !all.contains(&offline) {
        all.push(offline);
    }
    all.join(" ")
}

/// 查询串、表单里的一段。
pub fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char);
            }
            byte => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// 几项写成一串，空的不写。
pub fn form(fields: &[(&str, &str)]) -> String {
    let all: Vec<String> = (fields.iter())
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
        .collect();
    all.join("&")
}

/// 开给用户的授权网址。
pub fn authorize(endpoint: &str, fields: &[(&str, &str)]) -> String {
    let join = match endpoint.contains('?') {
        true => '&',
        false => '?',
    };
    format!("{endpoint}{join}{}", form(fields))
}

/// `base64url`，不补 `=`。
pub fn base64_url(bytes: &[u8]) -> String {
    let made = crate::b64::encode(bytes);
    made.trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}

/// PKCE 的 `code_challenge`。
pub fn pkce(verifier: &str) -> String {
    use sha2::{Digest as _, Sha256};
    base64_url(&Sha256::digest(verifier.as_bytes()))
}

/// 回调带回来的。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Back {
    pub code: String,
    pub state: String,
    pub iss: String,
    /// 没同意、出错：对方写的原因
    pub error: Option<String>,
}

/// 从回调的网址里读：可能是用户从地址栏里粘贴的。不是回调的是 None。
pub fn back(url: &str) -> Option<Back> {
    let query = url.trim().split_once('?')?.1;
    let query = query.split('#').next()?;
    let mut found: BTreeMap<String, String> = BTreeMap::new();
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let value = crate::term_link::percent_decode(&value.replace('+', " "));
        found.entry(name.to_string()).or_insert(value);
    }
    let mut take = |name: &str| found.remove(name).filter(|value| !value.is_empty());
    let error = take("error");
    let error = error.map(|error| take("error_description").unwrap_or(error));
    let back = Back {
        code: take("code").unwrap_or_default(),
        state: take("state").unwrap_or_default(),
        iss: take("iss").unwrap_or_default(),
        error,
    };
    (!back.code.is_empty() || back.error.is_some()).then_some(back)
}

/// 令牌接口给的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Tokens {
    pub access: String,
    pub refresh: String,
    /// 多少秒后到期；没说的是 0
    pub lasts: u64,
}

/// 令牌接口的回答；出错的是它写的 `error`、说明。
pub fn tokens(status: u16, body: &[u8]) -> Result<Tokens, (String, String)> {
    let read: Value = serde_json::from_slice(body).unwrap_or_default();
    let text = |name: &str| read[name].as_str().unwrap_or_default().to_string();
    let access = text("access_token");
    if (200..300).contains(&status) && !access.is_empty() {
        let lasts = &read["expires_in"];
        let lasts = lasts.as_u64().or_else(|| lasts.as_str()?.parse().ok());
        return Ok(Tokens {
            access,
            refresh: text("refresh_token"),
            lasts: lasts.unwrap_or(0),
        });
    }
    let error = text("error");
    let said = match text("error_description") {
        said if !said.is_empty() => said,
        _ if !error.is_empty() => error.clone(),
        _ => format!("HTTP {status}"),
    };
    Err((error, said))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 质询里的各项() {
        let found = challenge(
            r#"Basic realm="x, y", Bearer error="invalid_token", resource_metadata="https://a.com/.well-known/x", scope="read write", max=3"#,
        );
        assert_eq!(found["resource_metadata"], "https://a.com/.well-known/x");
        assert_eq!(found["scope"], "read write");
        assert_eq!(found["max"], "3");
        assert!(challenge("bearer").is_empty());
        assert_eq!(challenge(r#"Bearer realm="a\"b""#)["realm"], "a\"b");
        assert!(challenge("Digest a=b").is_empty());
    }

    #[test]
    fn 说明在哪几处() {
        assert_eq!(
            resource_places("https://A.com:443/v1/mcp/?k=1"),
            [
                "https://a.com/.well-known/oauth-protected-resource/v1/mcp",
                "https://a.com/.well-known/oauth-protected-resource",
            ]
        );
        assert_eq!(resource_places("https://a.com").len(), 1);
        assert_eq!(
            server_places("https://b.com/t1/"),
            [
                "https://b.com/.well-known/oauth-authorization-server/t1",
                "https://b.com/.well-known/openid-configuration/t1",
                "https://b.com/t1/.well-known/openid-configuration",
            ]
        );
        assert_eq!(server_places("https://b.com/").len(), 2);
        let of = |resource: &str| Resource {
            resource: resource.into(),
            ..Resource::default()
        };
        assert!(of("https://a.com/v1").covers("https://a.com/v1/mcp"));
        assert!(of("https://a.com/").covers("https://a.com/mcp"));
        assert!(!of("https://a.com/v1").covers("https://a.com/v12"));
        assert!(!of("https://b.com/").covers("https://a.com/mcp"));
        assert!(!of("").covers("https://a.com/mcp"));
    }

    #[test]
    fn 只往安全的地址发() {
        for good in [
            "https://a.com",
            "http://127.0.0.1:9/x",
            "http://localhost/",
            "http://[::1]:8/",
        ] {
            assert!(is_safe(good), "{good}");
        }
        for bad in [
            "http://a.com",
            "http://127.0.0.1.a.com/",
            "http://localhost@a.com/",
            "ftp://a.com",
            "",
        ] {
            assert!(!is_safe(bad), "{bad}");
        }
        let mut one = Issuer::usual("https://a.com");
        assert!(one.usable());
        one.code_challenge_methods_supported = vec!["plain".into()];
        assert!(!one.usable());
        assert!(!Issuer::usual("http://a.com").usable());
    }

    #[test]
    fn 权限_加上续期要的() {
        let resource = Resource {
            scopes_supported: vec!["a".into(), "b".into()],
            ..Resource::default()
        };
        let mut issuer = Issuer::default();
        assert_eq!(scope(None, &resource, &issuer), "a b");
        issuer.scopes_supported = vec!["offline_access".into()];
        assert_eq!(scope(Some("c"), &resource, &issuer), "c offline_access");
        assert_eq!(scope(Some(" "), &resource, &issuer), "a b offline_access");
    }

    #[test]
    fn 编码_照规范里的例子() {
        // RFC 7636 附录 B
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            pkce(verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(base64_url(b"a"), "YQ");
        assert_eq!(base64_url(b"ab"), "YWI");
        assert_eq!(base64_url(&[0xfb, 0xff, 0xfe]), "-__-");
        assert_eq!(
            authorize("https://a.com/x?t=1", &[("s", "a b&中"), ("none", "")]),
            "https://a.com/x?t=1&s=a%20b%26%E4%B8%AD"
        );
    }

    #[test]
    fn 回调_粘贴的也认() {
        let read =
            back(" http://127.0.0.1:41873/callback?code=a%2Fb&state=s1&iss=https%3A%2F%2Fa.com#x ");
        let read = read.unwrap();
        assert_eq!(
            (&*read.code, &*read.state, &*read.iss),
            ("a/b", "s1", "https://a.com")
        );
        let read =
            back("http://x/callback?error=access_denied&error_description=User+said+no&state=s");
        assert_eq!(read.unwrap().error.as_deref(), Some("User said no"));
        assert!(back("http://x/callback").is_none() && back("http://x/?state=1").is_none());
    }

    #[test]
    fn 令牌接口的回答() {
        let good = br#"{"access_token":"a","refresh_token":"r","expires_in":"3600"}"#;
        assert_eq!(tokens(200, good).unwrap().lasts, 3600);
        let bad = br#"{"error":"invalid_grant"}"#;
        assert_eq!(tokens(400, bad).unwrap_err().0, "invalid_grant");
        assert_eq!(tokens(502, b"<html>").unwrap_err().1, "HTTP 502");
        assert!(tokens(200, b"{}").is_err());
    }
}
