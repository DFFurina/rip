// CLI 层：参数定义与入口
pub mod handlers;

use crate::core::error::RipError;
use crate::core::log;
use clap::{ArgAction, Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

const VER: &str = env!("CARGO_PKG_VERSION");

/// 子命令顺序即 help 顺序（与 pip 一致）
pub const CMDS: [&str; 19] = [
    "install",
    "lock",
    "download",
    "uninstall",
    "freeze",
    "inspect",
    "list",
    "show",
    "check",
    "config",
    "search",
    "cache",
    "index",
    "wheel",
    "hash",
    "mirror",
    "completion",
    "debug",
    "help",
];

#[derive(Parser, Debug)]
#[command(
    name = "rip",
    version,
    about = "A Rust port of pip: install and manage Python packages",
    disable_help_subcommand = true,
    propagate_version = true
)]
pub struct Cli {
    #[arg(short = 'v', long = "verbose", global = true, action = ArgAction::Count,
          help = "Give more output. Option is additive")]
    pub verbose: u8,
    #[arg(short = 'q', long = "quiet", global = true, action = ArgAction::Count,
          help = "Give less output. Option is additive")]
    pub quiet: u8,
    #[arg(long = "no-cache-dir", global = true, help = "Disable the cache")]
    pub no_cache_dir: bool,
    #[arg(
        long = "isolated",
        global = true,
        help = "Ignore the environment variables and the user configuration"
    )]
    pub isolated: bool,
    #[arg(
        long = "proxy",
        global = true,
        value_name = "URL",
        help = "Specify a proxy in the form scheme://[user:passwd@]proxy.server:port"
    )]
    pub proxy: Option<String>,
    #[arg(
        long = "timeout",
        global = true,
        value_name = "SEC",
        help = "Set the socket timeout (default 15 seconds)"
    )]
    pub timeout: Option<f64>,
    #[arg(
        long = "retries",
        global = true,
        value_name = "N",
        help = "Maximum number of retries each connection should attempt (default 5)"
    )]
    pub retries: Option<u32>,
    #[arg(
        long = "mirror",
        global = true,
        value_name = "NAME",
        help = "Force a named mirror from 'rip mirror list' (rip extension)"
    )]
    pub mirror: Option<String>,
    #[arg(
        long = "no-mirror-auto",
        global = true,
        help = "Use only the primary index; other mirrors are not appended (rip extension)"
    )]
    pub no_mirror_auto: bool,
    #[arg(
        long = "require-virtualenv",
        global = true,
        help = "Allow rip to run only in a virtual environment"
    )]
    pub require_virtualenv: bool,
    #[arg(
        short = 'j',
        long = "jobs",
        global = true,
        value_name = "N",
        help = "Number of parallel download jobs (default 8; 1 = single-threaded download)"
    )]
    pub jobs: Option<usize>,
    #[arg(
        long = "single-thread",
        alias = "no-parallel-downloads",
        global = true,
        help = "Download one file at a time (same as --jobs 1)"
    )]
    pub single_thread: bool,
    #[arg(
        long = "log",
        global = true,
        value_name = "PATH",
        help = "Path to a verbose appending log"
    )]
    pub log: Option<PathBuf>,
    #[arg(
        long = "disable-pip-version-check",
        global = true,
        help = "Don't check PyPI for a newer version of rip"
    )]
    pub disable_pip_version_check: bool,
    #[arg(
        long = "python",
        global = true,
        value_name = "EXE",
        help = "Target interpreter to operate on (rip extension)"
    )]
    pub python: Option<String>,
    #[arg(long = "no-color", global = true, help = "Suppress colored output")]
    pub no_color: bool,
    #[arg(
        long = "cache-dir",
        global = true,
        value_name = "DIR",
        help = "Store the cache data in <dir>"
    )]
    pub cache_dir: Option<PathBuf>,
    #[arg(long = "no-input", global = true, help = "Disable prompting for input")]
    pub no_input: bool,
    #[arg(
        long = "no-python-version-warning",
        global = true,
        help = "Silence deprecation warnings for upcoming unsupported Pythons"
    )]
    pub no_python_version_warning: bool,
    #[arg(
        long = "debug",
        global = true,
        help = "Let unhandled exceptions propagate outside the main subroutine; same as -v"
    )]
    pub debug: bool,
    // 值可省（mirror add 的 --trusted-host 靠这里判定），省略记为空串
    #[arg(
        long = "trusted-host",
        global = true,
        value_name = "HOSTNAME",
        num_args = 0..=1,
        default_missing_value = "",
        action = ArgAction::Append,
        help = "Mark this host or host:port as trusted"
    )]
    pub trusted_hosts: Vec<String>,
    #[arg(
        long = "cert",
        global = true,
        value_name = "PATH",
        help = "Path to PEM-encoded CA certificate bundle"
    )]
    pub cert: Option<PathBuf>,
    #[arg(
        long = "client-cert",
        global = true,
        value_name = "PATH",
        help = "Path to SSL client certificate, a single file containing the private key and the certificate in PEM format"
    )]
    pub client_cert: Option<PathBuf>,
    #[arg(
        long = "keyring-provider",
        global = true,
        value_name = "PROVIDER",
        help = "Enable the credential lookup via the keyring library if user input is allowed [auto, disabled, import, subprocess]"
    )]
    pub keyring_provider: Option<String>,
    #[arg(
        long = "exists-action",
        global = true,
        value_name = "ACTION",
        help = "Default action when a path already exists: (s)witch, (i)gnore, (w)ipe, (b)ackup"
    )]
    pub exists_action: Option<String>,
    #[arg(
        long = "use-feature",
        global = true,
        value_name = "FEATURE",
        help = "Enable new functionality, that may be backward incompatible"
    )]
    pub use_feature: Vec<String>,
    #[arg(
        long = "use-deprecated",
        global = true,
        value_name = "FEATURE",
        help = "Enable deprecated functionality, that will be removed in the future"
    )]
    pub use_deprecated: Vec<String>,
    #[command(subcommand)]
    pub cmd: Cmd,
}

