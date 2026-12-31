//! 命令的定义。帮助文字写成 `tr("…")`：建命令时按当时的语言取（见 [`super::command`]），检查译文的
//! 测试也扫得到。文字照 `docs/界面文案规范.md`：短、书面语。

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use fr_core::i18n::{tr, trc};

#[derive(Parser)]
#[command(
    name = "kuai",
    bin_name = "kuai",
    about = tr("Kuai 的常驻进程和命令行"),
    disable_version_flag = true,
    disable_help_subcommand = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Cmd,
    #[arg(long, global = true, help = tr("以 JSON 输出"))]
    pub json: bool,
    #[arg(short, long, global = true, help = tr("只输出编号"))]
    pub quiet: bool,
    #[arg(short, long, global = true, help = tr("不再确认"))]
    pub yes: bool,
    // 字段不叫 host、target：子命令里有同名的参数
    #[arg(
        long = "host",
        global = true,
        value_name = trc("参数名", "主机"),
        value_parser = clap::builder::NonEmptyStringValueParser::new(),
        help = tr("在指定主机上执行，其名下的主机写作 A>B；相对路径从其主目录起算")
    )]
    pub at_host: Option<String>,
}

#[derive(Subcommand)]
pub enum Cmd {
    #[command(about = tr("常驻进程状态"))]
    Status,
    #[command(subcommand, about = tr("启动、停止、重启、更新常驻进程"))]
    Daemon(DaemonCmd),
    #[command(subcommand, about = tr("开机时启动常驻进程"))]
    Autostart(AutostartCmd),
    #[command(subcommand, about = tr("此主机的代理"))]
    Proxy(ProxyCmd),
    #[command(subcommand, about = tr("网页访问：在浏览器中使用此主机的 Kuai"))]
    Web(WebCmd),
    #[command(subcommand, about = tr("AI 工作时阻止此主机睡眠"))]
    Awake(AwakeCmd),
    #[command(subcommand, about = tr("在 Windows 通知区显示图标"))]
    Tray(TrayCmd),
    #[command(subcommand, about = tr("休眠闲置的 AI 会话"))]
    Sleep(SleepCmd),
    #[command(subcommand, about = tr("新建会话开的工作树：仓库的设置、列出、删除"))]
    Worktree(WorktreeCmd),
    #[command(about = tr("程序和数据文件的位置"))]
    Paths,
    #[command(about = tr("常驻进程日志"))]
    Log(LogArgs),
    #[command(about = tr("订阅额度"))]
    Quota(QuotaArgs),
    #[command(about = tr("此主机的系统、CPU、内存、磁盘、网络、显卡、进程"))]
    System(SystemArgs),
    #[command(about = tr("此主机上 AI 程序的版本和登录状态"))]
    Programs(ProgramsArgs),
    #[command(about = tr("程序在此主机上可用的模型和权限模式"))]
    Models(ModelsArgs),
    #[command(subcommand, about = tr("一次性问答（生成提交说明等）使用的程序和模型"))]
    Oneshot(OneshotCmd),
    #[command(about = tr("直接调用接口"))]
    Api(ApiArgs),
    #[command(about = tr("版本"))]
    Version,
    #[command(about = tr("显示命令帮助"))]
    Help {
        #[arg(value_name = trc("参数名", "命令"), help = tr("如 session send"))]
        command: Vec<String>,
    },
    #[command(about = tr("生成命令补全脚本"))]
    Completion {
        #[arg(value_enum, value_name = trc("参数名", "shell"))]
        shell: clap_complete::Shell,
    },
    /// 生成 man 页（发布时用）
    #[command(hide = true)]
    Man {
        #[arg(long, value_name = trc("参数名", "目录"))]
        out: Option<PathBuf>,
    },

    #[command(subcommand, about = tr("会话：终端、SSH、对话"))]
    Session(SessionCmd),
    #[command(subcommand, about = tr("归档"))]
    Archive(ArchiveCmd),

    #[command(subcommand, about = tr("仓库列表"))]
    Repo(RepoCmd),
    #[command(subcommand, about = tr("工作区"))]
    Workspace(WorkspaceCmd),
    #[command(subcommand, about = tr("新建终端的预设"))]
    Preset(PresetCmd),
    #[command(subcommand, about = tr("主机菜单中的主机"))]
    Host(HostCmd),
    #[command(subcommand, about = tr("SSH：主机、分组、密码、端口转发、快捷命令、密钥"))]
    Ssh(SshCmd),
    #[command(subcommand, about = tr("定时任务"))]
    Task(TaskCmd),
    #[command(subcommand, about = tr("文件"))]
    Fs(FsCmd),
    #[command(subcommand, about = tr("发送到终端的文件"))]
    Drop(DropCmd),
    #[command(subcommand, about = tr("技能：安装一次，各 AI 程序都能使用"))]
    Skill(SkillCmd),
    #[command(subcommand, about = tr("来源：从哪里查找插件、技能和 MCP 服务"))]
    Source(SourceCmd),
    #[command(about = tr("各 AI 程序共用的项目记忆"))]
    Memory(MemoryArgs),
    #[command(subcommand, about = tr("插件：安装、启用，选择各 AI 程序由谁提供"))]
    Plugin(PluginCmd),
    #[command(subcommand, about = tr("通知渠道：会话等待确认、定时任务未能运行时发送到 Webhook、Telegram 等"))]
    Notify(NotifyCmd),
    #[command(subcommand, about = tr("托管平台：GitHub、GitLab 等，查看和创建合并请求"))]
    Forge(ForgeCmd),
    #[command(subcommand, about = tr("MCP 服务：添加一次，由 Kuai 启动的各 AI 程序都能使用"))]
    Mcp(McpCmd),
    #[command(subcommand, about = tr("同步：各台主机的 SSH 主机、插件、预设、通知、托管平台保持一致"))]
    Sync(SyncCmd),
}

/// 同步的几类。
#[derive(Clone, Copy, ValueEnum)]
pub enum ClassArg {
    Hosts,
    Ssh,
    Plugins,
    Presets,
    Notify,
    Forges,
    Mcp,
    Skills,
    Memory,
    Look,
}

impl From<ClassArg> for fr_core::ledger::Class {
    fn from(arg: ClassArg) -> Self {
        match arg {
            ClassArg::Hosts => Self::Hosts,
            ClassArg::Ssh => Self::Ssh,
            ClassArg::Plugins => Self::Plugins,
            ClassArg::Presets => Self::Presets,
            ClassArg::Notify => Self::Notify,
            ClassArg::Forges => Self::Forges,
            ClassArg::Mcp => Self::Mcp,
            ClassArg::Skills => Self::Skills,
            ClassArg::Memory => Self::Memory,
            ClassArg::Look => Self::Look,
        }
    }
}

#[derive(Subcommand)]
pub enum SyncCmd {
    #[command(about = tr("查看各台主机、各类内容的同步状态"))]
    Status,
    #[command(about = tr("立即同步"))]
    Now,
    #[command(about = tr("开启一类内容的同步"))]
    On {
        #[arg(value_name = trc("参数名", "类别"))]
        class: ClassArg,
        #[arg(value_name = trc("参数名", "主机"), help = tr("名称或机器标识。省略时为全部主机"))]
        host: Option<String>,
    },
    #[command(about = tr("关闭一类内容的同步。已有的内容保留"))]
    Off {
        #[arg(value_name = trc("参数名", "类别"))]
        class: ClassArg,
        #[arg(value_name = trc("参数名", "主机"), help = tr("名称或机器标识。省略时为全部主机"))]
        host: Option<String>,
    },
    #[command(about = tr("列出与其他主机不同的内容：等待采用、未能同步、不参与同步"))]
    Pending,
    #[command(about = tr("采用其他主机上的更改"))]
    Adopt {
        #[arg(required = true, value_name = trc("参数名", "编号"), help = tr("- 表示从标准输入读取"))]
        items: Vec<String>,
    },
    #[command(about = tr("不采用更改，各台主机改回此主机的内容"))]
    Restore {
        #[arg(required = true, value_name = trc("参数名", "编号"), help = tr("- 表示从标准输入读取"))]
        items: Vec<String>,
    },
    #[command(about = tr("不再同步某项，此主机使用自己的"))]
    Leave {
        #[arg(required = true, value_name = trc("参数名", "编号"), help = tr("- 表示从标准输入读取"))]
        items: Vec<String>,
    },
    #[command(about = tr("恢复同步某项，此主机换成其他主机上的"))]
    Join {
        #[arg(required = true, value_name = trc("参数名", "编号"), help = tr("- 表示从标准输入读取"))]
        items: Vec<String>,
        #[arg(long, help = tr("其他主机换成此主机的"))]
        mine: bool,
    },
    #[command(about = tr("重试未能同步的内容"))]
    Retry {
        #[arg(required = true, value_name = trc("参数名", "编号"), help = tr("- 表示从标准输入读取"))]
        items: Vec<String>,
    },
    #[command(about = tr("直接采用某台主机的更改。未直接连接过的须核对设备码"))]
    Trust {
        #[arg(value_name = trc("参数名", "主机"), help = tr("名称或机器标识"))]
        host: String,
        #[arg(long, value_name = trc("参数名", "设备码"), help = tr("此主机未直接连接过的主机须填写，在那台主机上运行 kuai sync status 查看"))]
        code: Option<String>,
    },
    #[command(about = tr("不直接采用某台主机的更改，需逐项确认"))]
    Untrust {
        #[arg(value_name = trc("参数名", "主机"), help = tr("名称或机器标识"))]
        host: String,
    },
    #[command(about = tr("从同步中移除不再使用的主机"))]
    Forget {
        #[arg(value_name = trc("参数名", "主机"), help = tr("名称或机器标识"))]
        host: String,
    },
}

#[derive(Subcommand)]
pub enum ForgeCmd {
    #[command(about = tr("列出仓库用到的托管平台"))]
    List {
        #[arg(long, help = tr("逐个测试登录"))]
        check: bool,
    },
    #[command(about = tr("列出可指定的平台及各自要填的项"))]
    Types,
    #[command(about = tr("指定主机名使用的平台，填写令牌"))]
    Set {
        #[arg(value_name = trc("参数名", "主机名"), help = tr("如 git.example.com，有端口时一并写上"))]
        host: String,
        #[arg(value_name = trc("参数名", "名称=值"), help = tr("要改的项；「名称=」清除，密码只写名称，随后输入"))]
        values: Vec<String>,
        #[arg(long, value_name = trc("参数名", "平台"), help = tr("编号见 kuai forge types；不写则不变"))]
        forge: Option<String>,
    },
    #[command(about = tr("删除对主机名的设置"))]
    Delete {
        #[arg(value_name = trc("参数名", "主机名"))]
        host: String,
    },
    #[command(about = tr("测试登录"))]
    Test {
        #[arg(value_name = trc("参数名", "主机名"))]
        host: String,
    },
    #[command(about = tr("列出合并请求"))]
    Requests {
        #[command(flatten)]
        at: ForgeRepo,
        #[arg(long, value_name = trc("参数名", "分支"), help = tr("仅列出此来源分支的"))]
        branch: Option<String>,
        #[arg(long, value_enum, default_value = "open", value_name = trc("参数名", "状态"))]
        state: RequestStateArg,
        #[arg(long, default_value_t = 0, hide_default_value = true, value_name = trc("参数名", "数量"), help = tr("每页数量，默认 20"))]
        limit: usize,
        #[arg(long, value_name = trc("参数名", "页"), help = tr("从此页继续"))]
        page: Option<String>,
        #[arg(long, help = tr("立即读取；默认使用一分钟内的结果"))]
        refresh: bool,
    },
    #[command(about = tr("列出提交的检查"))]
    Checks {
        #[arg(value_name = trc("参数名", "提交"), help = tr("默认为 HEAD"))]
        commits: Vec<String>,
        #[command(flatten)]
        at: ForgeRepo,
        #[arg(long, help = tr("立即读取；默认使用一分钟内的结果"))]
        refresh: bool,
    },
    #[command(about = tr("创建合并请求；来源分支须已推送"))]
    Create {
        #[command(flatten)]
        at: ForgeRepo,
        #[arg(long, value_name = trc("参数名", "文字"), allow_hyphen_values = true, help = tr("默认为提交说明的首行；有多个提交时为分支名"))]
        title: Option<String>,
        #[arg(long, value_name = trc("参数名", "文字"), allow_hyphen_values = true, help = tr("描述；- 表示从标准输入读取"))]
        body: Option<String>,
        #[arg(long, value_name = trc("参数名", "分支"), help = tr("来源分支，默认为当前分支"))]
        source: Option<String>,
        #[arg(long, value_name = trc("参数名", "分支"), help = tr("目标分支，默认为远程的默认分支"))]
        target: Option<String>,
        #[arg(long, help = tr("创建为草稿"))]
        draft: bool,
    },
}

