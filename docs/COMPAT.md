# pip 与 rip 兼容对照

本表以 **pip 26.3 官方文档的命令面**（`pip.pypa.io/en/stable/cli/`）与 pip 源码中的命令注册表为基准，逐条对照 rip 0.4.0 的实现状态。

状态含义：

- ✅ 已实现：行为与 pip 对齐，含默认值与错误语义。
- ⚠️ 部分：核心路径可用，个别子命令或选项未覆盖。
- ❌ 未实现：接受调用但直接报错，或完全未接入 CLI。
- ➖ 不适用：上游 pip 自身已停用或仍属实验性，rip 不提供等价能力。
- ➕ rip 扩展：pip 没有对应命令或选项，rip 独有。

**复核说明**：rip 侧状态按 0.4.0 目标面标注，0.4.0 已按 `src/` 实际实现逐条复核；`install` 的 66 个选项全部接受，其余子命令按 pip 同名选项逐条对齐（见第 4 节）。

## 1. 命令对照

| pip 命令 | pip 说明（官方 help 摘要） | rip 命令 | 状态 | 说明 |
| --- | --- | --- | --- | --- |
| `pip install` | Install packages. | `rip install` | ✅ | 索引解析、wheel 安装、依赖安装顺序（被依赖者优先）一致 |
| `pip uninstall` | Uninstall packages. | `rip uninstall` | ✅ | `-y/--yes`、`-r` 支持；按 `RECORD` 删除 |
| `pip list` | List installed packages. | `rip list` | ✅ | `columns`/`freeze`/`json` 三种格式，`--outdated`、`--not-required` |
| `pip show` | Show information about installed packages. | `rip show` | ✅ | `-f/--files`、`--verbose` |
| `pip freeze` | Output installed packages in requirements format. | `rip freeze` | ✅ | `--all`、`-r/--requirement`、`--exclude-editable` |
| `pip check` | Verify installed packages have compatible dependencies. | `rip check` | ✅ | 实测与 pip 24.2 逐行一致：遍历已安装发行版的 `Requires-Dist`，marker 按当前解释器求值（`extra == ...` 的条目因此为假、被跳过，与 pip 的 `get_missing_reqs` 相同），缺失的报 `<name> <ver> requires <dep>, which is not installed.`，版本不满足报 `<name> <ver> has requirement <spec>, but you have <dep> <ver>.`，先报完所有「没装」再报冲突（同 pip 的 `cmd_check` 输出顺序），有任一问题退出 1。构建期依赖（`pyproject.toml` 的 `[build-system] requires`）本来就不在 `Requires-Dist` 里，pip 的 `check` 同样不管——那是 `install --check-build-dependencies` 的职责 |
| `pip inspect` | Inspect the python environment. | `rip inspect` | ✅ | 字段面与 pip 一致：顶层 `version`/`pip_version`/`installed`/`environment`；`environment` 是 `packaging.markers.default_environment()` 的 11 个键；每个 dist 给 `metadata`（pip 的 `msg_to_json` 规范键）/`metadata_location`/`installer`（有才给）/`requested`（`REQUESTED` 文件存在才给）/`direct_url`（有才给）；`-l/--local` 只留 prefix 下的发行版 |
| `pip download` | Download packages. | `rip download` | ✅ | `-d/--dest`、`--no-deps`、`--only-binary` |
| `pip wheel` | Build wheels from your requirements. | `rip wheel` | ✅ | 走 PEP 517 构建 sdist（隔离 venv + 后端钩子），并把 wheel 归档产出到 `-w/--wheel-dir` |
| `pip hash` | Compute hashes of package archives. | `rip hash` | ✅ | `-a/--algorithm`，默认 `sha256`，输出格式与 pip 相同 |
| `pip index versions` | Inspect information available from package indexes. | `rip index versions` | ✅ | `--json`、`--pre`、`--index-url`、`--extra-index-url`、`--platform`/`--python-version`/`--implementation`/`--abi`（与 download/install/wheel 共用同一套目标 tag 构造：给 `--platform manylinux2014_x86_64 --python-version 3.8` 时列的是该平台可用的版本，不再拿本机 tag 去筛；`--platform` 的架构名按 manylinux/musllinux/linux 前缀剥档位后整体取，`x86_64` 这类带下划线的架构不会被截成 `64`）。仍未对齐：版本列表按 `MAX_VERSIONS = 40` 截断后取最新的若干个，pip 不截断，所以同一包 pip 可能列出上百个版本 |
| `pip cache` | Inspect and manage pip's wheel cache. | `rip cache` | ⚠️ | `dir`/`info`/`list`/`purge`/`remove`，`--format human|abspath`；缓存目录结构为 rip 自有布局 |
| `pip config` | Manage local and global configuration. | `rip config` | ✅ | `--list`/`--get`/`--set`/`--unset` 与 `--edit`（`--editor` 或 `$VISUAL`/`$EDITOR`）均已实现；`pip config debug` 的字面形式不支持，用 `rip config --list` 代替 |
| `pip debug` | Show information useful for debugging. | `rip debug` | ✅ | `--verbose` 时按 pip `debug --verbose` 的格式列出**全部**兼容 tag（`Compatible tags: N` + 每行一个，两空格缩进）；本机 cp312/win_amd64 为 42 条，与 pip 24.2 的 42 条**数量与顺序完全一致**（cp 14 + py 28）。不加 `--verbose` 时仍是原来的一行 top 10 |
| `pip completion` | A helper command used for command completion. | `rip completion` | ✅ | `--bash`/`--zsh`/`--fish`/`--powershell` 四种均已实现，脚本列出全部 19 个子命令 |
| `pip help` | Show help for commands. | `rip help` | ✅ | `rip help <command>` 等价于 `rip <command> --help` |
| `pip search` | Search PyPI for packages. | `rip search` | ➖ | PyPI 已停用 XML-RPC search，pip 自身调用即报错；rip 只对仍提供该接口的第三方索引可用 |
| `pip lock` | Generate a lock file.（实验性，PEP 751） | `rip lock` | ✅ | 生成 `pylock.toml`：`lock-version`/`environments`/`requires-python`/`created-by`，`[[packages]]` 带 `name`/`version`/`marker`/`requires-python`/`index`/`dependencies`，`[[packages.wheels]]` 与 `[packages.sdist]` 带 `name`/`url`/`size`/`hashes`；只记录当前解释器实际选中的那个文件；pip 侧仍是 experimental |
| （pip 无对应命令） | — | `rip mirror` | ➕ | 镜像源管理：`list`/`add`/`remove`/`enable`/`disable`/`use`/`test`/`current`；含测速与故障转移，配置写 `%APPDATA%\rip\mirrors.json` |