/// install/download/wheel 共用的选项
#[derive(Args, Debug, Clone, Default)]
pub struct CommonArgs {
    #[arg(long = "no-clean", help = "Don't clean up build directories")]
    pub no_clean: bool,
    #[arg(
        long = "check-build-dependencies",
        help = "Check the build dependencies when PEP517 is used"
    )]
    pub check_build_dependencies: bool,
    #[arg(
        long = "use-pep517",
        help = "Use PEP 517 for building source distributions"
    )]
    pub use_pep517: bool,
    #[arg(
        long = "no-use-pep517",
        hide = true,
        help = "Disable PEP 517; accepted for pip compatibility"
    )]
    pub no_use_pep517: bool,
    #[arg(
        long = "global-option",
        value_name = "OPTIONS",
        action = ArgAction::Append,
        help = "Extra global options to be supplied to the setup.py call before the install command"
    )]
    pub global_option: Vec<String>,
    #[arg(
        long = "prefer-binary",
        help = "Prefer binary packages over source packages, even if the source packages are newer"
    )]
    pub prefer_binary: bool,
    #[arg(
        long = "src",
        value_name = "DIR",
        help = "Directory to check out editable projects into (default: <prefix>/src)"
    )]
    pub src: Option<PathBuf>,
    #[arg(
        long = "ignore-requires-python",
        help = "Ignore the Requires-Python information"
    )]
    pub ignore_requires_python: bool,
}

/// 目标平台/解释器限制：install/download/wheel 的跨平台选择
#[derive(Args, Debug, Clone, Default)]
pub struct TargetArgs {
    #[arg(
        long = "platform",
        value_name = "PLATFORM",
        help = "Only use wheels compatible with <platform>"
    )]
    pub platform: Option<String>,
    #[arg(
        long = "python-version",
        value_name = "VERSION",
        help = "The Python interpreter version to use for wheel and Requires-Python compatibility checks"
    )]
    pub python_version: Option<String>,
    #[arg(
        long = "implementation",
        value_name = "IMPL",
        help = "Only use wheels compatible with Python implementation <impl>"
    )]
    pub implementation: Option<String>,
    #[arg(
        long = "abi",
        value_name = "ABI",
        help = "Only use wheels compatible with Python abi <abi>"
    )]
    pub abi: Option<String>,
}