#[derive(Args)]
pub struct ForgeRepo {
    #[arg(long, value_name = trc("参数名", "仓库"), help = tr("仓库的路径或名称；默认为当前目录"))]
    pub repo: Option<String>,
    #[arg(long, value_name = trc("参数名", "远程"), help = tr("默认为当前分支的上游所在的远程"))]
    pub remote: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum RequestStateArg {
    #[value(help = trc("合并请求", "打开"))]
    Open,
    #[value(help = tr("已合并"))]
    Merged,
    #[value(help = trc("合并请求", "已关闭"))]
    Closed,
    #[value(help = tr("全部"))]
    All,
}

#[derive(Subcommand)]
pub enum McpCmd {
    #[command(about = tr("列出 MCP 服务"))]
    List,
    #[command(about = tr("添加 MCP 服务"))]
    Add {
        #[arg(long, value_name = trc("参数名", "名称"))]
        name: Option<String>,
        #[arg(long, value_name = trc("参数名", "名称=值"), help = tr("环境变量，可多次使用；密钥只写名称，随后输入"))]
        env: Vec<String>,
        #[arg(long, value_name = trc("参数名", "名称=值"), help = tr("请求头，可多次使用；密钥只写名称，随后输入"))]
        header: Vec<String>,
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true, value_name = trc("参数名", "网址或命令"), help = tr("如 https://example.com/mcp、npx -y some-mcp，或一段 JSON 配置"))]
        what: Vec<String>,
    },
    #[command(about = tr("由 Kuai 管理各程序自行配置的 MCP 服务"))]
    Adopt {
        #[arg(required = true, value_name = trc("参数名", "名称"))]
        names: Vec<String>,
        #[arg(long, value_name = trc("参数名", "程序"), help = tr("几个程序都配置了同名服务时，指定用哪一个的"))]
        from: Option<String>,
        #[arg(long = "move", conflicts_with = "stay", help = tr("移到 Kuai：可编辑、停用和同步，从原配置中移除并备份"))]
        moved: bool,
        #[arg(long, help = tr("留在原处：配置仍由原来的程序维护"))]
        stay: bool,
    },
    #[command(about = tr("删除 MCP 服务"))]
    Remove {
        #[arg(value_name = trc("参数名", "编号"))]
        id: String,
    },
    #[command(about = tr("让一个 AI 程序使用"))]
    On {
        #[arg(value_name = trc("参数名", "编号"))]
        id: String,
        #[arg(value_name = trc("参数名", "程序"))]
        program: String,
    },
    #[command(about = tr("不让一个 AI 程序使用"))]
    Off {
        #[arg(value_name = trc("参数名", "编号"))]
        id: String,
        #[arg(value_name = trc("参数名", "程序"))]
        program: String,
    },
    #[command(about = tr("检查连接，列出工具；不写编号检查全部"))]
    Check {
        #[arg(value_name = trc("参数名", "编号"))]
        ids: Vec<String>,
    },
    #[command(about = tr("在浏览器中登录 MCP 服务，各程序共用"))]
    Login {
        #[arg(value_name = trc("参数名", "编号"))]
        id: String,
        #[arg(long, value_name = trc("参数名", "编号"), help = tr("在服务网站上登记的客户端 ID，仅在要求登记时需要"))]
        client_id: Option<String>,
        #[arg(long, requires = "client_id", help = tr("该客户端有密钥，随后输入"))]
        client_secret: bool,
    },
    #[command(about = tr("退出登录 MCP 服务"))]
    Logout {
        #[arg(value_name = trc("参数名", "编号"))]
        id: String,
    },
    #[command(about = tr("在各个来源中搜索 MCP 服务"))]
    Search {
        #[arg(required = true, value_name = trc("参数名", "关键词"))]
        words: Vec<String>,
    },
    // 写进各家程序配置里的
    #[command(hide = true)]
    Run {
        id: String,
        #[arg(long)]
        ticket: Option<std::path::PathBuf>,
    },
}

#[derive(Subcommand)]
pub enum NotifyCmd {
    #[command(about = tr("列出通知渠道"))]
    List,
    #[command(about = tr("列出可添加的种类及各自要填的项"))]
    Types,
    #[command(about = tr("列出通知类型"))]
    Kinds,
    #[command(about = tr("添加通知渠道"))]
    Add {
        #[arg(value_name = trc("参数名", "种类"), help = tr("如 webhook、telegram"))]
        channel: String,
        #[arg(value_name = trc("参数名", "名称=值"), help = tr("要填的项，如 url=https://example.com/hook；密码只写名称，随后输入"))]
        values: Vec<String>,
        #[arg(long, value_name = trc("参数名", "名称"))]
        name: Option<String>,
        #[arg(long, value_name = trc("参数名", "类别"), help = tr("发送哪几类，逗号分隔，编号见 kuai notify kinds；all 为全部"))]
        on: Option<String>,
    },
    #[command(about = tr("修改通知渠道"))]
    Set {
        #[arg(value_name = trc("参数名", "编号"))]
        id: String,
        #[arg(value_name = trc("参数名", "名称=值"), help = tr("要改的项；「名称=」清除，密码只写名称，随后输入"))]
        values: Vec<String>,
        #[arg(long, value_name = trc("参数名", "名称"))]
        name: Option<String>,
        #[arg(long, value_name = trc("参数名", "类别"))]
        on: Option<String>,
        #[arg(long, conflicts_with = "disable", help = tr("启用"))]
        enable: bool,
        #[arg(long, help = tr("停用"))]
        disable: bool,
    },
    #[command(about = tr("删除通知渠道"))]
    Remove {
        #[arg(value_name = trc("参数名", "编号"))]
        id: String,
    },
    #[command(about = tr("发送一条测试通知"))]
    Test {
        #[arg(value_name = trc("参数名", "编号"))]
        id: String,
    },
}

/// `kuai plugin run` 对着的对象。
#[derive(Args)]
pub struct RunOn {
    #[arg(long, value_name = trc("参数名", "会话"), help = tr("对这个会话：编号"))]
    pub session: Option<String>,
    #[arg(long, value_name = trc("参数名", "路径"), help = tr("对这个文件，可加「:行号」；同时指定 --session 则如同点击会话中的这个路径"))]
    pub file: Option<String>,
    #[arg(long, value_name = trc("参数名", "路径"), conflicts_with_all = ["session", "file"], help = tr("对这个仓库"))]
    pub repo: Option<String>,
    #[arg(long, value_name = trc("参数名", "提交"), conflicts_with_all = ["session", "file"], help = tr("对这个提交；仓库用 --repo 指定，默认为当前目录"))]
    pub commit: Option<String>,
    #[arg(long, value_name = trc("参数名", "分支"), conflicts_with_all = ["session", "file", "commit"], help = tr("对这个分支，远程分支写成「远程/分支」；仓库用 --repo 指定，默认为当前目录"))]
    pub branch: Option<String>,
    #[arg(long, value_name = trc("参数名", "编号"), requires = "session", conflicts_with = "file", help = tr("对会话中的这条消息（编号见 kuai session capture --json）"))]
    pub message: Option<String>,
    #[arg(long, value_name = trc("参数名", "网址"), requires = "session", conflicts_with_all = ["file", "message"], help = tr("对会话中的这个网址"))]
    pub link: Option<String>,
    #[arg(long, value_name = trc("参数名", "文字"), requires = "session", conflicts_with_all = ["file", "message", "link"], help = tr("如同在会话的输入框中输入此命令，后接这段文字"))]
    pub input: Option<String>,
    #[arg(long, conflicts_with_all = ["session", "file", "repo", "commit", "branch"], help = tr("不对任何对象，如同在快速打开中运行"))]
    pub app: bool,
}

#[derive(Subcommand)]
pub enum PluginCmd {
    #[command(about = tr("列出插件"))]
    List,
    #[command(about = tr("查看插件：提供哪些功能、正在使用的项目；未安装的显示插件库中的介绍"))]
    Show {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
        #[arg(long, value_name = trc("参数名", "来源"), help = tr("查看此来源中的"))]
        source: Option<String>,
    },
    #[command(about = tr("列出各 AI 程序的各组由哪个插件提供"))]
    Programs,
    #[command(about = tr("在插件库中搜索；不写则列出全部"))]
    Search {
        #[arg(value_name = trc("参数名", "文字"))]
        query: Vec<String>,
        #[arg(long, value_name = trc("参数名", "来源"), help = tr("只列出此来源中的"))]
        source: Option<String>,
        #[arg(long, help = tr("立即更新插件库；默认每天更新一次"))]
        refresh: bool,
    },
    #[command(subcommand, about = tr("来源，同 kuai source"))]
    Source(SourceCmd),
    #[command(about = tr("安装插件；安装后需启用"))]
    Add {
        #[arg(required = true, value_name = trc("参数名", "来源"), help = tr("插件库中的名称、此主机上的目录（当前目录中的写成 ./名称）或 git 地址；可写多个，- 表示从标准输入读取"))]
        what: Vec<String>,
        #[arg(long, value_name = trc("参数名", "来源"), help = tr("安装此来源中的；默认优先使用 Kuai 官方的"))]
        source: Option<String>,
    },
    #[command(about = tr("按安装时的来源更新；文件有更改时需重新启用"))]
    Update {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
    },
    #[command(about = tr("卸载"))]
    Remove {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
        #[arg(long, help = tr("同时删除它保存的数据"))]
        data: bool,
    },
    #[command(about = tr("确认并启用；启用后其代码以您的身份在此主机上运行"))]
    Enable {
        #[arg(required = true, value_name = trc("参数名", "名称"), help = tr("可写多个，- 表示从标准输入读取"))]
        names: Vec<String>,
    },
    #[command(about = tr("停用"))]
    Disable {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
    },
    #[command(about = tr("检查各插件的来源是否有新版本"))]
    Outdated,
    #[command(about = tr("列出插件提供的命令"))]
    Commands {
        #[arg(value_name = trc("参数名", "位置"), help = tr("只列出该位置的命令：session、file、repo、commit、branch、message、link、input、app"))]
        place: Option<String>,
    },
    #[command(about = tr("列出插件提供的接入方式"))]
    Reaches,
    #[command(about = tr("列出插件提供的连接方式"))]
    Connects,
    #[command(about = tr("列出插件提供的密钥来源，或来源中的条目"))]
    Secrets {
        #[arg(value_name = trc("参数名", "来源"), help = tr("写成「插件名/来源」；不写则列出全部"))]
        source: Option<String>,
        #[arg(value_name = trc("参数名", "文字"), requires = "source", help = tr("只列出匹配的条目"))]
        query: Option<String>,
    },
    #[command(about = tr("运行插件提供的命令"))]
    Run {
        #[arg(value_name = trc("参数名", "命令"), help = tr("写成「插件名/命令」（见 kuai plugin commands）"))]
        command: String,
        #[command(flatten)]
        on: RunOn,
        #[arg(long, value_name = trc("参数名", "名称=值"), help = tr("预先回答插件的提问，可重复使用"))]
        answer: Vec<String>,
    },
    #[command(about = tr("打开插件的页面或面板，以文字显示其内容"))]
    View {
        #[arg(value_name = trc("参数名", "页面"), help = tr("写成「插件名/编号」（见 kuai plugin show）"))]
        key: String,
        #[arg(long, value_name = trc("参数名", "会话"), help = tr("面板所属的会话：编号或名称"))]
        session: Option<String>,
        #[arg(long, value_name = trc("参数名", "编号"), help = tr("选择左栏中的一项"))]
        select: Option<String>,
        #[arg(long, value_name = trc("参数名", "编号"), help = tr("点击按钮或提交表单"))]
        action: Option<String>,
        #[arg(long, value_name = trc("参数名", "编号"), requires = "action", help = tr("按钮所在的表格行"))]
        item: Option<String>,
        #[arg(long = "value", value_name = trc("参数名", "名称=值"), requires = "action", help = tr("表单中填写的值，可重复使用"))]
        values: Vec<String>,
        #[arg(long, help = tr("保持打开，持续输出变化"))]
        watch: bool,
        #[arg(long, value_name = trc("参数名", "名称=值"), help = tr("预先回答插件的提问，可重复使用"))]
        answer: Vec<String>,
    },
    #[command(about = tr("列出插件在一段文字中识别的链接，以及点击后的操作"))]
    Links {
        #[arg(value_name = trc("参数名", "文字"))]
        text: String,
        #[arg(long, value_name = trc("参数名", "程序"), help = tr("按此 AI 程序的会话识别，如 claude、codex"))]
        program: Option<String>,
        #[arg(long, value_name = trc("参数名", "路径"), help = tr("所在的仓库；默认为当前目录"))]
        repo: Option<String>,
        #[arg(long, help = tr("运行点击后的操作：文字中只能有一个链接"))]
        open: bool,
        #[arg(long, value_name = trc("参数名", "名称=值"), requires = "open", help = tr("预先回答插件的提问，可重复使用"))]
        answer: Vec<String>,
    },
    #[command(about = tr("列出插件为输入框中的 @ 提供的候选"))]
    Mention {
        #[arg(value_name = trc("参数名", "文字"), help = tr("@ 之后的内容"))]
        query: String,
        #[arg(long, value_name = trc("参数名", "路径"), help = tr("所在的目录；默认为当前目录"))]
        cwd: Option<String>,
        #[arg(long, value_name = trc("参数名", "会话"), conflicts_with = "cwd", help = tr("在此会话中：编号"))]
        session: Option<String>,
        #[arg(long, value_name = trc("参数名", "条数"), help = tr("每种最多几条"))]
        limit: Option<usize>,
    },
    #[command(about = tr("列出字段的可选值，由插件提供"))]
    Options {
        #[arg(value_name = trc("参数名", "名称"), help = tr("插件名称"))]
        name: String,
        #[arg(value_name = trc("参数名", "对象"), help = tr("写成「种类/编号」；插件自己的设置写 setting"))]
        of: String,
        #[arg(value_name = trc("参数名", "字段"))]
        field: String,
        #[arg(value_name = trc("参数名", "文字"), help = tr("只列出匹配的值"))]
        query: Option<String>,
        #[arg(long = "with", value_name = trc("参数名", "名称=值"), help = tr("其他字段的值，可重复使用"))]
        with: Vec<String>,
    },
    #[command(about = tr("查看或填写插件的设置"))]
    Config {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
        #[arg(value_name = trc("参数名", "名称=值"), help = tr("不写则列出各项；「名称=」清除，密码只写名称，随后输入"))]
        values: Vec<String>,
    },
    #[command(about = tr("列出插件提供的主机来源及其主机，或填写来源的设置"))]
    Hosts {
        #[arg(value_name = trc("参数名", "来源"), help = tr("写成「插件名/来源」；不写则列出全部"))]
        source: Option<String>,
        #[arg(value_name = trc("参数名", "名称=值"), requires = "source", help = tr("来源的设置；不写则不修改，「名称=」清除，密码只写名称，随后输入"))]
        values: Vec<String>,
        #[arg(long, value_name = tr("用户名"), requires = "source", help = tr("默认用户名；空文本表示清除"))]
        user: Option<String>,
        #[arg(long, value_name = trc("参数名", "密钥"), requires = "source", help = tr("默认密钥的编号或名称；空文本表示清除"))]
        key: Option<String>,
    },
    #[command(about = tr("将插件复制到其他主机；复制后需在该主机上启用"))]
    Copy {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
        #[arg(long, value_name = trc("参数名", "主机"), help = tr("目标主机的编号或名称"))]
        to: String,
    },
    #[command(about = tr("指定 AI 程序由哪个插件提供、某种文件由哪个插件打开"))]
    Use {
        #[arg(value_name = trc("参数名", "程序或扩展名"), help = tr("程序如 claude、codex，扩展名以点开头，如 .docx"))]
        program: String,
        #[arg(value_name = trc("参数名", "插件"), help = tr("插件名称；auto 表示自动选择"))]
        plugin: String,
        #[arg(long, value_name = trc("参数名", "组"), help = tr("只指定一个组：session、screen、quota"))]
        group: Option<String>,
    },
    #[command(about = tr("在目录中生成一个可以运行的插件，名称取目录名"))]
    New {
        #[arg(value_name = trc("参数名", "目录"))]
        dir: String,
        #[arg(long, value_enum, default_value = "js", value_name = trc("参数名", "语言"), help = tr("使用的编程语言"))]
        lang: LangArg,
    },
    #[command(about = tr("检查目录中的插件：清单、能否启动和握手，用 samples 中的样本核对识别结果"))]
    Check {
        #[arg(value_name = trc("参数名", "目录"), help = tr("插件的目录，或来源的仓库：逐个检查其中的插件"))]
        dir: String,
    },
    #[command(about = tr("启动目录中的插件，向其发送请求并输出回答"))]
    Call {
        #[arg(value_name = trc("参数名", "目录"))]
        dir: String,
        #[arg(required_unless_present = "wait", value_name = tr("方法 [参数]"), help = tr("如 command.run '{\"command\": \"login\"}'；参数为 JSON，写 - 从标准输入读取。可写多组，依次发送"))]
        calls: Vec<String>,
        #[arg(long, value_name = trc("参数名", "名称=值"), help = tr("插件的设置，可重复使用；不写则用默认值"))]
        set: Vec<String>,
        #[arg(long, value_name = trc("参数名", "时长"), help = tr("发送后继续接收插件的消息，如 30s"))]
        wait: Option<String>,
        #[arg(long, value_name = trc("参数名", "名称=值"), help = tr("预先回答插件的提问，可重复使用"))]
        answer: Vec<String>,
    },
    #[command(about = tr("开发模式：直接运行目录中的代码，无需确认，文件更改后自动重新启动"))]
    Dev {
        #[arg(value_name = trc("参数名", "目录"))]
        dir: String,
    },
    #[command(about = tr("查看插件的日志：收发的消息和标准错误输出"))]
    Log {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
        #[arg(short = 'f', long, help = tr("持续输出新的消息"))]
        follow: bool,
        #[arg(short = 'n', long, value_name = "N", help = tr("仅显示最近几条"))]
        tail: Option<usize>,
    },
    #[command(about = tr("将终端当前的画面录成样本，保存到插件目录的 samples 中"))]
    Record {
        #[arg(value_name = trc("参数名", "会话"), help = tr("编号或名称"))]
        session: String,
        #[arg(value_name = trc("参数名", "目录"), help = tr("插件的目录"))]
        dir: String,
        #[arg(value_name = trc("参数名", "样本"), help = tr("样本的名称，如 idle、ask-command"))]
        sample: String,
        #[arg(long, value_name = trc("参数名", "说明"), help = tr("这一屏是什么情形"))]
        about: Option<String>,
        #[arg(long, help = tr("覆盖同名的样本"))]
        force: bool,
    },
}