pip 26.3 的命令面共 18 项，其中 `inspect`、`lock`、`completion`、`help` 不在早期 pip 文档的命令清单里，容易被漏掉；rip 在此基础上多出 `mirror`，共 **19** 个子命令。

## 2. 全局选项

| 选项 | pip | rip | 说明 |
| --- | --- | --- | --- |
| `-h, --help` | ✅ | ✅ | 分组与 pip 一致：Commands / General Options |
| `-v, --verbose` | ✅ | ✅ | 可叠加 3 次 |
| `-q, --quiet` | ✅ | ✅ | 可叠加 3 次，对应 WARNING/ERROR/CRITICAL |
| `--version` | ✅ | ✅ | `-V, --version` 由 clap 标准选项提供（配 `propagate_version`，子命令位置同样可用），输出 `rip <版本>` 并退出 0 |
| `--proxy <proxy>` | ✅ | ✅ | 支持 `scheme://[user:passwd@]host:port`；优先级 `--proxy` > `RIP_PROXY`/`PIP_PROXY` > `HTTPS_PROXY` > `HTTP_PROXY` > `ALL_PROXY` > 配置文件，每个名字的大小写两种写法都认；`no_proxy`/`NO_PROXY` 命中时该请求不走代理。规则见第 4 节「代理与 no_proxy」 |
| `--timeout <sec>` | ✅ | ✅ | 默认 15 秒 |
| `--retries <retries>` | ✅ | ✅ | 默认 5 次 |
| `--no-cache-dir` | ✅ | ✅ | 关闭 HTTP 与 wheel 缓存 |
| `--cache-dir <dir>` | ✅ | ✅ | 缓存目录 |
| `--isolated` | ✅ | ✅ | 忽略环境变量与用户配置 |
| `--require-virtualenv` | ✅ | ✅ | 非虚拟环境直接报错退出 |
| `--debug` | ✅ | ✅ | 等价于至少 `-v`（打引导行），并在**任何命令失败**时于 `ERROR: ...` 之后再补一行 `DEBUG: <RipError 变体名> at <出错位置简述>`，stderr 与 `--log` 文件各一份；出错位置取最近一次上下文（URL、wheel 文件名、包名列表、落盘路径），取不到时为 `unknown`。不加 `--debug` 时输出与改造前逐字节相同 |
| `--log <path>` | ✅ | ✅ | 以**追加**方式写 `--log` 指定的文件，每行 `<YYYY-MM-DD HH:MM:SS,mmm> <LEVEL> <message>`（本地时区，level 为 `INFO`/`WARNING`/`ERROR`/`DEBUG`）。内容是控制台诊断输出的带时间戳副本：`diagln!`/`diagwarn!` 宏（= 原 `eprintln!` + 落盘）覆盖 install/download/wheel/index/mirrors/sdist 的诊断行，子命令启动写 `Starting rip <ver> (<命令行参数>)`、结束写 `rip exit status <rc>`，`ERROR:` 行以 `ERROR` 级别落盘。打不开文件时输出 `ERROR: cannot open log file <path>: <原因>` 并退出 1。**差异**：pip 的日志里还有 `list`/`freeze` 等命令的 stdout 表格（pip 的表格也走 logging），rip 只把 stderr 诊断与错误写进文件，stdout 不进；行首时间戳分隔用空格，pip 24.2 用 `T` 且默认不写 level 字段 |
| `--no-input` | ✅ | ⚠️ | rip 不交互提问；只影响 `--keyring-provider auto`（给了 `--no-input` 就不查 keyring，对应 pip 的 `use_keyring = prompting or provider not in ["auto","disabled"]`） |
| `--trusted-host <hostname>` | ✅ | ✅ | 全局选项，19 个子命令全部接受且可重复；允许 http 与自签名/无效 HTTPS 的主机，不做证书链降级；`rip mirror add <name> <url> --trusted-host` 靠它把该源标为可信 |
| `--cert` / `--client-cert` | ✅ | ✅ | `--cert` 的 PEM CA 包追加进信任根（与系统信任库并用），`--client-cert` 作为客户端证书链交给 TLS 后端；路径读不到时打 `WARNING: ignoring TLS options: …` 后回退默认信任配置，请求照常继续 |
| `--keyring-provider <provider>` | ✅ | ⚠️ | `auto`/`disabled`/`subprocess`/`import` 四值都认。rip 只在**显式给出**该选项时才探测索引（默认 `auto` 不探测，避免每条命令多一次索引请求）；索引返回 401/403 时调 `keyring get <服务名> <用户名>` 取密码并按 Basic 重试。服务名 = 去凭据且补尾斜杠的索引 URL，退而用 netloc（与 pip 一致）；用户名 = 索引 URL 的 userinfo > `RIP_KEYRING_USERNAME` > `PIP_KEYRING_USERNAME` > `__token__`。`auto` 在 `--no-input` 下不查，`subprocess`/`import` 强制查且取不到直接报错；`import` 走 CLI 而不在进程内 import `keyring`。凭据经 URL userinfo 传给 ureq，所以该索引相关的 WARNING 行会带出凭据（pip 会脱敏） |
| `--no-color` | ✅ | ✅ | 关闭彩色输出 |
| `--disable-pip-version-check` | ✅ | ➖ | rip 不做自身版本检查，无对应开关 |
| `-j, --jobs <N>` | ➖ | ➕ | 并发下载数，默认 **8**；`RIP_JOBS` 兜底，命令行优先 |
| `--single-thread` | ➖ | ➕ | 别名 `--no-parallel-downloads`；单线程顺序下载，等价 `-j 1` |
| `--mirror <NAME>` | ➖ | ➕ | 强制使用某个命名镜像源（`RIP_MIRROR` 兜底，命令行优先） |
| `--no-mirror-auto` | ➖ | ➕ | 只用主源，不追加其它镜像源 |