#[derive(Subcommand, Debug)]
// 子命令参数结构只在启动时构造一次，变体体积差异不影响性能
#[allow(clippy::large_enum_variant)]
pub enum Cmd {
    /// Install packages
    Install(InstallArgs),
    /// Lock packages and their dependencies (PEP 751)
    Lock(LockArgs),
    /// Download packages
    Download(DownloadArgs),
    /// Uninstall packages
    Uninstall(UninstallArgs),
    /// Output installed packages in requirements format
    Freeze(FreezeArgs),
    /// Inspect the Python environment
    Inspect(InspectArgs),
    /// List installed packages
    List(ListArgs),
    /// Show information about one or more installed packages
    Show(ShowArgs),
    /// Verify installed packages have compatible dependencies
    Check(CheckArgs),
    /// Manage local and global configuration
    Config(ConfigArgs),
    /// Search PyPI for packages
    Search(SearchArgs),
    /// Inspect and manage rip's wheel cache
    Cache(CacheArgs),
    /// Inspect information available from package indexes
    Index(IndexArgs),
    /// Build wheels from your requirements
    Wheel(WheelArgs),
    /// Compute hashes of package archives
    Hash(HashArgs),
    /// Manage package index mirrors
    Mirror(MirrorArgs),
    /// A helper command used for command completion
    Completion(CompletionArgs),
    /// Show information useful for debugging
    Debug(DebugArgs),
    /// Show help for commands
    Help(HelpArgs),
}

/// 索引相关选项，多个命令共用
#[derive(Args, Debug, Clone, Default)]
pub struct IdxArgs {
    #[arg(
        short = 'i',
        long = "index-url",
        value_name = "URL",
        help = "Base URL of the Python Package Index"
    )]
    pub index_url: Option<String>,
    #[arg(long = "extra-index-url", value_name = "URL", action = ArgAction::Append,
          help = "Extra URLs of package indexes to use in addition to --index-url")]
    pub extra_index_urls: Vec<String>,
    #[arg(short = 'f', long = "find-links", value_name = "URL", action = ArgAction::Append,
          help = "Look for archives in this directory or on this HTML page")]
    pub find_links: Vec<String>,
    #[arg(
        long = "no-index",
        help = "Ignore package index, only use --find-links"
    )]
    pub no_index: bool,
    #[arg(long = "only-binary", value_name = "FORMAT", action = ArgAction::Append,
          help = "Do not use source packages")]
    pub only_binary: Vec<String>,
    #[arg(long = "no-binary", value_name = "FORMAT", action = ArgAction::Append,
          help = "Do not use binary packages")]
    pub no_binary: Vec<String>,
}