// ---------- 来源 ----------

#[derive(Subcommand)]
pub enum SourceCmd {
    #[command(about = tr("列出来源"))]
    List {
        #[arg(long, help = tr("重新读取各个来源"))]
        refresh: bool,
    },
    #[command(about = tr("添加来源；Kuai 不审查第三方内容"))]
    Add {
        #[arg(value_name = trc("参数名", "地址"), help = tr("Git 仓库（GitHub 上的可写成 所有者/仓库）、MCP 目录、发布技能的网站，或此主机上的文件夹"))]
        url: String,
        #[arg(long, value_name = trc("参数名", "名称"), help = tr("需要的请求头，随后输入它的值"))]
        header: Option<String>,
        #[arg(long, help = tr("自动加入以后新增的技能"))]
        auto: bool,
    },
    #[command(about = tr("移除来源；从中安装的继续可用，不再检查更新"))]
    Remove {
        #[arg(value_name = trc("参数名", "来源"), help = tr("名称或地址"))]
        source: String,
        #[arg(long, help = tr("同时删除从中安装的技能"))]
        skills: bool,
    },
}

// ---------- 常驻进程 ----------

#[derive(Subcommand)]
pub enum DaemonCmd {
    #[command(about = tr("启动常驻进程"))]
    Start,
    #[command(about = tr("关闭常驻进程，结束全部会话；再次启动前一直关闭"))]
    Stop,
    #[command(about = tr("重启常驻进程，保留会话"))]
    Restart,
    #[command(about = tr("使用此程序替换常驻进程，保留会话"))]
    Upgrade {
        #[arg(long, value_name = trc("参数名", "文件"), help = tr("使用此文件中的 kuaid"))]
        from: Option<PathBuf>,
    },
    #[command(
        subcommand,
        about = tr("Windows 密码：主机无人登录时，常驻进程使用它读取凭据管理器")
    )]
    Password(PasswordCmd),
}

#[derive(Subcommand)]
pub enum PasswordCmd {
    #[command(about = tr("Windows 密码的状态"))]
    Status,
    #[command(about = tr("保存 Windows 密码，由任务计划程序保存"))]
    Set {
        #[arg(long, help = tr("从标准输入读取密码"))]
        stdin: bool,
    },
    #[command(about = tr("清除 Windows 密码"))]
    Clear,
}

#[derive(Subcommand)]
pub enum AutostartCmd {
    #[command(about = tr("开机时启动的状态"))]
    Status,
    #[command(about = tr("开启开机时启动"))]
    Enable,
    #[command(about = tr("关闭开机时启动"))]
    Disable,
}

#[derive(Subcommand)]
pub enum AwakeCmd {
    #[command(about = tr("开关和当前情况"))]
    Status,
    #[command(about = tr("开启：有会话正在工作时阻止此主机睡眠"))]
    Enable,
    #[command(about = tr("关闭：不再阻止睡眠"))]
    Disable,
}

#[derive(Subcommand)]
pub enum TrayCmd {
    #[command(about = tr("是否显示"))]
    Status,
    #[command(about = tr("显示图标：查看运行情况，重启、关闭常驻进程"))]
    Enable,
    #[command(about = tr("不显示图标"))]
    Disable,
}

#[derive(Subcommand)]
pub enum SleepCmd {
    #[command(about = tr("开关和闲置时长"))]
    Status,
    #[command(about = tr("开启：AI 会话闲置后结束程序，点击「继续」或发送消息时恢复"))]
    Enable {
        #[arg(
            long,
            value_name = trc("参数名", "分钟"),
            value_parser = clap::value_parser!(u32).range(1..=i64::from(fr_core::store::SLEEP_AFTER_MAX)),
            help = tr("闲置多少分钟后休眠")
        )]
        after: Option<u32>,
    },
    #[command(about = tr("关闭：不再休眠"))]
    Disable,
}

#[derive(Subcommand)]
pub enum WebCmd {
    #[command(about = tr("网页访问的状态、已登录的浏览器"))]
    Status,
    #[command(about = tr("开启：仅监听此主机，使用此账号的密码登录"))]
    Enable {
        #[arg(long, value_name = trc("参数名", "端口"), help = tr("默认 5824"))]
        port: Option<u16>,
        #[arg(
            long,
            value_name = trc("参数名", "地址"),
            help = tr("经反向代理访问时的外部地址，例如 https://kuai.example.com")
        )]
        origin: Option<String>,
    },
    #[command(about = tr("关闭，已连接的浏览器断开"))]
    Disable,
    #[command(about = tr("生成登录码：仅可使用一次，10 分钟后失效"))]
    Login,
    #[command(about = tr("移除已登录的浏览器"))]
    Revoke {
        #[arg(value_name = trc("参数名", "浏览器"), help = tr("编号，或唯一的名称"))]
        browser: String,
    },
}

#[derive(Subcommand)]
pub enum OneshotCmd {
    #[command(about = tr("支持的程序和当前使用的程序"))]
    Status,
    #[command(about = tr("指定程序和模型"))]
    Set {
        #[arg(value_name = trc("参数名", "程序"), help = tr("claude、codex、opencode 等，或预设的编号、名称"))]
        program: String,
        #[arg(long, value_name = trc("参数名", "模型"), help = tr("省略时使用程序的默认模型；可用的见 kuai models"))]
        model: Option<String>,
        #[arg(long, value_name = trc("参数名", "深度"), help = tr("思考深度，省略时为 low"))]
        effort: Option<String>,
        #[arg(long, value_name = trc("参数名", "速度"), help = tr("速度档；可用的见 kuai models，default 为标准"))]
        tier: Option<String>,
    },
    #[command(about = tr("取消指定，优先使用默认预设中的程序"))]
    Clear,
}

#[derive(Subcommand)]
pub enum ProxyCmd {
    #[command(about = tr("代理的地址和状态"))]
    Status,
    #[command(about = tr("设置代理，对新建的会话生效"))]
    Set {
        #[arg(value_name = trc("参数名", "地址"), help = tr("例如 http://127.0.0.1:7890"))]
        address: String,
    },
    #[command(about = tr("清除代理"))]
    Clear,
    #[command(about = tr("设置 OpenCode 是否以 --standalone 启动，设有代理时生效"))]
    Opencode {
        #[arg(value_name = "yes|no")]
        on: Toggle,
    },
}

#[derive(Args)]
pub struct LogArgs {
    #[arg(short, long, help = tr("持续输出新增日志"))]
    pub follow: bool,
    #[arg(short = 'n', long, value_name = "N", help = tr("末尾行数"))]
    pub tail: Option<usize>,
    #[arg(long, value_name = trc("参数名", "时间"), help = tr("仅显示指定时间之后的日志，例如 10m、2h、2026-12-07 09:00"))]
    pub since: Option<String>,
}

#[derive(Args)]
pub struct ProgramsArgs {
    #[arg(long, help = tr("重新读取，不使用缓存"))]
    pub refresh: bool,
}

#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct QuotaArgs {
    #[command(subcommand)]
    pub cmd: Option<QuotaCmd>,
    #[arg(long, value_name = trc("参数名", "程序"), help = tr("仅显示指定提供方"))]
    pub provider: Option<String>,
    #[arg(long, help = tr("重新读取，不使用缓存"))]
    pub refresh: bool,
}

#[derive(Subcommand)]
pub enum QuotaCmd {
    #[command(about = tr("开关和查询间隔"))]
    Status,
    #[command(about = tr("开启：定时查询各订阅的用量"))]
    Enable {
        #[arg(
            long,
            value_name = trc("参数名", "分钟"),
            value_parser = clap::value_parser!(u32).range(1..=i64::from(fr_core::store::QUOTA_EVERY_MAX)),
            help = tr("隔多少分钟查询一次")
        )]
        every: Option<u32>,
    },
    #[command(about = tr("关闭：不再查询，界面上也不显示"))]
    Disable,
    #[command(about = tr("额度重置后自动继续停下的会话；省略 on、off 时显示现状"))]
    AutoContinue {
        #[arg(value_enum, value_name = "on|off")]
        set: Option<OnOffArg>,
    },
    #[command(about = tr("使用一张重置卡，额度立即重置"))]
    Reset {
        #[arg(value_name = trc("参数名", "程序或预设"))]
        target: String,
    },
}

#[derive(Args)]
pub struct SystemArgs {
    #[arg(short, long, help = tr("持续更新"))]
    pub watch: bool,
    #[arg(long, help = tr("列出主机菜单中的全部主机"))]
    pub all: bool,
}

#[derive(Args)]
pub struct ModelsArgs {
    #[arg(value_name = trc("参数名", "程序"), help = tr("程序（claude、codex、pi 等）或预设的名称"))]
    pub program: String,
    #[arg(long, help = tr("重新读取，不使用缓存"))]
    pub refresh: bool,
}

#[derive(Args)]
pub struct ApiArgs {
    #[arg(value_name = trc("参数名", "方法"), help = tr("如 session.list"))]
    pub method: String,
    #[arg(value_name = "JSON", help = tr("参数；- 表示从标准输入读取"))]
    pub params: Option<String>,
    #[arg(long, value_name = trc("参数名", "文件"), help = tr("随请求发送的数据"))]
    pub input: Option<PathBuf>,
    #[arg(long, value_name = trc("参数名", "文件"), help = tr("将响应数据保存到指定文件"))]
    pub output: Option<PathBuf>,
}