### 并行下载（rip 扩展）

- `install` / `download` / `wheel` 默认并行取多个文件（内部 `download_many`），并发数由 `-j/--jobs` 控制（默认 8），`--single-thread`（别名 `--no-parallel-downloads`）等价 `-j 1`。
- 单个文件 **≥ 4 MiB** 且服务端支持 `Range` 时切成 `min(jobs, ceil(size/1MiB))` 段并行下载；任一环节失败（非 206、大小不符、不支持 `Range`、hash 不符）自动回退单流，不留残留临时文件。
- `-v` 打印 `  Using N parallel downloads` 或 `  Using single-threaded downloads`。
- 实测（本机带宽约 1.7 MB/s）：`numpy`（12.6 MB）并行与单线程耗时基本持平（7.2s vs 7.2s），分块并行只在高延迟或单连接限速场景才有收益；多包并行有效（`requests` 5 个包 3.4s）。

### 镜像源管理与解析（rip 扩展）

`rip mirror` 是第 19 个子命令，pip 没有对应命令：`list [--json]`、`add <name> <url> [--priority N] [--trusted-host]`、`remove <name>`、`enable <name>`、`disable <name>`、`use <name>`（顺带置 `enabled=true`）、`test [name] [--rounds N]`（真实测速，输出 `Fastest: <name> (<ms> ms)`）、`current`。

内置源（名称 / simple 索引 / 默认 `priority`）：

| 名称 | 索引地址 | priority |
| --- | --- | --- |
| `pypi` | `https://pypi.org/simple` | 0 |
| `tsinghua` | `https://pypi.tuna.tsinghua.edu.cn/simple` | 10 |
| `aliyun` | `https://mirrors.aliyun.com/pypi/simple` | 10 |
| `ustc` | `https://pypi.mirrors.ustc.edu.cn/simple` | 20 |
| `tencent` | `https://mirrors.cloud.tencent.com/pypi/simple` | 20 |
| `huawei` | `https://repo.huaweicloud.com/repository/pypi/simple` | 30 |

- 配置文件：`<dirs::config_dir()>/rip/mirrors.json`（Windows 为 `%APPDATA%\rip\mirrors.json`），JSON 缩进 2；字段为 `default`、`auto`、`mirrors[]`（`name`/`url`/`priority`/`enabled`/`trusted_host`/`last_ms`/`last_ok`/`last_check`）。
- 源顺序：`--mirror` 指定 > `default` > 其它 `enabled` 源（`priority` 升序，再实测延迟升序，无测速记录排最后，最后按名字）；`--no-mirror-auto`（等价 `auto=false`）只用主源。
- 故障转移：某个源超时或连接失败只打 `WARNING: <url>: <原因>` 并继续用其它源；全部源都失败才报 `ERROR: all indexes failed` 并列出每个源的原因。
- 安装结果回写只更新 `last_ok`/`last_check`，不覆盖 `last_ms`（避免安装耗时污染延迟排序）。
- 真机测速参考（2026-12-08，6/6 全通，按延迟升序）：`pypi` 2ms、`huawei` 9ms、`tsinghua` 173ms、`aliyun` 204ms、`ustc` 746ms、`tencent` 1523ms。数值随网络与时间变化，只作参考。

## 3. install 选项

| 选项 | pip | rip | 说明 |
| --- | --- | --- | --- |
| `-r, --requirement <file>` | ✅ | ✅ | 支持多次传入；`pylock.toml`（实验性）不支持 |
| `-e, --editable <path/url>` | ✅ | ✅ | 本地目录走 PEP 660 `build_editable`，后端没有该钩子时回退普通 wheel 并打 `WARNING: editable installs are built as regular wheels`；VCS URL 支持 `git+http`/`git+https`/`git+ssh`/`git+git`/`git+file`，`@rev`、`#egg=`、`#subdirectory=` 均可 |
| `-t, --target <dir>` | ✅ | ✅ | 默认不覆盖已有文件，配 `--upgrade` 覆盖 |
| `--user` | ✅ | ✅ | 安装到用户级 site-packages（Windows `%APPDATA%\Python\Python3xx\site-packages`）；此时 list/show/uninstall 也会搜索 user site；venv 内报与 pip 完全相同的错误 |
| `-U, --upgrade` | ✅ | ✅ | `--upgrade-strategy` 默认 `only-if-needed` |
| `--pre` | ✅ | ✅ | 包含预发布与开发版 |
| `-i, --index-url <url>` | ✅ | ✅ | 默认 `https://pypi.org/simple` |
| `--extra-index-url <url>` | ✅ | ✅ | 附加索引，与主索引之间无优先级 |
| `-f, --find-links <url>` | ✅ | ✅ | 支持 HTML 页面与本地目录 |
| `--no-deps` | ✅ | ✅ | 不安装依赖 |
| `--no-index` | ✅ | ✅ | 忽略索引，只看 `--find-links` |
| `--only-binary <format_control>` | ✅ | ✅ | 支持 `:all:`、`:none:`、包名列表 |
| `--no-binary <format_control>` | ✅ | ✅ | 命中时下载 sdist 并走 PEP 517 构建成 wheel 再安装（`:all:`/`:none:` 与包名模式均支持） |
| `--dry-run` | ✅ | ✅ | 只打印将安装的内容 |
| `--report <file>` | ✅ | ✅ | JSON 安装报告，`-` 写 stdout（需配 `--quiet`） |
| `--require-hashes` | ✅ | ✅ | 逐条哈希校验；requirements 中带 `--hash` 时自动开启 |
| `--force-reinstall` | ✅ | ✅ | 即使已是最新也重装 |
| `-I, --ignore-installed` | ✅ | ✅ | 忽略已安装包，直接覆盖 |
| `--no-build-isolation` | ✅ | ✅ | 关闭隔离构建环境，直接用当前解释器跑 PEP 517 后端 |
| `-c, --constraint <file>` | ✅ | ✅ | 版本约束文件 |
| `--no-compile` | ✅ | ✅ | 不编译 `.pyc` |
| `--progress-bar <mode>` | ✅ | ✅ | 接受 `off`/`on`/`raw`；`raw` 等价 `on`，rip 不画进度条，三种取值都不影响结果 |
| `--break-system-packages` | ✅ | ✅ | PEP 668：目标环境不是 venv 且存在 `EXTERNALLY-MANAGED` 时默认拒绝安装，给该开关才放行 |
| `-C, --config-settings <settings>` | ✅ | ✅ | `KEY=VALUE` 可重复，透传给 PEP 517 后端 |
| `--upgrade-strategy <strategy>` | ✅ | ✅ | `only-if-needed`（默认）/ `eager`；其它取值报 `ERROR: Invalid value for '--upgrade-strategy'` |
| `--prefer-binary` | ✅ | ✅ | 版本相同时优先 wheel；源码包更新时仍可用 `--upgrade` 选中 |
| `--src <dir>` | ✅ | ✅ | 可编辑/VCS 的克隆根，默认 `<prefix>/src` |
| `--root-user-action <action>` | ✅ | ✅ | `warn`（默认）/ `ignore` / `fail` |
| `--platform` / `--python-version` / `--implementation` / `--abi` | ✅ | ✅ | 给定后按目标解释器与平台重算兼容 tag 表，用于跨平台选择 wheel |
| 其余 pip 选项 | ✅ | ✅ | `--no-clean`、`--check-build-dependencies`、`--use-pep517` 接受且为 no-op（rip 一律走 PEP 517）；`--global-option`、`--no-use-pep517` 接受并各打一行 WARNING（pip 已废弃） |