#[derive(Args, Debug)]
pub struct InstallArgs {
    #[arg(value_name = "PACKAGE|PATH")]
    pub packages: Vec<String>,
    #[arg(short = 'r', long = "requirement", value_name = "FILE", action = ArgAction::Append)]
    pub requirements: Vec<PathBuf>,
    #[arg(short = 'c', long = "constraint", value_name = "FILE", action = ArgAction::Append)]
    pub constraints: Vec<PathBuf>,
    #[arg(short = 'e', long = "editable", value_name = "PATH", action = ArgAction::Append)]
    pub editables: Vec<String>,
    #[arg(short = 't', long = "target", value_name = "DIR")]
    pub target: Option<PathBuf>,
    #[arg(long = "user")]
    pub user: bool,
    #[arg(long = "prefix", value_name = "DIR")]
    pub prefix: Option<PathBuf>,
    #[arg(short = 'U', long = "upgrade")]
    pub upgrade: bool,
    #[arg(long = "force-reinstall")]
    pub force_reinstall: bool,
    #[arg(short = 'I', long = "ignore-installed")]
    pub ignore_installed: bool,
    #[arg(long = "no-deps")]
    pub no_deps: bool,
    #[arg(long = "pre", help = "Include pre-release and development versions")]
    pub pre: bool,
    #[arg(long = "dry-run")]
    pub dry_run: bool,
    #[arg(long = "report", value_name = "FILE")]
    pub report: Option<PathBuf>,
    #[arg(long = "require-hashes")]
    pub require_hashes: bool,
    #[arg(long = "no-build-isolation")]
    pub no_build_isolation: bool,
    #[arg(long = "no-compile")]
    pub no_compile: bool,
    #[arg(long = "root", value_name = "DIR")]
    pub root: Option<PathBuf>,
    #[arg(long = "progress-bar", value_name = "MODE")]
    pub progress_bar: Option<String>,
    #[arg(long = "no-warn-script-location")]
    pub no_warn_script_location: bool,
    #[arg(long = "no-warn-conflicts")]
    pub no_warn_conflicts: bool,
    #[arg(long = "compile", help = "Compile Python source files to bytecode")]
    pub compile: bool,
    #[arg(
        long = "break-system-packages",
        help = "Allow rip to modify an EXTERNALLY-MANAGED Python installation"
    )]
    pub break_system_packages: bool,
    #[arg(
        long = "upgrade-strategy",
        value_name = "STRATEGY",
        help = "Determines how dependency upgrading should be handled [only-if-needed, eager]"
    )]
    pub upgrade_strategy: Option<String>,
    #[arg(
        short = 'C',
        long = "config-settings",
        value_name = "KEY=VALUE",
        action = ArgAction::Append,
        help = "Settings to pass to the PEP 517 backend"
    )]
    pub config_settings: Vec<String>,
    #[arg(
        long = "root-user-action",
        value_name = "ACTION",
        help = "Action if rip is run as a root user [warn, ignore, fail] (default: warn)"
    )]
    pub root_user_action: Option<String>,
    #[command(flatten)]
    pub tgt: TargetArgs,
    #[command(flatten)]
    pub common: CommonArgs,
    #[command(flatten)]
    pub idx: IdxArgs,
}

#[derive(Args, Debug)]
pub struct DownloadArgs {
    #[arg(value_name = "PACKAGE|PATH")]
    pub packages: Vec<String>,
    #[arg(short = 'r', long = "requirement", value_name = "FILE", action = ArgAction::Append)]
    pub requirements: Vec<PathBuf>,
    #[arg(short = 'c', long = "constraint", value_name = "FILE", action = ArgAction::Append)]
    pub constraints: Vec<PathBuf>,
    #[arg(short = 'd', long = "dest", value_name = "DIR", default_value = ".")]
    pub dest: PathBuf,
    #[arg(long = "no-deps")]
    pub no_deps: bool,
    #[arg(long = "pre")]
    pub pre: bool,
    #[arg(short = 'U', long = "upgrade")]
    pub upgrade: bool,
    #[arg(long = "force-reinstall")]
    pub force_reinstall: bool,
    #[arg(short = 'I', long = "ignore-installed")]
    pub ignore_installed: bool,
    #[arg(long = "no-build-isolation")]
    pub no_build_isolation: bool,
    #[arg(long = "require-hashes")]
    pub require_hashes: bool,
    #[arg(long = "progress-bar", value_name = "MODE")]
    pub progress_bar: Option<String>,
    #[command(flatten)]
    pub tgt: TargetArgs,
    #[command(flatten)]
    pub common: CommonArgs,
    #[command(flatten)]
    pub idx: IdxArgs,
}