// ---------- 会话 ----------

#[derive(Args)]
pub struct SessionSearch {
    #[arg(value_name = trc("参数名", "文字"), help = tr("要查找的文字，不区分大小写；仅查找发送的消息和回复"))]
    pub query: String,
    #[arg(long = "program", value_name = trc("参数名", "程序"), help = tr("仅搜索此程序的对话，如 claude、codex；可重复"))]
    pub programs: Vec<String>,
    #[arg(short = 'n', long, default_value_t = 20, value_name = "N", help = tr("最多列出的对话数"))]
    pub limit: usize,
    #[arg(long, value_name = trc("参数名", "位置"), help = tr("接着上次继续搜索（上次 --json 的 cursor）"))]
    pub cursor: Option<String>,
}

/// 会话的种类（终端、SSH、对话）不同，同一个动作对应的做法不同；只对一种有用的选项标明。
#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)] // 命令行参数，只建一次
pub enum SessionCmd {
    #[command(about = tr("列出会话"))]
    List(SessionList),
    #[command(about = tr("查看会话"))]
    Show(SessionTarget),
    #[command(about = tr("新建终端或对话会话"))]
    New(SessionNew),
    #[command(about = tr("截取终端画面或对话记录"))]
    Capture {
        #[command(flatten)]
        target: SessionTarget,
        #[arg(long, value_enum, value_name = trc("参数名", "区域"), help = tr("截取范围（仅终端）"))]
        area: Option<AreaArg>,
        #[arg(short = 'n', long, value_name = "N", help = tr("末尾行数；对话为最近的消息条数，默认 50"))]
        tail: Option<usize>,
        #[arg(long, help = tr("保留颜色等样式（仅终端）"))]
        ansi: bool,
        #[arg(long, help = tr("合并自动折行（仅终端）"))]
        join_wrapped: bool,
        #[arg(long, value_name = "N", help = tr("读第 N 条之前的，往前翻页（仅对话；--json 的 first 是下一页的 N）"))]
        before: Option<usize>,
    },
    #[command(about = tr("搜索此主机上各 AI 程序保存的全部对话"))]
    Search(SessionSearch),
    #[command(about = tr("列出新建终端时可选的 shell"))]
    Shells,
    #[command(about = tr("列出可用的运行环境（由插件提供）"))]
    Runners,
    #[command(about = tr("列出对话可导出的格式"))]
    Formats,
    #[command(about = tr("将对话导出为文件"))]
    Export {
        #[command(flatten)]
        target: SessionTarget,
        #[arg(long, value_name = trc("参数名", "格式"), help = tr("格式的编号（见 kuai session formats），默认 markdown"))]
        format: Option<String>,
        #[arg(short, long, value_name = trc("参数名", "文件"), help = tr("写入此文件；是目录时使用建议的文件名；不写则输出到标准输出"))]
        output: Option<PathBuf>,
    },
    #[command(about = tr("输入文字或发送对话消息"))]
    Send {
        #[command(flatten)]
        target: SessionTarget,
        #[arg(value_name = trc("参数名", "文字"), help = tr("要输入或发送的文字"))]
        text: Option<String>,
        #[arg(long, conflicts_with = "text", help = tr("从标准输入读取文字"))]
        stdin: bool,
        #[arg(long, help = tr("不使用粘贴模式（仅终端）"))]
        no_paste: bool,
        #[arg(long, help = tr("发送文字后按 Enter（仅终端）"))]
        enter: bool,
        #[arg(long, help = tr("等待结束后输出：对话为本轮的回复，终端为命令运行完后新增的内容"))]
        wait: bool,
        #[arg(long, requires = "wait", value_name = trc("参数名", "时长"), help = tr("最多等待多久，如 30s、10m；超时输出已有内容，退出码 1"))]
        timeout: Option<String>,
        #[arg(long, conflicts_with_all = ["wait", "enter", "no_paste", "current", "note"], help = tr("以当前会话的名义发送给另一个对话会话，不等待；对方答完后，回复自动送到当前会话"))]
        reply: bool,
        #[arg(long, conflicts_with_all = ["wait", "enter", "no_paste", "current"], help = tr("以当前会话的名义告知另一个对话会话，不需要回复"))]
        note: bool,
    },
    #[command(about = tr("向终端发送按键"))]
    Keys {
        #[command(flatten)]
        target: SessionTarget,
        #[arg(value_name = trc("参数名", "键名"), help = tr("如 Enter、Ctrl+C、Shift+Tab、F5、a"))]
        keys: Vec<String>,
    },
    #[command(about = tr("接入终端或持续输出对话回复"))]
    Attach {
        #[command(flatten)]
        target: SessionTarget,
        #[arg(long, help = tr("以只读模式接入"))]
        read_only: bool,
        #[arg(long, value_name = trc("参数名", "键"), help = tr("断开连接的按键，默认 Ctrl+]（仅终端）"))]
        detach_key: Option<String>,
    },
    #[command(about = tr("停止本轮对话"))]
    Cancel(SessionTarget),
    #[command(about = tr("立即发送排队中的消息"))]
    Push(SessionTarget),
    #[command(about = tr("重试启动失败的对话或未发送的首条消息"))]
    Restart(SessionTarget),
    #[command(about = tr("结束会话"))]
    Close {
        #[arg(required_unless_present = "current", value_name = trc("参数名", "会话"), help = tr("编号或名称；- 表示从标准输入读取"))]
        sessions: Vec<String>,
        #[arg(long, help = tr("当前会话（KUAI_TERM）"))]
        current: bool,
    },
    #[command(about = tr("重命名会话"))]
    Rename {
        #[command(flatten)]
        target: SessionTarget,
        #[arg(value_name = trc("参数名", "名称"), help = tr("省略时恢复默认名称"))]
        name: Option<String>,
    },
    #[command(about = tr("马上休眠 AI 会话：结束程序、留下会话，再输入即恢复"))]
    Sleep(SessionTarget),
    #[command(about = tr("恢复休眠的终端"))]
    Wake(SessionTarget),
    #[command(about = tr("标记会话不自动休眠"))]
    NoSleep {
        #[command(flatten)]
        target: SessionTarget,
        #[arg(long, help = tr("取消标记，恢复自动休眠"))]
        off: bool,
    },
    #[command(about = tr("额度重置后自动继续此会话"))]
    AutoContinue {
        #[command(flatten)]
        target: SessionTarget,
        #[arg(long, help = tr("不自动继续此会话"))]
        off: bool,
    },
    #[command(about = tr("归档后结束会话"))]
    Archive {
        #[command(flatten)]
        target: SessionTarget,
        #[arg(long, value_name = trc("参数名", "名称"), help = tr("归档名称"))]
        name: Option<String>,
    },
    #[command(about = tr("持续输出会话的变化"))]
    Events {
        #[arg(long, value_name = trc("参数名", "会话"), help = tr("仅显示指定会话的事件"))]
        target: Option<String>,
        #[arg(long, value_name = trc("参数名", "修订号"), help = tr("从指定修订号之后继续输出"))]
        since: Option<u64>,
    },
}

#[derive(Args)]
pub struct SessionList {
    #[arg(long, value_enum, value_name = trc("参数名", "种类"), help = tr("仅列出指定种类的会话"))]
    pub kind: Option<KindArg>,
    #[arg(long, value_name = trc("参数名", "仓库"), help = tr("仅列出指定仓库的会话"))]
    pub repo: Option<String>,
    #[arg(short, long, help = tr("有变化时重新列出"))]
    pub watch: bool,
}

/// `kuai plugin new --lang`
#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LangArg {
    #[value(help = "Node.js")]
    Js,
    #[value(help = "Python")]
    Python,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum KindArg {
    #[value(help = tr("终端"))]
    Terminal,
    #[value(help = tr("SSH 会话"))]
    Ssh,
    #[value(help = tr("对话会话"))]
    Chat,
}

/// 一个会话：编号、名字，或者 `--current`。
#[derive(Args)]
pub struct SessionTarget {
    #[arg(required_unless_present = "current", value_name = trc("参数名", "会话"), help = tr("编号或名称"))]
    pub session: Option<String>,
    #[arg(long, help = tr("当前会话（KUAI_TERM）"))]
    pub current: bool,
}

/// `session new`：默认新建终端；`--chat` 新建对话会话。
#[derive(Args)]
pub struct SessionNew {
    #[arg(long, value_name = trc("参数名", "程序"), help = tr("新建对话会话：程序（claude、codex、opencode 等）或预设的名称"))]
    pub chat: Option<String>,
    #[arg(value_name = trc("参数名", "文字"), help = tr("首条消息：对话，或以预设运行的 AI 程序"))]
    pub text: Option<String>,
    #[arg(last = true, value_name = trc("参数名", "命令"), conflicts_with = "chat", help = tr("在终端中运行的命令"))]
    pub command: Vec<String>,
    #[arg(long, value_name = trc("参数名", "目录"), help = tr("在此目录打开；默认为当前目录"))]
    pub cwd: Option<String>,
    #[arg(long, num_args = 0..=1, default_missing_value = "", value_name = trc("参数名", "预设"), conflicts_with = "chat", help = tr("运行此预设的命令；只写 --preset 时用默认预设。都不给只开 shell"))]
    pub preset: Option<String>,
    #[arg(long, value_name = trc("参数名", "名称"))]
    pub name: Option<String>,
    #[arg(long, value_name = "shell", help = tr("使用的 shell：编号（见 session shells）或程序路径"))]
    pub shell: Option<String>,
    #[arg(long, value_name = trc("参数名", "模型"), requires = "chat")]
    pub model: Option<String>,
    #[arg(long, value_name = trc("参数名", "深度"), requires = "chat", help = tr("思考深度"))]
    pub effort: Option<String>,
    #[arg(long, value_enum, value_name = trc("参数名", "模式"), requires = "chat", help = tr("权限模式；可用的和默认的见 kuai models"))]
    pub mode: Option<ModeArg>,
    #[arg(long, value_name = trc("参数名", "速度"), requires = "chat", help = tr("速度档；可用的见 kuai models，default 为标准"))]
    pub tier: Option<String>,
    #[arg(long, help = tr("新建后接入"))]
    pub attach: bool,
    #[arg(long, requires = "chat", conflicts_with = "attach", help = tr("等待首轮结束后输出回复（仅对话）"))]
    pub wait: bool,
    #[arg(long, requires = "wait", value_name = trc("参数名", "时长"), help = tr("最多等待多久，如 30s、10m；超时输出已有内容，退出码 1"))]
    pub timeout: Option<String>,
    #[arg(long, value_name = trc("参数名", "会话"), requires = "chat", help = tr("转交：在新会话中继续此对话；默认在原会话的目录"))]
    pub from: Option<String>,
    #[arg(long, value_name = trc("参数名", "分支"), conflicts_with = "from", help = tr("新建此分支和工作树，会话在其中运行；按仓库的工作树设置复制文件、运行准备命令"))]
    pub worktree: Option<String>,
    #[arg(long, requires = "worktree", help = tr("新工作树从远程默认分支的最新提交新建（先获取）"))]
    pub remote: bool,
    #[arg(long, value_name = trc("参数名", "运行环境"), allow_hyphen_values = true, help = tr("在运行环境中运行，如 docker 或 \"docker image=node:22\"（见 kuai session runners）；- 表示不使用"))]
    pub runner: Option<String>,
    #[arg(long = "with", value_name = trc("参数名", "名称=值"), requires = "runner", help = tr("运行环境要填的项，可重复，如 --with image=node:22"))]
    pub with: Vec<String>,
}

/// 对话会话的权限模式（`fr_core::agent::Mode` 的编号），各程序支持的见 `kuai models`。
#[derive(Clone, Copy, ValueEnum)]
pub enum ModeArg {
    #[value(help = tr("每次询问"))]
    Supervised,
    #[value(help = tr("自动接受修改"))]
    Edits,
    #[value(help = tr("规划"))]
    Plan,
    #[value(help = tr("自动"))]
    Auto,
    #[value(help = tr("完全访问"))]
    Full,
}