### 3.1 可编辑安装、VCS 依赖与 freeze 行形态（0.3.0）

`install`（含 `-e`、`-r` 文件与 `rip wheel`）接受本地目录、wheel/sdist、`git+…` 依赖。三种输入写出的 `direct_url.json` 与两个工具的 `freeze` 行如下（同机实测，Windows，pip 24.2）：

| 安装来源 | `direct_url.json` | `rip freeze` | 真 `pip freeze` |
| --- | --- | --- | --- |
| `-e <本地目录>` | `{"url":"file:///D:/repo","dir_info":{"editable":true}}` | `# Editable Git install with no remote (name==ver)` + `-e d:\repo`（非 VCS 目录则是 `# Editable install with no version control` 行） | 同左 |
| 普通本地目录（非可编辑） | `{"url":"file:///D:/plain","dir_info":{}}` | `edprobe @ file:///D:/plain` | 同左 |
| 非可编辑 VCS `git+…@rev` | `{"url":"<repo>","vcs_info":{"vcs":"git","commit_id":"<sha>",…}}` | `edprobe @ git+file:///D:/repo@<sha>` | 同左 |
| 可编辑 VCS `-e git+…` | `{"url":"file:///<cache>/src/edprobe","dir_info":{"editable":true}}` | `-e git+file:///D:/repo@<sha>#egg=edprobe` | 同左 |

- PEP 610 要求 `archive_info`/`dir_info`/`vcs_info` **三选一**：同时写两个，真 pip 会打 `WARNING: Error parsing direct_url.json for <name>: more than one of archive_info, dir_info, vcs_info`，并把该包当成普通 pinned 安装。非可编辑 VCS 因此先不写 `direct_url.json`，装完再由 CLI 覆写成单独的 `vcs_info`。
- `install_wheel` 的可编辑标志由调用方（`Plan.editable`）给出，不再按 URL 里有没有 `.whl` 猜：本地目录写 `dir_info{}`（可编辑时是 `dir_info{"editable":true}`），归档 URL 写 `archive_info{}`，因此普通本地目录不会被 `rip list --editable` / `rip freeze` 当成可编辑。
- `freeze` 读 `direct_url.json` 决定行形态：有 `vcs_info` → `<name> @ <vcs>+<url>@<commit_id>`，可编辑则 `-e <vcs>+<url>@<commit_id>#egg=<name>`（`commit_id` 缺失时不留 `@`，`requested_revision` 不参与）；只有 `dir_info{}` → `<name> @ <url>`；`dir_info.editable` 或同级 `__editable__` 记录 → 先按 pip 补一行来源注释（`.git` 存在 → `# Editable Git install with no remote (<name>==<ver>)`，否则 `# Editable install with no version control (<name>==<ver>)`），再输出 `-e <本地路径>`（`file:///D:/x/y` 转成 `d:\x\y`：盘符按 pip 的 `normcase` 转小写、百分号转义解码）；可编辑目录若是带远端的 git 工作树（pip 的可编辑 VCS 克隆就是这种），按 pip 的算法用该目录的 `remote.origin.url` 与 `HEAD` 拼成 `-e git+<远端>@<提交>#egg=<名字>`；其余仍是 `<name>==<version>`。

## 4. 其他子命令主要选项