#[derive(Args, Debug)]
pub struct WheelArgs {
    #[arg(value_name = "PACKAGE|PATH")]
    pub packages: Vec<String>,
    #[arg(short = 'r', long = "requirement", value_name = "FILE", action = ArgAction::Append)]
    pub requirements: Vec<PathBuf>,
    #[arg(short = 'c', long = "constraint", value_name = "FILE", action = ArgAction::Append)]
    pub constraints: Vec<PathBuf>,
    #[arg(short = 'e', long = "editable", value_name = "PATH", action = ArgAction::Append)]
    pub editables: Vec<String>,
    #[arg(
        short = 'w',
        long = "wheel-dir",
        value_name = "DIR",
        default_value = "."
    )]
    pub wheel_dir: PathBuf,
    #[arg(long = "no-deps")]
    pub no_deps: bool,
    #[arg(long = "pre")]
    pub pre: bool,
    #[arg(long = "no-build-isolation")]
    pub no_build_isolation: bool,
    #[arg(long = "no-verify")]
    pub no_verify: bool,
    #[arg(long = "require-hashes")]
    pub require_hashes: bool,
    #[arg(long = "progress-bar", value_name = "MODE")]
    pub progress_bar: Option<String>,
    #[arg(long = "build-option", value_name = "OPTIONS", action = ArgAction::Append)]
    pub build_option: Vec<String>,
    #[arg(
        short = 'C',
        long = "config-settings",
        value_name = "KEY=VALUE",
        action = ArgAction::Append,
        help = "Settings to pass to the PEP 517 backend"
    )]
    pub config_settings: Vec<String>,
    #[command(flatten)]
    pub common: CommonArgs,
    #[command(flatten)]
    pub idx: IdxArgs,
}

#[derive(Args, Debug)]
pub struct UninstallArgs {
    #[arg(value_name = "PACKAGE")]
    pub packages: Vec<String>,
    #[arg(short = 'r', long = "requirement", value_name = "FILE", action = ArgAction::Append)]
    pub requirements: Vec<PathBuf>,
    #[arg(
        short = 'y',
        long = "yes",
        help = "Don't ask for confirmation of uninstall deletions"
    )]
    pub yes: bool,
    #[arg(long = "dry-run")]
    pub dry_run: bool,
    #[arg(long = "root", value_name = "DIR")]
    pub root: Option<PathBuf>,
    #[arg(long = "no-warn-script-location")]
    pub no_warn_script_location: bool,
    #[arg(
        long = "break-system-packages",
        help = "Allow rip to modify an EXTERNALLY-MANAGED Python installation"
    )]
    pub break_system_packages: bool,
    #[arg(
        long = "root-user-action",
        value_name = "ACTION",
        help = "Action if rip is run as a root user [warn, ignore, fail] (default: warn)"
    )]
    pub root_user_action: Option<String>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum ListFormat {
    Columns,
    Freeze,
    Json,
}

#[derive(Args, Debug)]
pub struct ListArgs {
    #[arg(short = 'o', long = "outdated", help = "List outdated packages")]
    pub outdated: bool,
    #[arg(short = 'u', long = "uptodate", help = "List uptodate packages")]
    pub uptodate: bool,
    #[arg(short = 'e', long = "editable", help = "List editable projects")]
    pub editable: bool,
    #[arg(
        short = 'l',
        long = "local",
        help = "If in a virtualenv that has global access, do not list globally-installed packages"
    )]
    pub local: bool,
    #[arg(long = "user", help = "Only output packages installed in user-site")]
    pub user: bool,
    #[arg(long = "path", value_name = "DIR", action = ArgAction::Append,
          help = "Restrict to the specified installation path")]
    pub path: Vec<PathBuf>,
    #[arg(long = "pre", help = "Include pre-release and development versions")]
    pub pre: bool,
    #[arg(
        long = "not-required",
        help = "List packages that are not dependencies of installed packages"
    )]
    pub not_required: bool,
    #[arg(
        long = "exclude-editable",
        help = "Exclude editable package from output"
    )]
    pub exclude_editable: bool,
    #[arg(
        long = "include-editable",
        help = "Include editable package from output"
    )]
    pub include_editable: bool,
    #[arg(long = "exclude", value_name = "PKG", action = ArgAction::Append,
          help = "Exclude packages from the report")]
    pub exclude: Vec<String>,
    #[arg(long = "format", value_name = "columns|freeze|json", value_enum)]
    pub format: Option<ListFormat>,
    #[command(flatten)]
    pub idx: IdxArgs,
}