impl ModeArg {
    pub fn id(self) -> &'static str {
        match self {
            ModeArg::Supervised => "supervised",
            ModeArg::Edits => "edits",
            ModeArg::Plan => "plan",
            ModeArg::Auto => "auto",
            ModeArg::Full => "full",
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub enum AreaArg {
    #[value(help = tr("屏幕可见区域（默认）"))]
    Screen,
    #[value(help = tr("滚动历史"))]
    History,
    #[value(help = tr("全部"))]
    All,
}

#[derive(Subcommand)]
pub enum ArchiveCmd {
    #[command(about = tr("列出归档"))]
    List,
    #[command(about = tr("查看归档"))]
    Show {
        #[arg(value_name = trc("参数名", "归档"))]
        archive: String,
        #[arg(long, help = tr("输出已保存的终端画面"))]
        screen: bool,
    },
    #[command(about = tr("将归档的对话导出为文件"))]
    Export {
        #[arg(value_name = trc("参数名", "归档"))]
        archive: String,
        #[arg(long, value_name = trc("参数名", "格式"), help = tr("格式的编号（见 kuai session formats），默认 markdown"))]
        format: Option<String>,
        #[arg(short, long, value_name = trc("参数名", "文件"), help = tr("写入此文件；是目录时使用建议的文件名；不写则输出到标准输出"))]
        output: Option<PathBuf>,
    },
    #[command(about = tr("重命名归档"))]
    Rename {
        #[arg(value_name = trc("参数名", "归档"))]
        archive: String,
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
    },
    #[command(about = tr("删除归档"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "归档"), help = tr("编号；- 表示从标准输入读取"))]
        archives: Vec<String>,
        #[arg(long, help = tr("仅列出待删除项"))]
        dry_run: bool,
    },
}

// ---------- 数据 ----------

#[derive(Subcommand)]
pub enum RepoCmd {
    #[command(about = tr("列出仓库"))]
    List,
    #[command(about = tr("添加仓库"))]
    Add {
        #[arg(required = true, value_name = trc("参数名", "目录"))]
        paths: Vec<String>,
    },
    #[command(about = tr("从列表中移除，保留目录"))]
    Remove {
        #[arg(required = true, value_name = trc("参数名", "仓库"), help = tr("路径或名称；- 表示从标准输入读取"))]
        repos: Vec<String>,
    },
    #[command(about = tr("设置显示名称"))]
    Rename {
        #[arg(value_name = trc("参数名", "仓库"))]
        repo: String,
        #[arg(value_name = trc("参数名", "名称"), help = tr("省略时将显示名称恢复为目录名"))]
        name: Option<String>,
    },
    #[command(about = tr("分支、改动数、与上游相差的提交数"))]
    Status {
        #[arg(value_name = trc("参数名", "仓库"), help = tr("路径或名称；省略时为列表中的全部仓库"))]
        repos: Vec<String>,
    },
    #[command(about = tr("获取远程的更新"), long_about = tr("获取远程的更新。多个仓库并行。Ctrl+C 仅停止等待，已开始的照常完成。"))]
    Fetch {
        #[arg(value_name = trc("参数名", "仓库"), help = tr("路径或名称；省略时为列表中的全部仓库"))]
        repos: Vec<String>,
        #[arg(long, help = tr("删除远程已删除的分支"))]
        prune: bool,
    },
    #[command(about = tr("根据已暂存的改动生成提交说明"), long_about = tr("根据已暂存的改动生成提交说明并输出，不提交。语言和格式参照仓库最近的提交。使用的程序见 kuai oneshot。"))]
    Message {
        #[arg(value_name = trc("参数名", "仓库"), help = tr("仓库的路径或名称；默认为当前目录"))]
        repo: Option<String>,
        #[arg(long, help = tr("修改上次提交：包含其中的改动"))]
        amend: bool,
        #[arg(long, value_name = trc("参数名", "程序"), help = tr("仅本次使用的程序"))]
        program: Option<String>,
        #[arg(long, value_name = trc("参数名", "模型"), help = tr("仅本次使用的模型，见 kuai models"))]
        model: Option<String>,
    },
    #[command(about = tr("拉取，仅快进"), long_about = tr("拉取，仅快进：与上游分叉的仓库列出、不合并。多个仓库并行。Ctrl+C 仅停止等待，已开始的照常完成。"))]
    Pull {
        #[arg(value_name = trc("参数名", "仓库"), help = tr("路径或名称；省略时为列表中的全部仓库"))]
        repos: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum WorktreeCmd {
    #[command(about = tr("仓库的工作树设置"))]
    Show {
        #[arg(value_name = trc("参数名", "仓库"), help = tr("路径或名称"))]
        repo: String,
    },
    #[command(about = tr("修改仓库的工作树设置；未给出的不变"))]
    Set {
        #[arg(value_name = trc("参数名", "仓库"), help = tr("路径或名称"))]
        repo: String,
        #[arg(long, value_name = trc("参数名", "目录"), help = tr("新工作树放在此目录下；空字符串表示仓库旁边的 <仓库>.worktrees"))]
        dir: Option<String>,
        #[arg(long, value_name = trc("参数名", "命令"), help = tr("新建工作树后运行的命令；空字符串表示不运行"))]
        prep: Option<String>,
        #[arg(long, value_name = trc("参数名", "模式"), help = tr("复制到新工作树的被忽略文件，可重复；只给一个空字符串表示不复制"))]
        copy: Option<Vec<String>>,
        #[arg(long, value_enum, value_name = trc("参数名", "处理"), help = tr("会话结束后"))]
        after: Option<AfterArg>,
    },
    #[command(about = tr("列出仓库的工作树"))]
    List {
        #[arg(value_name = trc("参数名", "仓库"), help = tr("路径或名称"))]
        repo: String,
    },
    #[command(about = tr("删除工作树，保留分支"))]
    Remove {
        #[arg(value_name = trc("参数名", "目录"))]
        path: String,
    },
}

/// 会话结束后怎么处理为它新建的工作树（`fr_core::store::AfterEnd`）。
#[derive(Clone, Copy, ValueEnum)]
pub enum AfterArg {
    #[value(help = trc("工作树", "保留"))]
    Keep,
    #[value(help = tr("询问（在界面上结束时）"))]
    Ask,
    #[value(help = tr("无改动时删除"))]
    Clean,
}

#[derive(Subcommand)]
pub enum WorkspaceCmd {
    #[command(about = tr("列出工作区"))]
    List,
    #[command(about = tr("查看工作区"))]
    Show {
        #[arg(value_name = trc("参数名", "工作区"))]
        workspace: String,
    },
    #[command(about = tr("新建工作区"))]
    Add {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
    },
    #[command(about = tr("重命名工作区"))]
    Rename {
        #[arg(value_name = trc("参数名", "工作区"))]
        workspace: String,
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
    },
    #[command(about = tr("删除工作区，仓库仍在列表中"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "工作区"), help = tr("编号或名称；- 表示从标准输入读取"))]
        workspaces: Vec<String>,
    },
    #[command(about = tr("将仓库添加到工作区"))]
    AddRepo {
        #[arg(value_name = trc("参数名", "工作区"))]
        workspace: String,
        #[arg(required = true, value_name = trc("参数名", "目录"))]
        paths: Vec<String>,
        #[arg(long, value_name = trc("参数名", "主机"), help = tr("仓库所在的主机（此主机的主机名单中的），路径写绝对路径；默认此主机"))]
        server: Option<String>,
    },
    #[command(about = tr("从工作区移除仓库"))]
    RemoveRepo {
        #[arg(value_name = trc("参数名", "工作区"))]
        workspace: String,
        #[arg(required = true, value_name = trc("参数名", "仓库"), help = tr("路径、名称，或 workspace show 列出的「主机:路径」"))]
        repos: Vec<String>,
        #[arg(long, value_name = trc("参数名", "主机"), help = tr("仓库所在的主机（此主机的主机名单中的）；默认此主机"))]
        server: Option<String>,
    },
}

#[derive(Clone, Subcommand)]
pub enum PresetCmd {
    #[command(about = tr("列出预设"))]
    List,
    #[command(about = tr("查看预设"))]
    Show {
        #[arg(value_name = trc("参数名", "预设"))]
        preset: String,
    },
    #[command(about = tr("添加预设"))]
    Add(PresetFields),
    #[command(about = tr("修改预设"))]
    Set {
        #[arg(value_name = trc("参数名", "预设"))]
        preset: String,
        #[command(flatten)]
        fields: PresetFields,
    },
    #[command(about = tr("删除预设"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "预设"), help = tr("编号或名称；- 表示从标准输入读取"))]
        presets: Vec<String>,
    },
    #[command(about = tr("查看或设置默认预设：桌面「新终端」和 session new --preset 运行它"))]
    Default {
        #[arg(value_name = trc("参数名", "预设"), conflicts_with = "none")]
        preset: Option<String>,
        #[arg(long, help = tr("仅打开 shell，不运行默认预设"))]
        none: bool,
    },
}

#[derive(Clone, Args)]
pub struct PresetFields {
    #[arg(long, value_name = trc("参数名", "名称"))]
    pub name: Option<String>,
    #[arg(long, value_name = trc("参数名", "命令"), help = tr("在 shell 中运行的命令"))]
    pub command: Option<String>,
    #[arg(long, value_name = trc("参数名", "命令"), help = tr("继续上次对话的命令"))]
    pub resume: Option<String>,
    #[arg(long, value_name = trc("参数名", "程序"), help = tr("命令运行的 AI 程序：claude、codex 等编号，auto 按命令识别，none 仅运行命令"))]
    pub program: Option<String>,
    #[arg(long, value_name = trc("参数名", "目录"), help = tr("程序的配置目录（CLAUDE_CONFIG_DIR、CODEX_HOME）；空字符串表示使用默认目录"))]
    pub home: Option<String>,
    #[arg(long, value_name = trc("参数名", "运行环境"), allow_hyphen_values = true, help = tr("在运行环境中运行，如 docker 或 \"docker image=node:22\"（见 kuai session runners）；- 表示不使用"))]
    pub runner: Option<String>,
    #[arg(long = "with", value_name = trc("参数名", "名称=值"), requires = "runner", help = tr("运行环境要填的项，可重复，如 --with image=node:22"))]
    pub with: Vec<String>,
    #[arg(long, value_name = "yes|no", help = tr("是否在「新建终端」菜单中显示"))]
    pub shown: Option<Toggle>,
    #[arg(long, value_name = trc("参数名", "文件"), help = tr("从 JSON 文件读取全部字段"))]
    pub from: Option<PathBuf>,
}

impl PresetFields {
    /// 除了「显示」还改了别的：内置预设不许。
    pub fn edits(&self) -> bool {
        self.name.is_some()
            || self.command.is_some()
            || self.resume.is_some()
            || self.program.is_some()
            || self.home.is_some()
            || self.runner.is_some()
            || self.from.is_some()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Toggle {
    Yes,
    No,
}

/// 主机菜单里的主机：名单存在常驻进程那台电脑上，和桌面端改的是同一份。
#[derive(Clone, Subcommand)]
pub enum HostCmd {
    #[command(about = tr("列出主机"))]
    List,
    #[command(about = tr("查看主机"))]
    Show {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
    },
    #[command(about = tr("添加主机"))]
    Add {
        #[arg(value_name = trc("参数名", "名称"), required_unless_present = "from")]
        name: Option<String>,
        #[arg(value_name = trc("参数名", "目标"), required_unless_present_any = ["from", "reach"], conflicts_with = "reach", help = tr("user@host、ssh://user@host:port 或 ~/.ssh/config 中的别名"))]
        destination: Option<String>,
        #[command(flatten)]
        fields: ServerSettings,
    },
    #[command(about = tr("修改主机"))]
    Set {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(long, value_name = trc("参数名", "名称"))]
        name: Option<String>,
        #[arg(long, value_name = trc("参数名", "目标"))]
        destination: Option<String>,
        #[command(flatten)]
        fields: ServerSettings,
    },
    #[command(about = tr("从所有主机的名单中移除主机，主机上的会话和文件不受影响"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "主机"), help = tr("编号或名称；- 表示从标准输入读取"))]
        hosts: Vec<String>,
    },
    #[command(about = tr("测试连接，不安装、不启动 kuaid"))]
    Test {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
    },
    #[command(about = tr("将主机的端口转发到此主机，按 Ctrl+C 停止"))]
    Forward {
        #[arg(value_name = trc("参数名", "主机"), help = tr("编号或名称，其名下的主机写作 A>B"))]
        host: String,
        #[arg(value_name = trc("参数名", "端口"), value_parser = clap::value_parser!(u16).range(1..), help = tr("主机上的端口"))]
        port: u16,
        #[arg(long, value_name = trc("参数名", "端口"), value_parser = clap::value_parser!(u16).range(1..), help = tr("监听的端口（在执行命令的主机上，带 --host 时是那台），被占用则失败；未指定时优先使用相同的端口"))]
        listen: Option<u16>,
    },
    #[command(subcommand, about = tr("登录主机的密码或私钥口令"))]
    Secret(HostSecretCmd),
    #[command(about = tr("查看或更改此主机编号（会话号的前一段）"))]
    Code {
        #[arg(value_name = trc("参数名", "编号"), help = tr("以字母开头的 2 到 12 位字母和数字；- 表示随机四位字母"))]
        code: Option<String>,
    },
    #[command(about = tr("生成加入码，等待新主机加入"))]
    Invite {
        #[arg(long, value_name = trc("参数名", "地址"), help = tr("新主机不在同一网络时使用的公网地址，如 example.com:2222"))]
        address: Option<String>,
    },
    #[command(about = tr("用加入码加入已有主机的名单"))]
    Join {
        #[arg(value_name = trc("参数名", "加入码"))]
        code: String,
        #[arg(long, value_name = trc("参数名", "目标"), help = tr("已有主机的 user@host:port；使用 12 位的短码时需要"))]
        from: Option<String>,
    },
    #[command(about = tr("允许主机连接名单中的其他主机"))]
    Allow {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(long, value_name = trc("参数名", "设备码"), help = tr("在该主机上核对过的设备码；此主机未直接连接过它时需要"))]
        code: Option<String>,
    },
    #[command(about = tr("不允许主机连接其他主机，其他主机仍可连接它"))]
    Deny {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
    },
    #[command(about = tr("请求允许此主机连接其他主机"))]
    Ask {
        #[arg(long, help = tr("撤回请求，或不再连接其他主机"))]
        cancel: bool,
    },
    #[command(about = tr("退出主机名单，停止同步"))]
    Leave,
    #[command(about = tr("重装系统后重新加入的主机接替原来的，原来的从名单中移除"))]
    Succeed {
        #[arg(value_name = trc("参数名", "主机"), help = tr("新的主机；本机写 -"))]
        host: String,
        #[arg(long, value_name = trc("参数名", "主机"), help = tr("原来的主机"))]
        from: String,
    },
    #[command(about = tr("更换此主机的标识并退出名单，用于克隆出来的主机"))]
    Renew,
}