| 子命令 | 选项 | pip | rip | 说明 |
| --- | --- | --- | --- | --- |
| `list` | `-o, --outdated`、`-u, --uptodate`、`-e, --editable`、`-l, --local`、`--user`、`--path`、`--format`、`--not-required`、`--exclude-editable`、`--exclude`、`-i, --index-url`、`--extra-index-url`、`-f, --find-links`、`--no-index` | ✅ | ✅ | 与 pip 同名同义；`--exclude` 按 canonical name 排除，对 `columns`/`freeze`/`json` 三种格式都生效；`--outdated` 走同一套索引选项（自定义源/镜像可直接用于查询） |
| `show` | `-f, --files`、`--verbose` | ✅ | ✅ | |
| `freeze` | `--all`、`-r`、`--local`、`--user`、`--path`、`--exclude-editable`、`--exclude` | ✅ | ✅ | `--exclude` 与 `--skip`（rip 扩展）同义，两个都给时取并集；`--exclude-editable` 不输出 `-e` 行；editable 与 VCS 的行形态见 3.1 |
| `inspect` | `-l, --local`、`--user`、`--path` | ✅ | ✅ | 输出与 pip 同构；`--local` 只留 `<prefix>` 下的发行版，`--user` 只看 user-site，`--path` 直接指定目录 |
| `lock` | `-r, --requirement`、`-o, --output`、`--pre`、`-i, --index-url`、`--extra-index-url`、`-f, --find-links` | ✅ | ✅ | `-r` 可多次；`index` 字段按文件 URL 前缀归属到主源/附加源，主源与 `--extra-index-url` 的先后顺序决定 URL 记录；写进锁文件的 URL 一律去掉凭据 |
| `check` | 无选项 | ✅ | ✅ | |
| `download` | `-d, --dest`、`--no-deps`、`--only-binary`、`--no-binary`、`--require-hashes`、`--progress-bar` | ✅ | ✅ | `--no-binary` 命中时下载 sdist 并走 PEP 517 构建成 wheel；`--require-hashes` 要求每条需求 `==` 钉版本，否则报 pip 同款错误并退出 1；`--progress-bar` 接受 `off`/`on`/`raw`（`raw` 等价 `on`） |
| `wheel` | `-w, --wheel-dir`、`--no-deps`、`-c, --constraint`、`-e, --editable`、`--build-option`、`--no-verify`、`--progress-bar`、`--require-hashes`、`-C, --config-settings` | ✅ | ✅ | `-c` 参与解析但不安装；`-e` 走 PEP 660 可编辑构建，产出 `*-0.editable-py3-none-any.whl`；`--build-option`、`--no-verify` 接受并各打一行 WARNING（pip 已废弃，改用 `-C`）；`--progress-bar`/`--require-hashes` 同 `download` |
| `hash` | `-a, --algorithm` | ✅ | ✅ | 默认 `sha256` |
| `index` | `versions`、`--json`、`--pre`、`--platform`、`--python-version`、`--implementation`、`--abi` | ✅ | ✅ | 只实现 `versions`；四个目标限制选项与 download/install/wheel 共用同一套目标 tag 构造 |
| `cache` | `dir`、`info`、`list`、`purge`、`remove`、`--format human|abspath` | ✅ | ⚠️ | `--format abspath` 只输出规范化绝对路径（`dir` 一行；`info` 依次给 HTTP 缓存、wheel 缓存、缓存根）；缓存布局与 pip 不通用，不能互相清理 |
| `config` | `--list`、`--get`、`--set`、`--unset`、`--edit`、`--editor`、`--global`、`--user`、`--site` | ✅ | ✅ | `--edit` 用 `--editor`（未给则 `$VISUAL`/`$EDITOR`）前台调用编辑器，成功退出后打印 `Writing to <path>`；都没有则报 `ERROR: no editor found; set $VISUAL, $EDITOR or pass --editor` 退出 1；`--global`/`--user`/`--site` 语义同 pip |
| `debug` | `--verbose`、`--platform`、`--python-version`、`--implementation`、`--abi`、`--list-installed` | ✅ | ✅ | `-v` 列出全部兼容 tag；本机 42 条，与 pip 24.2 同数同序 |
| `uninstall` | `-y, --yes`、`-r, --requirement` | ✅ | ✅ | |
| `completion` | `--bash`、`--zsh`、`--fish`、`--powershell` | ✅ | ✅ | 四种 shell 全部实现，脚本列出全部 19 个子命令 |

### inspect / lock / keyring 的实际差异（0.4.0）

三处此前「参数接受了但功能是空的/子集」的地方已补齐，仍有差异的只有下面这些：

- `inspect`：键集合与取值与 pip 24.2 逐项对齐（真机三组：全局解释器 110 个包、临时 venv 里 13 个包、手工 `.dist-info`/`.egg-info` 两个包——`metadata` 键集合、dist 键集合、`environment` 11 个键**全部零差异**）。**仍存差异**：JSON 对象键序按字典序输出（serde_json 的 `Map` 是 BTreeMap），pip 保留插入顺序；没有 `direct_url.json` 的 legacy editable 安装，pip 会补一条合成的 `direct_url`（`url` + `dir_info.editable`），rip 不补；顶层不输出 `metadata_version`——pip 24.2 也没有这个顶层键，它在 `metadata.metadata_version` 里，rip 保持一致。
- `lock`：`dependencies` 用 PEP 751 的表数组写法 `{name = "...", version = "..."}`（任务书里说的「依赖名列表」不是规范形状）；只记录**当前解释器实际选中的那个文件**，同一版本同时有 wheel 与 sdist 时不额外补 sdist；PEP 751 的 sdist 段是单表 `[packages.sdist]`（不是 `[[packages.sdists]]`）；`extras`/`dependency-groups`/`attestation-identities` 不写（单环境单次锁，没有 extras 概念）；`environments` 由目标解释器的 `sys_platform` 推出（`["sys_platform == 'win32'"]`）；`requires-python` 取各包 `>=` 下界的最大值；`upload-time` 索引页不提供，略过。pip 24.2 没有 `lock` 子命令（`ERROR: unknown command "lock"`），所以没有 pip 输出可比对，按 PEP 751 规范实现。
- `keyring`：`--keyring-provider` 默认 `auto` 但 rip **不探测**，只有显式给出该选项时才在索引 401/403 时查 keyring（避免每条命令多一次请求）；`__token__` 与 `RIP_KEYRING_USERNAME`/`PIP_KEYRING_USERNAME` 是 rip 的扩展，pip 24.2 只认索引 URL 里的用户名，取不到就交互提问（`User for <netloc>:`）；凭据经 URL userinfo 传给 ureq，因此索引相关的 WARNING 会打印带凭据的 URL，pip 会脱敏成 `****`；凭据只注入索引 URL，索引页里若给的是**绝对**的跨主机文件 URL，下载那一步不会带上凭据（pip 按 netloc 复用凭据，能覆盖这种情况）。

### 代理与 no_proxy、--log、--debug、index versions 目标 tag（补全说明）