#[derive(Args, Debug)]
pub struct ShowArgs {
    #[arg(value_name = "PACKAGE")]
    pub packages: Vec<String>,
    #[arg(
        short = 'f',
        long = "files",
        help = "Show the full list of installed files"
    )]
    pub files: bool,
}

#[derive(Args, Debug)]
pub struct FreezeArgs {
    #[arg(short = 'r', long = "requirement", value_name = "FILE", action = ArgAction::Append)]
    pub requirements: Vec<PathBuf>,
    #[arg(
        long = "all",
        help = "Do not skip these packages: pip, setuptools, wheel, distribute"
    )]
    pub all: bool,
    #[arg(
        short = 'l',
        long = "local",
        help = "Only output packages in the current virtualenv"
    )]
    pub local: bool,
    #[arg(long = "user", help = "Only output packages installed in user-site")]
    pub user: bool,
    #[arg(long = "path", value_name = "DIR", action = ArgAction::Append)]
    pub path: Vec<PathBuf>,
    #[arg(
        long = "exclude-editable",
        help = "Exclude editable package from output"
    )]
    pub exclude_editable: bool,
    #[arg(long = "skip", value_name = "PKG", action = ArgAction::Append)]
    pub skip: Vec<String>,
    #[arg(long = "exclude", value_name = "PKG", action = ArgAction::Append,
          help = "Exclude packages from the report")]
    pub exclude: Vec<String>,
}

#[derive(Args, Debug)]
pub struct CheckArgs {}

#[derive(Args, Debug)]
pub struct ConfigArgs {
    #[arg(long = "list", help = "List the active configuration")]
    pub list: bool,
    #[arg(
        long = "get",
        value_name = "KEY",
        help = "Get the value associated with command.option"
    )]
    pub get: Option<String>,
    #[arg(long = "set", value_names = ["KEY", "VALUE"], num_args = 2,
          help = "Set the value associated with command.option")]
    pub set: Option<Vec<String>>,
    #[arg(
        long = "unset",
        value_name = "KEY",
        help = "Unset the value associated with command.option"
    )]
    pub unset: Option<String>,
    #[arg(long = "edit", help = "Edit the configuration file in an editor")]
    pub edit: bool,
    #[arg(
        long = "editor",
        value_name = "CMD",
        help = "Editor to use for --edit (default: $VISUAL, then $EDITOR)"
    )]
    pub editor: Option<String>,
    #[arg(long = "global", help = "Use the system-wide configuration file only")]
    pub global_scope: bool,
    #[arg(long = "user", help = "Use the user configuration file only")]
    pub user: bool,
    #[arg(
        long = "site",
        help = "Use the current environment configuration file only"
    )]
    pub site: bool,
    #[arg(
        long = "file",
        value_name = "FILE",
        help = "Operate on this configuration file"
    )]
    pub file: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub struct SearchArgs {
    #[arg(value_name = "QUERY")]
    pub query: Vec<String>,
    #[arg(short = 'i', long = "index", value_name = "URL")]
    pub index: Option<String>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
pub enum CacheFormat {
    Human,
    Abspath,
}

#[derive(Args, Debug)]
pub struct CacheArgs {
    #[arg(
        long = "format",
        value_name = "human|abspath",
        value_enum,
        default_value_t = CacheFormat::Human,
        help = "Select the output format among: human (default) or abspath"
    )]
    pub format: CacheFormat,
    #[command(subcommand)]
    pub cmd: CacheCmd,
}