/// 主机菜单里的主机在连接之外的那几项。
#[derive(Clone, Args)]
pub struct ServerSettings {
    #[command(flatten)]
    pub server: ServerFields,
    #[arg(long, value_name = trc("参数名", "接入方式"), conflicts_with_all = ["jump", "identity_file", "forward_agent", "password_auth"], help = tr("不经 SSH，按插件提供的方式连接，写成「插件名/方式」（见 kuai plugin reaches）；- 表示经 SSH"))]
    pub reach: Option<String>,
    #[arg(long = "with", value_name = trc("参数名", "名称=值"), help = tr("接入方式要填的项，可重复，如 --with container=web"))]
    pub with: Vec<String>,
    #[arg(long, value_name = trc("参数名", "目录"), help = tr("浏览目录的起点；- 表示主目录"))]
    pub start_dir: Option<String>,
    #[arg(long, value_name = "yes|no", help = tr("启动时自动连接"))]
    pub auto_connect: Option<Toggle>,
    #[arg(long, value_name = "yes|no", help = tr("启用"))]
    pub enabled: Option<Toggle>,
    #[arg(long, value_name = trc("参数名", "文件"), help = tr("从 JSON 文件读取全部字段"))]
    pub from: Option<PathBuf>,
}

#[derive(Clone, Subcommand)]
pub enum HostSecretCmd {
    #[command(about = tr("保存密码或私钥口令"))]
    Set {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(long, help = tr("从标准输入读取密码或口令"))]
        stdin: bool,
        #[command(flatten)]
        from: SecretFrom,
    },
    #[command(about = tr("删除已保存的密码或私钥口令"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "主机"), help = tr("编号或名称；- 表示从标准输入读取"))]
        hosts: Vec<String>,
    },
}

/// 不存密码，存从哪取
#[derive(Clone, Args)]
pub struct SecretFrom {
    #[arg(long, value_name = trc("参数名", "来源"), requires = "name", conflicts_with = "stdin", help = tr("不保存密码，连接时从密钥来源获取，写成「插件名/来源」（见 kuai plugin secrets）"))]
    pub from: Option<String>,
    #[arg(long, value_name = trc("参数名", "条目"), requires = "from", help = tr("密钥来源中的条目"))]
    pub name: Option<String>,
}

#[derive(Clone, Args)]
pub struct ServerFields {
    #[arg(long, value_name = trc("参数名", "主机"), help = tr("经此跳板机连接；- 表示不经跳板机"))]
    pub jump: Option<String>,
    #[arg(long, value_name = trc("参数名", "文件"), help = tr("私钥文件；- 表示使用 ssh 的默认私钥"))]
    pub identity_file: Option<String>,
    #[arg(long, value_name = "yes|no", help = tr("转发 ssh-agent"))]
    pub forward_agent: Option<Toggle>,
    #[arg(long, value_name = "yes|no", help = tr("仅使用密码登录"))]
    pub password_auth: Option<Toggle>,
}

// ---------- SSH ----------

#[derive(Subcommand)]
pub enum SshCmd {
    #[command(about = tr("连接 SSH 主机"))]
    Connect {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(long, help = tr("连接后接入"))]
        attach: bool,
        #[arg(long, value_name = trc("参数名", "视图"), help = tr("打开哪种视图；未指定时用连接方式的第一种"))]
        view: Option<ViewArg>,
    },
    #[command(about = tr("SSH 主机的系统、CPU、内存、磁盘、网络、显卡、进程；仅支持 Linux"))]
    System {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(short, long, help = tr("持续更新"))]
        watch: bool,
    },
    #[command(subcommand, about = tr("SSH 主机上的文件"))]
    File(SshFileCmd),
    #[command(subcommand, about = tr("SSH 主机"))]
    Host(SshHostCmd),
    #[command(subcommand, about = tr("分组"))]
    Group(SshGroupCmd),
    #[command(subcommand, about = tr("此主机上保存的密码"))]
    Secret(SshSecretCmd),
    #[command(subcommand, about = tr("端口转发"))]
    Forward(SshForwardCmd),
    #[command(subcommand, about = tr("快捷命令"))]
    Snippet(SshSnippetCmd),
    #[command(subcommand, about = tr("~/.ssh 中的密钥"))]
    Key(SshKeyCmd),
    #[command(about = tr("导入主机；不指定来源时列出可导入的程序"))]
    Import(SshImportArgs),
    #[command(about = tr("导出主机"))]
    Export(SshExportArgs),
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ViewArg {
    #[value(help = tr("终端"))]
    Terminal,
    #[value(help = tr("网页，如远程桌面；写出地址，在浏览器中打开，按 Ctrl+C 关闭"))]
    Web,
}

/// SSH 主机上的路径从它的主目录算。
#[derive(Subcommand)]
pub enum SshFileCmd {
    #[command(about = tr("列出目录内容"))]
    List {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(value_name = trc("参数名", "路径"), default_value = "~")]
        path: String,
    },
    #[command(about = tr("查看文件的大小、修改时间"))]
    Stat {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(value_name = trc("参数名", "路径"))]
        path: String,
    },
    #[command(about = tr("将 SSH 主机上的文件或目录下载到此主机"))]
    Get {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(value_name = trc("参数名", "路径"))]
        path: String,
        #[arg(value_name = trc("参数名", "目标"), default_value = ".", help = tr("已有的目录则存到其中"))]
        to: String,
        #[arg(long, help = tr("目标已存在则失败"))]
        create: bool,
    },
    #[command(about = tr("将此主机上的文件或目录上传到 SSH 主机"))]
    Put {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(value_name = trc("参数名", "路径"))]
        path: String,
        #[arg(value_name = trc("参数名", "目标"), default_value = "~", help = tr("已有的目录则存到其中"))]
        to: String,
        #[arg(long, help = tr("目标已存在则失败"))]
        create: bool,
    },
    #[command(about = tr("新建目录"))]
    Mkdir {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(value_name = trc("参数名", "路径"))]
        path: String,
    },
    #[command(about = tr("重命名或移动"))]
    Rename {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(value_name = trc("参数名", "路径"))]
        path: String,
        #[arg(value_name = trc("参数名", "新路径"))]
        to: String,
    },
    #[command(about = tr("修改权限"))]
    Chmod {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(value_name = trc("参数名", "权限"), help = tr("八进制，如 644"))]
        mode: String,
        #[arg(value_name = trc("参数名", "路径"))]
        path: String,
    },
    #[command(about = tr("删除文件或目录"))]
    Delete {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(required = true, value_name = trc("参数名", "路径"), help = tr("- 表示从标准输入读取"))]
        paths: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum SshHostCmd {
    #[command(about = tr("列出 SSH 主机"))]
    List {
        #[arg(long, value_name = trc("参数名", "分组"), help = tr("仅列出指定分组及其子分组中的主机"))]
        group: Option<String>,
    },
    #[command(about = tr("查看 SSH 主机"))]
    Show {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
    },
    #[command(about = tr("添加 SSH 主机"))]
    Add {
        #[arg(value_name = trc("参数名", "名称"), required_unless_present_any = ["from", "connect"])]
        name: Option<String>,
        #[arg(value_name = trc("参数名", "目标"), required_unless_present_any = ["from", "connect"], conflicts_with = "connect", help = tr("user@host、ssh://user@host:port 或 ~/.ssh/config 中的别名"))]
        destination: Option<String>,
        #[command(flatten)]
        fields: HostFields,
    },
    #[command(about = tr("修改 SSH 主机"))]
    Set {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(long, value_name = trc("参数名", "名称"))]
        name: Option<String>,
        #[arg(long, value_name = trc("参数名", "目标"))]
        destination: Option<String>,
        #[command(flatten)]
        fields: HostFields,
    },
    #[command(about = tr("测试能否连接"))]
    Test {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
    },
    #[command(about = tr("删除 SSH 主机"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "主机"), help = tr("编号或名称；- 表示从标准输入读取"))]
        hosts: Vec<String>,
    },
}

#[derive(Clone, Args)]
pub struct HostFields {
    #[arg(long, value_name = trc("参数名", "分组"), help = tr("所在分组；- 表示未分组"))]
    pub group: Option<String>,
    #[command(flatten)]
    pub server: ServerFields,
    #[arg(long, value_name = trc("参数名", "连接方式"), conflicts_with_all = ["identity_file", "forward_agent", "password_auth", "key", "route", "start_dir"], help = tr("不使用 SSH，按插件提供的方式连接，写成「插件名/方式」（见 kuai plugin connects）；- 表示使用 SSH"))]
    pub connect: Option<String>,
    #[arg(long = "with", value_name = trc("参数名", "名称=值"), help = tr("连接方式要填的项，可重复，如 --with host=10.0.0.5；密码只写名称，随后输入"))]
    pub with: Vec<String>,
    #[arg(long, value_name = trc("参数名", "备注"))]
    pub note: Option<String>,
    #[arg(long, value_name = trc("参数名", "目录"), help = tr("登录后进入的目录"))]
    pub start_dir: Option<String>,
    #[arg(long, value_name = trc("参数名", "快捷命令"), help = tr("连接后运行的快捷命令；- 表示不运行"))]
    pub run: Option<String>,
    #[arg(long, value_name = trc("参数名", "密钥"), help = tr("密钥：名称或编号；- 表示沿用分组"))]
    pub key: Option<String>,
    #[arg(long, value_name = trc("参数名", "路径"), help = tr("连接路径：auto（自动）、direct（直连）或经名单中的哪台主机；- 表示沿用分组"))]
    pub route: Option<String>,
    #[arg(long, value_name = trc("参数名", "文件"), help = tr("从 JSON 文件读取全部字段"))]
    pub from: Option<PathBuf>,
}

#[derive(Subcommand)]
pub enum SshGroupCmd {
    #[command(about = tr("列出分组"))]
    List,
    #[command(about = tr("新建分组"))]
    Add {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
        #[arg(long, value_name = trc("参数名", "分组"), help = tr("上级分组"))]
        parent: Option<String>,
        #[command(flatten)]
        fields: GroupFields,
    },
    #[command(about = tr("修改分组的默认值"))]
    Set {
        #[arg(value_name = trc("参数名", "分组"))]
        group: String,
        #[command(flatten)]
        fields: GroupFields,
    },
    #[command(about = tr("重命名分组"))]
    Rename {
        #[arg(value_name = trc("参数名", "分组"))]
        group: String,
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
    },
    #[command(about = tr("移到其他分组下"))]
    Move {
        #[arg(value_name = trc("参数名", "分组"))]
        group: String,
        #[arg(long, value_name = trc("参数名", "分组"), required_unless_present = "top", help = tr("新的上级分组"))]
        parent: Option<String>,
        #[arg(long, conflicts_with = "parent", help = tr("移到顶层"))]
        top: bool,
    },
    #[command(about = tr("删除分组，所属主机和子分组将移至上一级"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "分组"), help = tr("编号或名称；- 表示从标准输入读取"))]
        groups: Vec<String>,
    },
}

#[derive(Args)]
pub struct GroupFields {
    #[arg(long, value_name = "#rrggbb", help = tr("颜色；- 表示沿用上级"))]
    pub color: Option<String>,
    #[arg(long, value_name = trc("参数名", "用户"), help = tr("默认用户；- 表示沿用上级"))]
    pub user: Option<String>,
    #[arg(long, value_name = trc("参数名", "密钥"), help = tr("默认密钥：名称或编号；- 表示沿用上级"))]
    pub key: Option<String>,
    #[arg(long, value_name = trc("参数名", "主机"), help = tr("默认跳板机；- 表示沿用上级"))]
    pub jump: Option<String>,
    #[arg(long, value_name = trc("参数名", "路径"), help = tr("默认连接路径：auto（自动）、direct（直连）或经名单中的哪台主机；- 表示沿用上级"))]
    pub route: Option<String>,
}

#[derive(Subcommand)]
pub enum SshSecretCmd {
    #[command(about = tr("列出已保存密码的主机"))]
    List,
    #[command(about = tr("保存密码"))]
    Set {
        #[arg(value_name = trc("参数名", "主机"))]
        host: String,
        #[arg(long, value_name = trc("参数名", "项"), help = tr("连接方式有多项密码时指定保存哪一项"))]
        field: Option<String>,
        #[arg(long, help = tr("从标准输入读取密码"))]
        stdin: bool,
        #[command(flatten)]
        from: SecretFrom,
    },
    #[command(about = tr("删除已保存的密码"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "主机"), help = tr("编号或名称；- 表示从标准输入读取"))]
        hosts: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum SshForwardCmd {
    #[command(about = tr("列出端口转发"))]
    List,
    #[command(about = tr("添加端口转发"))]
    Add {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
        #[command(flatten)]
        fields: ForwardFields,
    },
    #[command(about = tr("修改端口转发"))]
    Set {
        #[arg(value_name = trc("参数名", "转发"))]
        forward: String,
        #[arg(long, value_name = trc("参数名", "名称"))]
        name: Option<String>,
        #[command(flatten)]
        fields: ForwardFields,
    },
    #[command(about = tr("开始转发"))]
    Start {
        #[arg(required = true, value_name = trc("参数名", "转发"), help = tr("编号或名称；- 表示从标准输入读取"))]
        forwards: Vec<String>,
    },
    #[command(about = tr("停止转发"))]
    Stop {
        #[arg(required = true, value_name = trc("参数名", "转发"), help = tr("编号或名称；- 表示从标准输入读取"))]
        forwards: Vec<String>,
    },
    #[command(about = tr("删除端口转发"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "转发"), help = tr("编号或名称；- 表示从标准输入读取"))]
        forwards: Vec<String>,
    },
}