**代理解析**（`src/cli/handlers.rs` 的 `opts_of` + `src/core/index.rs` 的 `env_proxy`）：命令行 `--proxy` > `RIP_PROXY`/`PIP_PROXY` > `HTTPS_PROXY` > `HTTP_PROXY` > `ALL_PROXY` > 配置文件 `global.proxy`，每个变量名的大写与小写两种写法都认。`--isolated` 下跳过环境变量这一层。代理串交给 `ureq::Proxy::new`，解析失败打一行 `WARNING: bad proxy ...` 后按无代理继续。

**no_proxy**（`env_no_proxy` + `proxy_bypass`）：`no_proxy`/`NO_PROXY` 按逗号切成条目，规则取 curl 常见语义——条目 `*` 全豁免；条目可带端口（`host:port`，URL 没显式写端口时按 scheme 默认端口比较）；前导 `.` 可有可无；域名命中要求**标签边界**，即 `example.com` 命中 `example.com` 与 `pypi.example.com`，不命中 `notexample.com` 与 `example.com.evil.org`。ureq 2 的 `Agent` 不能在单次请求上换代理，命中豁免时改用第二个无代理 agent 发那一条请求。

**--log**（`src/core/log.rs`）：全局 sink 是 `OnceLock<Mutex<Option<File>>>`，导出 `set_file`/`line`/`warn`/`err`/`is_on`；没给 `--log` 时全部是空操作，控制台输出不变。落盘格式 `<YYYY-MM-DD HH:MM:SS,mmm> <LEVEL> <message>`，时间戳取本地时区（Windows 走 `GetLocalTime`），`WARNING:`/`ERROR:` 前缀不重复写进文件（级别已单独成列）。

**--debug**：`cli::debug_line(debug, &e)` 生成 `DEBUG: RipError::<Variant> at <ctx>`，`ctx` 由 `log::set_ctx` 在解析前（待解析包名列表）、`try_once`（请求 URL）、`install_wheel`（wheel 文件名）、解包循环（落盘路径）处更新。

**index versions 目标 tag**：`VersionsArgs` 复用 `TargetArgs`，`cmd_index` 用 `TargetSpec::of_install(&v.tgt)` 建 `Env`，解析器于是按目标 tag 过滤候选。顺带修掉 `set_plat` 的架构名解析：此前按最后一个 `_` 段取架构，`manylinux2014_x86_64` 会被切成 `64`，现在按 `manylinux`/`musllinux`/`linux` 前缀剥掉档位后整体取。

### pip config 文件选项语义（核查结论）

pip 的 `pip config` **没有 `--file` 选项**，官方只有三个文件作用域开关加一个编辑器开关：

- `--global`：只操作系统级配置文件（Windows 为 `%PROGRAMDATA%\pip\pip.ini`，Unix 为 `/etc/pip.conf` 一类系统路径）。
- `--user`：只操作用户级配置文件（`%APPDATA%\pip\pip.ini` 或 `~/.config/pip/pip.conf`）。
- `--site`：只操作当前环境（虚拟环境）配置文件。
- `--editor`：`pip config edit` 使用的编辑器，未给时读 `VISUAL`/`EDITOR`。
- 三个开关都不给时：存在激活的虚拟环境配置文件就用它，否则默认写入用户级配置文件。

键名用 `command.option` 点分形式，`global.` 前缀作用于所有命令（如 `global.index-url`）。

## 5. 环境变量对照

| pip 环境变量 | 语义 | rip 环境变量 | 状态 |
| --- | --- | --- | --- |
| `PIP_INDEX_URL` | 主索引地址，默认 `https://pypi.org/simple` | `RIP_INDEX_URL` | ✅ |
| `PIP_EXTRA_INDEX_URL` | 附加索引，空格分隔多个 | `RIP_EXTRA_INDEX_URL` | ✅ |
| `PIP_NO_CACHE_DIR` | 关闭缓存 | `RIP_NO_CACHE_DIR` | ✅ |
| `PIP_DEFAULT_TIMEOUT` | socket 超时秒数（`PIP_TIMEOUT` 的别名） | `RIP_DEFAULT_TIMEOUT` | ✅ |
| `PIP_REQUIRE_VIRTUALENV` | 只在虚拟环境内运行（`PIP_REQUIRE_VENV` 的别名） | `RIP_REQUIRE_VIRTUALENV` | ✅ |
| `PIP_TARGET` | `--target` 的安装目录 | `RIP_TARGET` | ✅ |
| `PIP_CONFIG_FILE` | 指定配置文件路径（`os.devnull` 可禁用配置） | `RIP_CONFIG_FILE` | ✅ |
| （pip 无对应） | 并发下载数（`-j/--jobs` 的环境兜底） | `RIP_JOBS` | ➕ |
| （pip 无对应） | 强制使用的命名镜像源（`--mirror` 的环境兜底） | `RIP_MIRROR` | ➕ |
| （pip 无对应） | 镜像源配置文件路径（整条路径，覆盖默认位置） | `RIP_MIRRORS_FILE` | ➕ |
| （pip 无对应） | 配置目录（拼 `<dir>/rip/mirrors.json`） | `RIP_CONFIG_DIR` | ➕ |

其余同名映射按同一规则提供：`RIP_PROXY`、`RIP_TIMEOUT`、`RIP_RETRIES`、`RIP_CACHE_DIR`、`RIP_ISOLATED`、`RIP_PRE`、`RIP_NO_DEPS`、`RIP_NO_INDEX`、`RIP_FIND_LINKS`、`RIP_ONLY_BINARY`、`RIP_NO_BINARY`、`RIP_TRUSTED_HOST`、`RIP_VERBOSE`、`RIP_QUIET`、`RIP_NO_COLOR`、`RIP_UPGRADE`、`RIP_FORCE_REINSTALL`、`RIP_IGNORE_INSTALLED`、`RIP_REQUIRE_HASHES`、`RIP_DRY_RUN`、`RIP_REPORT`、`RIP_USER`。

**优先级**（与 pip 相同）：命令行参数 > 环境变量 > 配置文件 > 内置默认值。

## 6. 核查记录与来源