#[derive(Subcommand, Debug)]
pub enum CacheCmd {
    /// Show the cache directory
    Dir,
    /// Show information about the cache
    Info,
    /// List filenames in the cache
    List {
        #[arg(value_name = "PATTERN")]
        pattern: Option<String>,
    },
    /// Remove one or more files from the cache
    Remove {
        #[arg(value_name = "PATTERN")]
        pattern: String,
    },
    /// Remove all items from the cache
    Purge,
}

#[derive(Args, Debug)]
pub struct IndexArgs {
    #[command(subcommand)]
    pub cmd: IndexCmd,
}

#[derive(Subcommand, Debug)]
pub enum IndexCmd {
    /// List available versions of a package
    Versions(VersionsArgs),
}

#[derive(Args, Debug)]
pub struct VersionsArgs {
    #[arg(value_name = "PACKAGE")]
    pub package: String,
    #[arg(long = "pre")]
    pub pre: bool,
    #[arg(long = "json")]
    pub json: bool,
    #[command(flatten)]
    pub idx: IdxArgs,
    /// 与 download/install/wheel 同一套目标平台 tag 过滤
    #[command(flatten)]
    pub tgt: TargetArgs,
}

#[derive(Args, Debug)]
pub struct HashArgs {
    #[arg(value_name = "FILE")]
    pub files: Vec<PathBuf>,
    #[arg(short = 'a', long = "algorithm", value_name = "ALGORITHM", action = ArgAction::Append,
          help = "The hash algorithm to use: sha256, sha384, sha512")]
    pub algorithm: Vec<String>,
    #[arg(short = 'r', long = "requirement", value_name = "FILE", action = ArgAction::Append)]
    pub requirements: Vec<PathBuf>,
}

#[derive(Args, Debug)]
pub struct CompletionArgs {
    #[arg(short = 'b', long = "bash")]
    pub bash: bool,
    #[arg(short = 'z', long = "zsh")]
    pub zsh: bool,
    #[arg(short = 'f', long = "fish")]
    pub fish: bool,
    #[arg(short = 'p', long = "powershell")]
    pub powershell: bool,
}

#[derive(Args, Debug)]
pub struct DebugArgs {
    #[arg(long = "platform", value_name = "PLATFORM")]
    pub platform: Option<String>,
    #[arg(long = "python-version", value_name = "VERSION")]
    pub python_version: Option<String>,
    #[arg(long = "implementation", value_name = "IMPL")]
    pub implementation: Option<String>,
    #[arg(long = "abi", value_name = "ABI")]
    pub abi: Option<String>,
    #[arg(long = "list-installed")]
    pub list_installed: bool,
}

#[derive(Args, Debug)]
pub struct InspectArgs {
    #[arg(long = "local")]
    pub local: bool,
    #[arg(long = "user")]
    pub user: bool,
    #[arg(long = "path", value_name = "DIR", action = ArgAction::Append)]
    pub path: Vec<PathBuf>,
}

#[derive(Args, Debug)]
pub struct LockArgs {
    #[arg(short = 'r', long = "requirement", value_name = "FILE", action = ArgAction::Append)]
    pub requirements: Vec<PathBuf>,
    #[arg(value_name = "PACKAGE")]
    pub packages: Vec<String>,
    #[arg(
        short = 'o',
        long = "output",
        value_name = "FILE",
        default_value = "pylock.toml"
    )]
    pub output: PathBuf,
    #[arg(long = "pre")]
    pub pre: bool,
    #[command(flatten)]
    pub idx: IdxArgs,
}

#[derive(Args, Debug)]
pub struct MirrorArgs {
    #[command(subcommand)]
    pub cmd: Option<MirrorCmd>,
}

#[derive(Subcommand, Debug)]
pub enum MirrorCmd {
    /// List mirrors
    List(MirrorListArgs),
    /// Add a named mirror
    Add(MirrorAddArgs),
    /// Remove a named mirror
    Remove(MirrorNameArgs),
    /// Enable a mirror
    Enable(MirrorNameArgs),
    /// Disable a mirror
    Disable(MirrorNameArgs),
    /// Use a mirror as the default source (and enable it)
    Use(MirrorNameArgs),
    /// Speed-test mirrors
    Test(MirrorTestArgs),
    /// Show the default source and the request order
    Current,
}