#[derive(Args)]
pub struct ForwardFields {
    #[arg(long, value_name = trc("参数名", "主机"), help = tr("经由的 SSH 主机"))]
    pub via: Option<String>,
    #[arg(long, value_enum, value_name = trc("参数名", "种类"), help = tr("端口转发方式，对应 ssh 的 -L、-R、-D"))]
    pub kind: Option<ForwardKindArg>,
    #[arg(long, value_name = trc("参数名", "端口"), help = tr("监听的端口"))]
    pub port: Option<u16>,
    #[arg(long, value_name = trc("参数名", "地址:端口"), help = tr("转发目标；动态转发无需指定"))]
    pub target: Option<String>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum ForwardKindArg {
    #[value(help = tr("监听此主机的端口，转发至 SSH 主机一侧的地址"))]
    Local,
    #[value(help = tr("监听 SSH 主机的端口，转发至此主机的地址"))]
    Remote,
    #[value(help = tr("此主机的端口作为 SOCKS5 代理"))]
    Dynamic,
}

#[derive(Subcommand)]
pub enum SshSnippetCmd {
    #[command(about = tr("列出快捷命令"))]
    List,
    #[command(about = tr("添加快捷命令"))]
    Add {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
        #[arg(value_name = trc("参数名", "命令"))]
        command: String,
    },
    #[command(about = tr("修改快捷命令"))]
    Set {
        #[arg(value_name = trc("参数名", "快捷命令"))]
        snippet: String,
        #[arg(long, value_name = trc("参数名", "名称"))]
        name: Option<String>,
        #[arg(long, value_name = trc("参数名", "命令"))]
        command: Option<String>,
    },
    #[command(about = tr("删除快捷命令"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "快捷命令"), help = tr("编号或名称；- 表示从标准输入读取"))]
        snippets: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum SshKeyCmd {
    #[command(about = tr("列出密钥"))]
    List,
    #[command(about = tr("查看密钥"))]
    Show {
        #[arg(value_name = trc("参数名", "密钥"))]
        key: String,
    },
    #[command(about = tr("生成密钥"))]
    New {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
        #[arg(long = "type", value_enum, default_value = "ed25519", value_name = trc("参数名", "类型"), help = tr("类型"))]
        kind: KeyKindArg,
        #[arg(long, help = tr("交互式设置口令"))]
        passphrase: bool,
    },
    #[command(about = tr("导入私钥文件"))]
    Import {
        #[arg(value_name = trc("参数名", "文件"))]
        file: PathBuf,
        #[arg(long, value_name = trc("参数名", "名称"), help = tr("默认沿用文件名"))]
        name: Option<String>,
    },
    #[command(about = tr("列出各台 ~/.ssh 中未导入的私钥"))]
    Scan,
    #[command(about = tr("导入 ~/.ssh 中的私钥"))]
    Adopt {
        #[arg(value_name = trc("参数名", "文件名"), help = tr("~/.ssh 中的文件名，如 id_ed25519"))]
        name: String,
        #[arg(long, value_name = trc("参数名", "主机"), help = tr("名单中的哪台主机；默认此主机"))]
        from: Option<String>,
    },
    #[command(about = tr("重命名密钥"))]
    Rename {
        #[arg(value_name = trc("参数名", "密钥"))]
        key: String,
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
    },
    #[command(about = tr("将公钥安装到 SSH 主机"))]
    Install {
        #[arg(value_name = trc("参数名", "密钥"))]
        key: String,
        #[arg(long, value_name = trc("参数名", "主机"), help = tr("安装公钥的 SSH 主机"))]
        to: String,
    },
    #[command(about = tr("删除密钥（各台主机上的私钥一并删除）"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "密钥"), help = tr("编号或名称；- 表示从标准输入读取"))]
        keys: Vec<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum KeyKindArg {
    Ed25519,
    #[value(help = tr("4096 位"))]
    Rsa,
}

#[derive(Args)]
pub struct SshImportArgs {
    #[arg(value_enum, value_name = trc("参数名", "来源"))]
    pub source: Option<ImportSourceArg>,
    #[arg(value_name = trc("参数名", "路径"), help = tr("文件或文件夹（运行 kuai 的电脑上）；省略时读取程序保存的会话"))]
    pub path: Option<PathBuf>,
    #[arg(long, help = tr("仅列出待导入项"))]
    pub dry_run: bool,
    #[arg(long, help = tr("同时更新已存在的主机"))]
    pub update: bool,
    #[arg(long, value_enum, default_value = "source", value_name = trc("参数名", "方式"), help = tr("分组"))]
    pub groups: ImportGroupsArg,
    #[arg(long, value_name = trc("参数名", "分组"), help = tr("全部放入此分组（多级用 / 分隔），来源的文件夹作为子分组"))]
    pub into: Option<String>,
    #[arg(long, help = tr("不导入密码"))]
    pub no_passwords: bool,
    #[arg(long, help = tr("不导入密钥"))]
    pub no_keys: bool,
    #[arg(long, help = tr("从标准输入读取 Kuai 文件的口令"))]
    pub stdin: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum ImportSourceArg {
    #[value(name = "ssh-config")]
    SshConfig,
    Xshell,
    Putty,
    Mobaxterm,
    Securecrt,
    Finalshell,
    Windterm,
    Tabby,
    Winscp,
    Electerm,
    Csv,
    Kuai,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum ImportGroupsArg {
    #[value(help = tr("按来源的文件夹分组"))]
    Source,
    #[value(help = tr("不分组"))]
    None,
}

#[derive(Args)]
pub struct SshExportArgs {
    #[arg(value_name = trc("参数名", "文件"))]
    pub file: PathBuf,
    #[arg(long, value_enum, value_name = trc("参数名", "格式"), help = tr("默认按扩展名判断，无法判断时为 Kuai 文件"))]
    pub format: Option<ExportFormatArg>,
    #[arg(long, num_args = 1.., value_name = trc("参数名", "主机"), help = tr("只导出这些主机"))]
    pub hosts: Vec<String>,
    #[arg(long, value_name = trc("参数名", "分组"), help = tr("只导出此分组（含子分组）"))]
    pub group: Option<String>,
    #[arg(long, help = tr("包含密码（仅 Kuai 文件）"))]
    pub passwords: bool,
    #[arg(long, help = tr("包含密钥（Kuai 文件；OpenSSH 配置写入密钥文件路径）"))]
    pub keys: bool,
    #[arg(long, help = tr("不包含分组、快捷命令、端口转发"))]
    pub bare: bool,
    #[arg(long, help = tr("从标准输入读取加密口令"))]
    pub stdin: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum ExportFormatArg {
    Kuai,
    Openssh,
    Csv,
}

// ---------- 定时任务 ----------

#[derive(Subcommand)]
pub enum TaskCmd {
    #[command(about = tr("列出定时任务"))]
    List,
    #[command(about = tr("列出可用的触发器及各自要填的项"))]
    Triggers,
    #[command(about = tr("列出可用的步骤和任务种类，及各自要填的项"))]
    Kinds,
    #[command(about = tr("查看定时任务"))]
    Show {
        #[arg(value_name = trc("参数名", "任务"))]
        task: String,
    },
    #[command(about = tr("运行记录"))]
    Runs {
        #[arg(value_name = trc("参数名", "任务"), help = tr("省略时列出所有任务的运行记录"))]
        task: Option<String>,
        #[arg(short = 'n', long, value_name = "N", help = tr("最近运行记录条数"))]
        tail: Option<usize>,
    },
    #[command(about = tr("立即运行"))]
    Run {
        #[arg(value_name = trc("参数名", "任务"))]
        task: String,
        #[arg(long, help = tr("等待本次运行结束后输出最后一行：命令结束或 AI 程序回答完毕"))]
        wait: bool,
        #[arg(long, requires = "wait", value_name = trc("参数名", "时长"), help = tr("最多等待多久，如 30s、10m；超时输出已有内容，退出码 1"))]
        timeout: Option<String>,
    },
    #[command(about = tr("启用"))]
    Enable {
        #[arg(required = true, value_name = trc("参数名", "任务"), help = tr("编号或名称；- 表示从标准输入读取"))]
        tasks: Vec<String>,
    },
    #[command(about = tr("暂停"))]
    Disable {
        #[arg(required = true, value_name = trc("参数名", "任务"), help = tr("编号或名称；- 表示从标准输入读取"))]
        tasks: Vec<String>,
    },
    #[command(about = tr("新建定时任务"))]
    Add(TaskFields),
    #[command(about = tr("修改定时任务"))]
    Set {
        #[arg(value_name = trc("参数名", "任务"))]
        task: String,
        #[command(flatten)]
        fields: TaskFields,
    },
    #[command(about = tr("删除定时任务和运行记录"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "任务"), help = tr("编号或名称；- 表示从标准输入读取"))]
        tasks: Vec<String>,
    },
    #[command(about = tr("输出运行结束时的终端画面"))]
    Screen {
        #[arg(value_name = trc("参数名", "运行"))]
        run: String,
    },
    #[command(about = tr("将一次运行中的对话导出为文件"))]
    Export {
        #[arg(value_name = trc("参数名", "运行"))]
        run: String,
        #[arg(long, value_name = trc("参数名", "格式"), help = tr("格式的编号（见 kuai session formats），默认 markdown"))]
        format: Option<String>,
        #[arg(short, long, value_name = trc("参数名", "文件"), help = tr("写入此文件；是目录时使用建议的文件名；不写则输出到标准输出"))]
        output: Option<PathBuf>,
    },
    #[command(about = tr("查看一次运行的各步，或输出其中一步的输出"))]
    Step {
        #[arg(value_name = trc("参数名", "运行"))]
        run: String,
        #[arg(value_name = "N", help = tr("第几步，从 1 开始；省略时列出各步"))]
        step: Option<usize>,
    },
    #[command(about = tr("停止运行，或取消等待中的重试"))]
    Stop {
        #[arg(value_name = trc("参数名", "运行"))]
        run: String,
    },
    #[command(about = tr("重试运行后失败的步骤，并继续后面的步骤"))]
    Redo {
        #[arg(value_name = trc("参数名", "运行"))]
        run: String,
    },
    #[command(about = tr("查看一次运行中自动回答了什么，依据哪条规则"))]
    Answers {
        #[arg(value_name = trc("参数名", "运行"))]
        run: String,
    },
}

#[derive(Args)]
pub struct TaskFields {
    #[arg(long, value_name = trc("参数名", "名称"))]
    pub name: Option<String>,
    #[arg(long, value_name = trc("参数名", "文字"), help = tr("每次运行发送给程序的首条消息；- 表示从标准输入读取"))]
    pub prompt: Option<String>,
    #[arg(long, value_name = trc("参数名", "仓库"), help = tr("在此仓库运行；- 表示不选仓库"))]
    pub repo: Option<String>,
    #[arg(long, value_name = trc("参数名", "预设"), help = tr("要运行的预设"))]
    pub preset: Option<String>,
    #[arg(long, value_name = trc("参数名", "模型"), help = tr("模型；- 表示按程序设置"))]
    pub model: Option<String>,
    #[arg(long, value_name = trc("参数名", "深度"), help = tr("思考深度；- 表示默认"))]
    pub effort: Option<String>,
    #[arg(long, value_enum, value_name = trc("参数名", "方式"), help = tr("需要确认时"))]
    pub confirm: Option<ConfirmArg>,
    #[arg(long, value_name = trc("参数名", "命令"), help = tr("自定义运行命令；- 表示按预设生成"))]
    pub command: Option<String>,
    #[arg(long, value_name = trc("参数名", "任务种类"), help = tr("不运行 AI 程序，直接运行命令或插件的任务，如 \"command ./sync.sh\"、\"http url=https://example.com\"（见 kuai task kinds）；- 表示不用"))]
    pub job: Option<String>,
    #[arg(long, value_name = trc("参数名", "运行环境"), allow_hyphen_values = true, help = tr("在运行环境中运行，如 \"docker image=node:22\"（见 kuai session runners）；preset 表示按预设（默认），- 表示不使用。步骤仍在主机上运行"))]
    pub runner: Option<String>,
    #[arg(long, value_name = trc("参数名", "步骤"), allow_hyphen_values = true, help = tr("运行前的步骤，可重复，按先后执行：\"command npm ci\"、\"check git diff --quiet\"、\"worktree remote\"，或插件的步骤（见 kuai task kinds）。替换原有步骤；以 + 开头时加在原有步骤之后；- 表示清空"))]
    pub before: Vec<String>,
    #[arg(long, value_name = trc("参数名", "步骤"), allow_hyphen_values = true, help = tr("运行后的步骤，写法同 --before，如 \"command npm test\"、\"publish target=main\"。运行失败时不执行"))]
    pub after: Vec<String>,
    #[arg(long, value_name = trc("参数名", "时间"), help = tr("manual、hourly、daily 09:00、weekdays 09:00、weekly 1,3,5 09:00、once 2026-12-24 09:00，或 cron 表达式；新建时默认 manual"))]
    pub schedule: Option<String>,
    #[arg(long, value_name = trc("参数名", "时区"), allow_hyphen_values = true, help = tr("--schedule 按哪个时区，如 Asia/Shanghai；host 表示主机的时区（新建时默认）"))]
    pub tz: Option<String>,
    #[arg(long, value_name = trc("参数名", "命令"), help = tr("运行前检查：退出码不为 0 时跳过这次；- 表示不检查"))]
    pub check: Option<String>,
    #[arg(long, value_name = trc("参数名", "触发器"), help = tr("由触发器运行，如 file、git（见 kuai task triggers）；- 表示不用"))]
    pub on: Option<String>,
    #[arg(long = "with", value_name = trc("参数名", "名称=值"), help = tr("触发器要填的项，可重复，如 --with path=/srv/app"))]
    pub with: Vec<String>,
    #[arg(long, value_enum, value_name = trc("参数名", "方式"), help = tr("每次运行新建工作树"))]
    pub worktree: Option<WorktreeArg>,
    #[arg(long, value_name = "yes|no", help = tr("替程序信任运行的目录"))]
    pub trust: Option<Toggle>,
    #[arg(long, value_name = "N", help = tr("保留最近 N 次运行的会话；0 表示全部保留"))]
    pub keep: Option<u32>,
    #[arg(long, value_enum, value_name = trc("参数名", "方式"), help = tr("错过的运行"))]
    pub missed: Option<MissedArg>,
    #[arg(long, value_enum, value_name = trc("参数名", "方式"), help = tr("上次运行尚未结束时"))]
    pub overlap: Option<OverlapArg>,
    #[arg(long = "answer-within", value_name = trc("参数名", "时长"), help = tr("等待回答最多多久，超过后结束本次运行，如 30m、2h；0 表示一直等待（默认）"))]
    pub answer_within: Option<String>,
    #[arg(long = "on-quota", value_enum, value_name = trc("参数名", "方式"), help = tr("额度用完时"))]
    pub on_quota: Option<QuotaArg>,
    #[arg(long, value_name = "N", help = tr("启动失败、运行失败、超时后重试几次；0 表示不重试（默认）"))]
    pub retry: Option<u32>,
    #[arg(long = "retry-every", value_name = trc("参数名", "时长"), help = tr("重试的间隔，如 30s、10m；新设重试时默认 10m"))]
    pub retry_every: Option<String>,
    #[arg(long, value_name = trc("参数名", "规则"), allow_hyphen_values = true, help = tr("自动回答，可重复，deny 优先，其余自上而下匹配，* 匹配任意文字：\"command npm test* = allow\"、\"edit .env* = deny\"、\"web docs.example.com = allow\"、\"question 是否提交 = 不提交\"（first 表示选择第一项）。未匹配的等待回答。替换原有规则；以 + 开头时加在原有规则之后；- 表示清空"))]
    pub answer: Vec<String>,
    #[arg(long = "notify-done", value_name = "yes|no", help = tr("完成时通知（等待确认、启动失败总是通知）"))]
    pub notify_done: Option<Toggle>,
    #[arg(long, value_name = "yes|no", help = tr("启用"))]
    pub enabled: Option<Toggle>,
    #[arg(long, value_name = trc("参数名", "文件"), help = tr("从 JSON 文件读取字段（格式同 kuai task show --json），未写的字段不变"))]
    pub from: Option<PathBuf>,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum ConfirmArg {
    #[value(help = tr("按程序设置"))]
    Default,
    #[value(help = tr("只读，不修改文件"))]
    ReadOnly,
    #[value(help = tr("自动接受文件修改"))]
    AcceptEdits,
    #[value(help = tr("由程序判断"))]
    Auto,
    #[value(help = tr("全部跳过"))]
    SkipAll,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum WorktreeArg {
    #[value(help = tr("在原仓库中运行，不新建工作树"))]
    No,
    #[value(help = tr("从当前检出的提交新建工作树"))]
    Head,
    #[value(help = tr("获取后从远程默认分支新建工作树"))]
    Remote,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum MissedArg {
    #[value(help = tr("恢复后补运行最近的一次"))]
    CatchUp,
    #[value(help = tr("跳过"))]
    Skip,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum QuotaArg {
    #[value(help = tr("等待重置后继续"))]
    Wait,
    #[value(help = tr("结束本次运行"))]
    Stop,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
pub enum OnOffArg {
    On,
    Off,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum OverlapArg {
    #[value(help = tr("跳过本次运行"))]
    Skip,
    #[value(help = tr("照常运行"))]
    Run,
}

// ---------- 文件 ----------

#[derive(Subcommand)]
pub enum FsCmd {
    #[command(about = tr("列出目录内容"))]
    List {
        #[arg(value_name = trc("参数名", "路径"), default_value = ".")]
        path: String,
        #[arg(short, long, help = tr("包括 .git"))]
        all: bool,
    },
    #[command(about = tr("查看文件的大小、修改时间"))]
    Stat {
        #[arg(value_name = trc("参数名", "路径"))]
        path: String,
    },
    #[command(about = tr("将文件内容写入标准输出"))]
    Read {
        #[arg(value_name = trc("参数名", "路径"))]
        path: String,
    },
    #[command(about = tr("将 Word、Excel 等文件转为文字输出"))]
    Preview {
        #[arg(value_name = trc("参数名", "路径"))]
        path: String,
        #[arg(long, help = tr("按供 AI 程序读取的长度截断"))]
        agent: bool,
        #[arg(long, conflicts_with = "agent", help = tr("比较两版：默认为工作区与暂存区"))]
        diff: bool,
        #[arg(long, requires = "diff", help = tr("比较暂存区与 HEAD"))]
        staged: bool,
        #[arg(long, value_name = trc("参数名", "提交"), requires = "diff", conflicts_with = "staged", help = tr("比较此提交与其父提交"))]
        commit: Option<String>,
        #[arg(long, value_name = trc("参数名", "提交"), requires = "commit", help = tr("与此提交比较，而非父提交"))]
        from: Option<String>,
    },
    #[command(about = tr("将标准输入写入文件"))]
    Write {
        #[arg(value_name = trc("参数名", "路径"))]
        path: String,
        #[arg(long, help = tr("文件已存在则失败"))]
        create: bool,
    },
    #[command(about = tr("将 JPEG、PNG、BMP 图片顺时针旋转并存回，不损失画质"))]
    Rotate {
        #[arg(value_name = trc("参数名", "路径"))]
        path: String,
        #[arg(value_name = trc("参数名", "角度"), value_parser = ["90", "180", "270"], default_value = "90")]
        degrees: String,
    },
    #[command(about = tr("删除文件或目录"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "路径"), help = tr("- 表示从标准输入读取"))]
        paths: Vec<String>,
        #[arg(long, help = tr("仅列出待删除项"))]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
pub enum DropCmd {
    #[command(about = tr("列出发送到终端的文件"))]
    List,
    #[command(about = tr("删除发送到终端的文件"))]
    Delete {
        #[arg(required = true, value_name = trc("参数名", "名称"), help = tr("- 表示从标准输入读取"))]
        names: Vec<String>,
    },
}

// ---------- 技能 ----------

/// 技能库；`install`、`uninstall` 是把 kuai 技能装到 AI 程序以外的目录。
#[derive(Subcommand)]
pub enum SkillCmd {
    #[command(about = tr("列出技能，包括各程序目录中已有的"))]
    List,
    #[command(about = tr("安装技能"))]
    Add {
        #[arg(value_name = trc("参数名", "来源"), help = tr("GitHub 的 所有者/仓库、Git 地址，或主机上的目录"))]
        source: String,
        #[arg(long, value_name = trc("参数名", "名称"), help = tr("要安装的技能，可多次使用；来源中只有一个时可省略"))]
        skill: Vec<String>,
        #[arg(long, conflicts_with = "skill", help = tr("安装来源中的全部技能"))]
        all: bool,
        #[arg(long, help = tr("有需要留意的内容时仍然安装"))]
        anyway: bool,
        #[arg(long, help = tr("主机上的目录：复制一份由 Kuai 保管，默认留在原处"))]
        copy: bool,
    },
    #[command(about = tr("由 Kuai 管理各程序目录中已有的技能"))]
    Adopt {
        #[arg(required = true, value_name = trc("参数名", "名称或文件夹"), help = tr("list 列出的名称，或链接指向的文件夹"))]
        names: Vec<String>,
        #[arg(long = "move", conflicts_with = "stay", help = tr("移到 Kuai；链接默认留在原处"))]
        moved: bool,
        #[arg(long, help = tr("留在原处；不是链接的默认移到 Kuai"))]
        stay: bool,
        #[arg(long, help = tr("自动加入以后新增的技能"))]
        auto: bool,
    },
    #[command(about = tr("删除技能；各程序自有的先备份，链接只删除链接"))]
    Remove {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
    },
    #[command(about = tr("让一个 AI 程序使用"))]
    On {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
        #[arg(value_name = trc("参数名", "程序"))]
        program: String,
    },
    #[command(about = tr("不让一个 AI 程序使用"))]
    Off {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
        #[arg(value_name = trc("参数名", "程序"))]
        program: String,
    },
    #[command(about = tr("检查并更新技能；不写名称更新全部"))]
    Update {
        #[arg(value_name = trc("参数名", "名称"))]
        names: Vec<String>,
        #[arg(long, help = tr("有需要留意的内容时仍然安装"))]
        anyway: bool,
    },
    #[command(about = tr("在各个来源中搜索技能"))]
    Search {
        #[arg(required = true, value_name = trc("参数名", "关键词"))]
        words: Vec<String>,
    },
    #[command(about = tr("输出技能的内容；不写名称输出 kuai 技能"))]
    Show {
        #[arg(value_name = trc("参数名", "名称"))]
        name: Option<String>,
    },
    #[command(about = tr("将 kuai 技能安装到其他技能目录"))]
    Install {
        #[arg(required = true, value_name = trc("参数名", "目录"), help = tr("技能目录；- 表示从标准输入读取"))]
        dirs: Vec<String>,
    },
    #[command(about = tr("从其他技能目录卸载 kuai 技能"))]
    Uninstall {
        #[arg(required = true, value_name = trc("参数名", "目录"), help = tr("技能目录；- 表示从标准输入读取"))]
        dirs: Vec<String>,
    },
}

// ---------- 项目记忆 ----------

#[derive(Args)]
pub struct MemoryArgs {
    #[arg(long, global = true, value_name = trc("参数名", "目录"), help = tr("项目所在的目录，默认为当前目录"))]
    pub dir: Option<String>,
    #[command(subcommand)]
    pub cmd: MemoryCmd,
}

#[derive(Subcommand)]
pub enum MemoryCmd {
    #[command(about = tr("列出各项目的记忆"))]
    Projects,
    #[command(about = tr("列出此项目的记忆"))]
    List,
    #[command(about = tr("在名称、说明和内容中查找，包括已归档的"))]
    Search {
        #[arg(required = true, value_name = trc("参数名", "关键词"))]
        words: Vec<String>,
    },
    #[command(about = tr("输出一条记忆的内容"))]
    Read {
        #[arg(value_name = trc("参数名", "名称"))]
        name: String,
    },
    #[command(about = tr("新增或修改一条记忆，内容从标准输入读取"))]
    Save {
        #[arg(value_name = trc("参数名", "名称"), help = tr("小写字母、数字和 -；省略时自动生成"))]
        name: Option<String>,
        #[arg(long, value_name = trc("参数名", "说明"), help = tr("一句话，显示在索引中"))]
        about: String,
        #[arg(long = "type", value_name = trc("参数名", "分类"), default_value = "project", help = tr("feedback、user、project 或 reference"))]
        kind: String,
        #[arg(long, value_name = trc("参数名", "内容"), help = tr("直接写出内容，不从标准输入读取"))]
        text: Option<String>,
        #[arg(long, value_name = trc("参数名", "版本"), help = tr("修改时填写 read 输出的版本"))]
        rev: Option<String>,
        #[arg(long, help = tr("仅此主机，不同步到其他主机"))]
        only_here: bool,
    },
    #[command(about = tr("归档记忆"))]
    Archive {
        #[arg(required = true, value_name = trc("参数名", "名称"))]
        names: Vec<String>,
    },
    #[command(about = tr("取消归档"))]
    Restore {
        #[arg(required = true, value_name = trc("参数名", "名称"))]
        names: Vec<String>,
    },
    #[command(about = tr("删除记忆"))]
    Remove {
        #[arg(required = true, value_name = trc("参数名", "名称"))]
        names: Vec<String>,
    },
    #[command(about = tr("在此主机上开启记忆"))]
    On {
        #[arg(long, value_enum, default_value_t = TakeArg::Copy, help = tr("如何处理 Claude Code 已有的记忆"))]
        import: TakeArg,
    },
    #[command(about = tr("在此主机上关闭记忆，内容保留"))]
    Off,
    #[command(about = tr("设置在哪些项目中使用记忆"))]
    Range { range: RangeArg },
    #[command(about = tr("在此项目中使用记忆"))]
    Use,
    #[command(about = tr("不在此项目中使用记忆，内容保留"))]
    Skip,
    #[command(about = tr("列出各主机上的项目，以及哪些与此项目共用记忆"))]
    Peers,
    #[command(about = tr("与 peers 列出的几个项目共用记忆，其余的取消共用"))]
    Share {
        #[arg(required_unless_present = "none", value_name = trc("参数名", "序号"))]
        peers: Vec<usize>,
        #[arg(long, conflicts_with = "peers", help = tr("不与任何项目共用"))]
        none: bool,
    },
    #[command(about = tr("导入 Claude Code 新增的记忆"))]
    Import,
    #[command(about = tr("用 AI 整理记忆"))]
    Tidy {
        #[arg(long, value_name = trc("参数名", "会话"), conflicts_with = "own", help = tr("仅整理此会话"))]
        session: Option<String>,
        #[arg(long, help = tr("仅整理已有的记忆，不读取会话"))]
        own: bool,
    },
    #[command(about = tr("查看上次整理的结果"))]
    Result,
    #[command(about = tr("撤销上次整理的改动；不写序号撤销全部"))]
    Undo {
        #[arg(value_name = trc("参数名", "序号"))]
        steps: Vec<usize>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TakeArg {
    /// 放得进索引的使用，其余归档
    Copy,
    None,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum RangeArg {
    /// 所有项目，包括以后添加的
    All,
    /// 仅所选项目
    Picked,
}