核查到的关键事实：

1. pip 26.3 的命令面共 18 项：`install`、`lock`、`download`、`uninstall`、`freeze`、`inspect`、`list`、`show`、`check`、`config`、`search`、`cache`、`index`、`wheel`、`hash`、`completion`、`debug`、`help`（顺序即 `pip --help` 的显示顺序）。rip 在其之外增加 `mirror`，共 19 个子命令。
2. `pip --help` 的全局选项不含 `--version` 的文档条目，`--version` 由解析器的标准选项提供，实际可执行；文档单列的是 `--isolated`、`--require-virtualenv`、`--python`、`--proxy`、`--retries`、`--timeout`、`--cache-dir`、`--no-cache-dir` 等。
3. `pip config` 只有 `--global`/`--user`/`--site`/`--editor`，**不存在 `--file`**；无开关时优先虚拟环境配置文件，否则写用户级文件。
4. `pip search` 已失效：PyPI 不再支持 `pip search` 与 XML-RPC search，官方文档直接标注 “PyPI no longer supports pip search”，实际调用报错；该命令只对仍提供 XML-RPC search 的第三方索引有意义。
5. `pip` 默认索引为 `https://pypi.org/simple`（PEP 503 simple API）；`--extra-index-url` 是**附加**索引，与主索引、`--find-links` 之间**无优先级**，所有位置一起检索后取版本号最优的候选，官方文档同时给出依赖混淆（dependency confusion）风险警告。
6. `pip lock` 仍是实验性命令（PEP 751），`pip completion` 支持 `--bash`/`--zsh`/`--fish`/`--powershell` 四种 shell。
7. `pip install -t/--target` 默认不覆盖目标目录中已存在的文件/目录，需要 `--upgrade` 才会替换。
8. 六个内置镜像源的 PyPI simple 索引地址在 2026-12-08 逐条实测（`GET /simple/six/`）：`https://pypi.org/simple`、`https://pypi.tuna.tsinghua.edu.cn/simple`、`https://mirrors.aliyun.com/pypi/simple`、`https://pypi.mirrors.ustc.edu.cn/simple`、`https://mirrors.cloud.tencent.com/pypi/simple` 均返回 **HTTP 200**；`https://repo.huaweicloud.com/repository/pypi/simple` 的包页返回 **200**，根地址 `GET /simple/` 对脚本客户端返回 **429**（限流），路径未变、未失效。六个地址都没有改路径，rip 内置清单无需改动；rip 只请求 `/simple/<包名>/`，华为云根地址的 429 不影响使用。
9. `mirrors.ustc.edu.cn/help/pypi.html` 帮助页对非浏览器 UA 返回 403，镜像端点 `pypi.mirrors.ustc.edu.cn/simple` 本身正常；核查以端点实测为准。

来源：

- pip 命令索引（完整命令列表）：<https://pip.pypa.io/en/stable/cli/>
- pip 全局选项与 `--exists-action` 说明：<https://pip.pypa.io/en/stable/cli/pip/>
- pip 命令注册表源码（命令名、摘要与顺序）：<https://github.com/pypa/pip/blob/main/src/pip/_internal/commands/__init__.py>
- `pip install` 选项、索引查找与依赖混淆警告：<https://pip.pypa.io/en/stable/cli/pip_install/>
- `pip config` 子命令与文件选项语义：<https://pip.pypa.io/en/stable/cli/pip_config/>
- `pip search` 停用说明：<https://pip.pypa.io/en/stable/cli/pip_search/>
- Warehouse XML-RPC 已弃用方法：<https://warehouse.pypa.io/api-reference/xml-rpc/#deprecated-methods>
- `pip list` 选项与 `--format` 语义：<https://pip.pypa.io/en/stable/cli/pip_list/>
- `pip index versions` 选项：<https://pip.pypa.io/en/stable/cli/pip_index/>
- `pip completion` 各 shell 选项源码：<https://github.com/pypa/pip/blob/main/src/pip/_internal/commands/completion.py>
- `pip lock`（PEP 751 实验性）：<https://pip.pypa.io/en/stable/cli/pip_lock/>、<https://github.com/pypa/pip/pull/13213>
- pip 配置与环境变量规则：<https://pip.pypa.io/en/stable/topics/configuration/>
- 清华 TUNA PyPI 镜像帮助（`https://pypi.tuna.tsinghua.edu.cn/simple`）：<https://mirrors.tuna.tsinghua.edu.cn/help/pypi/>
- 阿里云 PyPI 镜像（`index-url = http://mirrors.aliyun.com/pypi/simple/`）：<https://developer.aliyun.com/mirror/pypi>
- USTC 镜像帮助：<https://mirrors.ustc.edu.cn/help/pypi.html>
- 腾讯云软件源（pip 段给出 `https://mirrors.cloud.tencent.com/pypi/simple/`）：<https://cloud.tencent.com/document/product/213/8623>
- 华为云 PyPI 镜像：<https://www.huaweicloud.com/special/pypi-jingxiang.html>

**复核记录（0.2.0）**：rip 0.2.0 已按 `src/` 复核（复核人：lead）。

**复核记录（0.4.0）**：选项面按离线探测器逐子命令核对——以 `pip <cmd> --help` 列出的长选项为基准逐个调用 `rip <cmd> <flag>`，`install`/`download`/`wheel`/`list`/`show`/`freeze`/`cache`/`config`/`check`/`debug`/`hash`/`completion`/`inspect`/`uninstall` 的「不接受」数全部为 0（`install` 66/66，`download` 49/49，`wheel` 49/49，其余 24–40 项各自全通）。语义项另做真机验证：`--trusted-host` 在子命令前后均可给、`list --outdated` 走自定义索引、`--exclude` 按 canonical name 生效、`cache --format abspath` 只给绝对路径、`--editor` 由脚本化编辑器证明被调用、`download --require-hashes` 对未钉版本退出 1、`wheel -e` 产出 `*-0.editable-py3-none-any.whl`、`wheel -c` 约束生效。

**复核记录（0.4.0 补充：inspect / lock / keyring）**：三种补充都做了真机对照。