#[derive(Args, Debug)]
pub struct MirrorNameArgs {
    #[arg(value_name = "NAME")]
    pub name: String,
}

#[derive(Args, Debug)]
pub struct MirrorListArgs {
    #[arg(long = "json", help = "Print the mirror store as JSON")]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct MirrorAddArgs {
    #[arg(value_name = "NAME")]
    pub name: String,
    #[arg(value_name = "URL")]
    pub url: String,
    #[arg(
        long = "priority",
        value_name = "N",
        default_value_t = 10,
        allow_negative_numbers = true,
        help = "Lower is preferred (default 10)"
    )]
    pub priority: i32,
}

#[derive(Args, Debug)]
pub struct MirrorTestArgs {
    #[arg(value_name = "NAME")]
    pub name: Option<String>,
    #[arg(
        long = "rounds",
        value_name = "N",
        default_value_t = 2,
        help = "Probe each mirror N times and keep the minimum (default 2)"
    )]
    pub rounds: usize,
}

#[derive(Args, Debug)]
pub struct HelpArgs {
    #[arg(value_name = "COMMAND")]
    pub command: Option<String>,
}

/// 入口：解析参数并把错误转成退出码
pub fn run() -> i32 {
    let cli = Cli::parse();
    let debug = cli.debug;
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if let Some(p) = cli.log.as_deref() {
        if let Err(e) = log::set_file(p) {
            eprintln!("{e}");
            return 1;
        }
    }
    if log::is_on() {
        log::line(&format!("Starting rip {VER} ({})", argv.join(" ")));
    }
    let rc = match handlers::dispatch(cli) {
        Ok(rc) => rc,
        Err(e) => {
            eprintln!("{e}");
            log::err(&e.to_string());
            if let Some(d) = debug_line(debug, &e) {
                eprintln!("{d}");
                log::at("DEBUG", &d);
            }
            1
        }
    };
    if log::is_on() {
        log::line(&format!("rip exit status {rc}"));
    }
    rc
}

/// --debug 时给失败补的异常上下文行；没开 --debug 返回 None
pub fn debug_line(debug: bool, e: &RipError) -> Option<String> {
    if !debug {
        return None;
    }
    Some(format!("DEBUG: {} at {}", kind_of(e), log::ctx()))
}

/// RipError 变体名
fn kind_of(e: &RipError) -> &'static str {
    match e {
        RipError::Msg(_) => "RipError::Msg",
        RipError::Io(_) => "RipError::Io",
        RipError::Http(_) => "RipError::Http",
        RipError::Parse(_) => "RipError::Parse",
        RipError::Resolution(_) => "RipError::Resolution",
        RipError::Other(_) => "RipError::Other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DEBUG 行只在 --debug 时出现
    #[test]
    fn debug_line_only_when_debug() {
        let e = RipError::Http("ERROR: all indexes failed".to_string());
        assert!(debug_line(false, &e).is_none());
        let s = debug_line(true, &e).unwrap();
        assert!(s.starts_with("DEBUG: RipError::Http at "), "{s}");
    }

    /// 各变体名齐全，且 --debug 行带出错位置上下文
    #[test]
    fn debug_line_kinds_and_ctx() {
        log::set_ctx("url https://pypi.org/simple/six/");
        let cases = [
            (RipError::Msg("m".into()), "RipError::Msg"),
            (RipError::Parse("p".into()), "RipError::Parse"),
            (RipError::Resolution("r".into()), "RipError::Resolution"),
            (RipError::Other(anyhow::anyhow!("o")), "RipError::Other"),
        ];
        for (e, k) in cases {
            let s = debug_line(true, &e).unwrap();
            assert!(s.starts_with(&format!("DEBUG: {k} at url ")), "{s}");
        }
        assert_eq!(kind_of(&RipError::Msg("x".into())), "RipError::Msg");
    }
}
