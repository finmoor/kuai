//! 添加 MCP 服务时先列的常用几个。地址都逐个连过（2026-12-31），包的版本写死：发布者以后改了包，不会自己进来。

use crate::i18n::tr;
use crate::mcp::{Entry, Kind, Server, Var};

/// 要不要登录、填密钥。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Auth {
    None,
    /// 在浏览器里登录
    Login,
    /// 令牌放在请求头 `Authorization: Bearer …`；在哪申请
    Bearer(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    Url(&'static str),
    Cmd(&'static str, &'static [&'static str]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Common {
    pub name: &'static str,
    about: &'static str,
    pub at: At,
    pub auth: Auth,
}

impl Common {
    pub fn about(&self) -> &'static str {
        tr(self.about)
    }

    pub fn entry(&self) -> Entry {
        let kind = match self.at {
            At::Url(url) => Kind::Url {
                url: url.into(),
                sse: false,
            },
            At::Cmd(command, args) => Kind::Cmd {
                command: command.into(),
                args: args.iter().map(|arg| arg.to_string()).collect(),
            },
        };
        let token = |_| Var {
            name: "Authorization".into(),
            prefix: "Bearer ".into(),
            secret: true,
            ..Var::default()
        };
        let bearer = matches!(self.auth, Auth::Bearer(_)).then_some(());
        Entry {
            server: Server {
                name: self.name.into(),
                kind,
                vars: bearer.map(token).into_iter().collect(),
                ..Server::default()
            },
            ..Entry::default()
        }
    }

    fn matches(&self, query: &str) -> bool {
        let at = match self.at {
            At::Url(url) => url,
            At::Cmd(_, args) => args.last().copied().unwrap_or_default(),
        };
        [self.name, self.about(), at]
            .iter()
            .any(|text| text.to_lowercase().contains(query))
    }
}

pub const LIST: [Common; 16] = [
    Common {
        name: "GitHub",
        about: "读写仓库、议题和合并请求",
        at: At::Url("https://api.githubcopilot.com/mcp/"),
        auth: Auth::Bearer("https://github.com/settings/personal-access-tokens"),
    },
    Common {
        name: "Context7",
        about: "查询各种库的最新文档",
        at: At::Url("https://mcp.context7.com/mcp"),
        auth: Auth::None,
    },
    Common {
        name: "Playwright",
        about: "操作浏览器",
        at: At::Cmd("npx", &["-y", "@playwright/mcp@0.0.88"]),
        auth: Auth::None,
    },
    Common {
        name: "Chrome DevTools",
        about: "调试网页，查看性能、网络和控制台",
        at: At::Cmd("npx", &["-y", "chrome-devtools-mcp@1.17.0"]),
        auth: Auth::None,
    },
    Common {
        name: "Linear",
        about: "读写任务和项目",
        at: At::Url("https://mcp.linear.app/mcp"),
        auth: Auth::Login,
    },
    Common {
        name: "Notion",
        about: "读写页面和数据库",
        at: At::Url("https://mcp.notion.com/mcp"),
        auth: Auth::Login,
    },
    Common {
        name: "Sentry",
        about: "查看线上报错",
        at: At::Url("https://mcp.sentry.dev/mcp"),
        auth: Auth::Login,
    },
    Common {
        name: "Atlassian",
        about: "读写 Jira 和 Confluence",
        at: At::Url("https://mcp.atlassian.com/v1/mcp"),
        auth: Auth::Login,
    },
    Common {
        name: "Supabase",
        about: "管理数据库和项目",
        at: At::Url("https://mcp.supabase.com/mcp"),
        auth: Auth::Login,
    },
    Common {
        name: "Vercel",
        about: "查看部署和日志",
        at: At::Url("https://mcp.vercel.com"),
        auth: Auth::Login,
    },
    Common {
        name: "Stripe",
        about: "查看付款，搜索文档",
        at: At::Url("https://mcp.stripe.com"),
        auth: Auth::Login,
    },
    Common {
        name: "DeepWiki",
        about: "就 GitHub 上的公开仓库提问",
        at: At::Url("https://mcp.deepwiki.com/mcp"),
        auth: Auth::None,
    },
    Common {
        name: "Exa",
        about: "搜索网页",
        at: At::Url("https://mcp.exa.ai/mcp"),
        auth: Auth::None,
    },
    Common {
        name: "Hugging Face",
        about: "搜索模型、数据集和论文",
        at: At::Url("https://huggingface.co/mcp"),
        auth: Auth::None,
    },
    Common {
        name: "Microsoft Learn",
        about: "搜索微软的官方文档",
        at: At::Url("https://learn.microsoft.com/api/mcp"),
        auth: Auth::None,
    },
    Common {
        name: "Cloudflare Docs",
        about: "搜索 Cloudflare 的官方文档",
        at: At::Url("https://docs.mcp.cloudflare.com/mcp"),
        auth: Auth::None,
    },
];

/// 名称、说明、地址里有 `query` 的；空着是全部。
pub fn find(query: &str) -> impl Iterator<Item = &'static Common> {
    let query = query.trim().to_lowercase();
    LIST.iter().filter(move |one| one.matches(&query))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 每个都存得下_命令型的写死版本() {
        for one in &LIST {
            let entry = one.entry();
            assert_eq!(entry.server.wrong(), None, "{}", one.name);
            if let At::Cmd(_, args) = one.at {
                let package = args.last().unwrap();
                let version = package.rsplit_once('@').unwrap().1;
                assert!(
                    version.starts_with(|c: char| c.is_ascii_digit()),
                    "{package}"
                );
            }
        }
        let names: Vec<&str> = find("git").map(|one| one.name).collect();
        assert_eq!(names, ["GitHub", "DeepWiki"]);
        assert_eq!(find(" ").count(), LIST.len());
        assert_eq!(LIST[0].entry().blanks(), ["Authorization"]);
        // 说明不是写在 `tr` 里的，译文漏没漏在这里查
        let _en = crate::i18n::scoped(Some(crate::i18n::Lang::En));
        for one in &LIST {
            assert!(one.about().is_ascii(), "{} 没有英文", one.about);
        }
    }
}