1. `inspect`：同一台机器上 `pip inspect` 与 `rip inspect`（目标同一解释器）用 `json.loads` 解析后逐 dist 比键集合与取值——全局解释器 110 个包、临时 venv 13 个包、手工造的 `.dist-info`（带 `INSTALLER`/`REQUESTED`/`direct_url.json`，含 `dir_info` + `subdirectory`）与只有 `PKG-INFO` 的 `.egg-info` 用 `--path` 对比，三组都零差异（`installer` 只在有 `INSTALLER` 时出现，`requested` 只在 `.dist-info` + `REQUESTED` 时出现，与 pip 的 `installed_with_dist_info` 判定一致）。比对过程中顺带修掉两个 METADATA 解析缺陷：只有空白的行不再被当成头/正文分界（`License:` 这类折叠头里出现「只有空格的行」时，此前会把后面所有头都吞进正文，cycler/kiwisolver/matplotlib 的 `classifier`/`requires_dist`/`project_url` 等全部丢失），折叠头的续行改按 pip 的 `textwrap.dedent("        " + v)` 归一（此前一律去掉续行缩进，非均匀缩进时与 pip 差一个空格）。`--report` 的安装报告也一并核对：条目键集合与 `requests` 的 `metadata` 键集合/取值与 pip 的 `--report` 完全一致。
2. `lock`：`rip lock -r req1.txt -r req2.txt -o pylock.toml`（12 个包）用 `tomllib` 解析通过，`lock-version`/`created-by`/`requires-python`/`environments`/`[[packages]]`/`[[packages.wheels]]` 齐全；对本地 Basic 认证索引再加一次，`index` 与 wheel `url` 都不含凭据。
3. `keyring`：起本地 Basic 认证的 PEP 503 索引（配一个记录的假 `keyring` CLI），验证四种情形——不带 keyring 支持时索引 401 导致安装失败且退出码不变；假 keyring 返回正确密码时安装成功（`Successfully installed demo-1.0`）；返回错误密码时仍是 401 失败；`--keyring-provider disabled` 时假 keyring 的调用日志根本不存在。同一索引上跑真 pip 24.2，pip 调的正是 `keyring get http://127.0.0.1:8123/simple/ demo`（服务名去凭据补尾斜杠、用户名取自索引 URL），rip 的命令行与之逐字节一致；不给用户名时 pip 转去交互提问（`User for 127.0.0.1:8123:`）且不查 keyring，rip 则用 `__token__` 兜底（见上节差异）。

**复核记录（0.4.0 补充：--log / --proxy / --debug / index versions 目标 tag / debug -v / check）**：

1. `--log`：`rip --log <tmp>/pipe.log install --target <tmp>/tgt --no-deps six` 写出的文件依次有 `Starting rip 0.4.0 (...)`、`Collecting six`、`Using cached six-1.17.0-py2.py3-none-any.whl`、`Installing collected packages: six`、`Successfully installed six-1.17.0`、`rip exit status 0`，每行带毫秒时间戳；`-v --no-cache-dir` 那次另有 `  Using 8 parallel downloads`、`  Downloading six-1.17.0-py2.py3-none-any.whl (10.8 KB)`、`  Unpacking six-1.17.0-py2.py3-none-any.whl`。再跑一次命令文件行数翻倍（追加）。`--log <不存在的目录>` 输出 `ERROR: cannot open log file <path>: ...` 且退出 1。**不带 `--log` 时输出不变**：与改造前（`git worktree` 取 HEAD 另编一份）逐命令比 stdout+stderr 的 SHA-256 与退出码，`list`/`list --format json`/`freeze`/`show pip`/`config --list`/`check`/`debug`/`cache dir`/`completion --bash`/`mirror list`/`inspect` 十一组全部「相同」。
2. `--proxy`：起一个记录请求的本地存储转发代理（127.0.0.1:8899），`HTTP_PROXY` 指向它时 `rip index versions proxiedpkg -i http://example.invalid/simple` 成功且代理日志出现 `GET http://example.invalid/simple/proxiedpkg/`；同时给 `NO_PROXY=example.invalid` 时代理日志不再新增，rip 改走直连并因解析失败报错（豁免生效）。`HTTPS_PROXY` 指向同一代理时日志出现 `CONNECT self-signed.example.invalid:443`（HTTPS 走 CONNECT）。`HTTPS_PROXY=http://127.0.0.1:1` 加 `RIP_PROXY=<可用代理>` 仍成功，证明 `RIP_PROXY` 优先于 `HTTPS_PROXY`。
3. `--debug`：`rip install --no-index nope-pkg-xyz` 默认只打两行 `ERROR:`；加 `--debug` 后多出 `DEBUG: RipError::Msg at requirements [nope-pkg-xyz]`（stderr 与 `--log` 文件各一份）。走网络失败时上下文换成 URL：`DEBUG: RipError::Msg at url http://127.0.0.1:1/simple/nope-pkg-xyz/`。成功的命令（`--debug check`）不产生任何 `DEBUG:` 行。
4. `index versions` 目标 tag：`rip index versions numpy --only-binary=:all:` 默认给 2.5.5 起的本机可用版本，`--platform manylinux2014_x86_64 --python-version 3.8` 给 1.24.4 起的版本，两边最新版本与全集都不重叠；真 pip 同参数的最新版同样是 1.24.4。
5. `debug -v`：`Compatible tags: 42`，42 行；`pip debug --verbose` 也是 42 行，逐行比对（首行 `cp312-cp312-win_amd64`、第 14 行 `cp312-none-any`、第 15 行 `py312-none-win_amd64`、末行 `py30-none-any`）顺序一致。
6. `check`：手工造一个 venv，塞进 `pkga 1.0`（`Requires-Dist: pkbb>=2.0`、`nope`、`missing-setuptools>=1.0; extra=="build"`）与 `pkbb 1.0`；`pip check` 输出两行（缺依赖在前、版本冲突在后）并退出 1，`rip check` 现在逐行一致（此前少报缺失依赖、且两行顺序相反）。干净环境上两边都是 `No broken requirements found.` 且退出 0。
