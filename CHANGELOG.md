# Changelog

本文件格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循 [Semantic Versioning](https://semver.org/)。

## [0.5.1] - 2026-12-09

### Fixed

- 非 Windows 的日志时间戳代码里有一处多余的 s i64，在 CI 的 ubuntu/macOS 上触发 clippy unnecessary_cast（-D warnings 直接把构建打断）；该分支本地 Windows 从不参与编译，所以只在 CI 暴露。
- 两个依赖进程环境变量的单测（index 的代理优先级、keyring 的用户名选择）改为纯函数 + 本地映射：原来它们在并行测试里读写全局环境而互相干扰，且 ip_proxy 那条断言隐含依赖 Windows 的"环境变量名不区分大小写"（Linux 上必然失败）。生产逻辑不变。
- 日历换算与 UTC 时间戳拆分出来，**在所有平台都参与编译与单测**（此前只在非 Windows 编译，Windows 上的本地门禁覆盖不到）。
## [0.5.0] - 2026-12-09

### Added

- `--log <path>`：以追加方式写 verbose 日志（新增 `src/core/log.rs` 全局 sink），每行 `<YYYY-MM-DD HH:MM:SS,mmm> <LEVEL> <message>`（本地时区）。core 的诊断 `eprintln!` 改走 `diagln!`/`diagwarn!`（照原样打 stderr + 落盘），子命令启动写 `Starting rip <ver> (<命令行参数>)`、结束写 `rip exit status <rc>`，`ERROR:` 行以 `ERROR` 级别落盘；文件打不开时输出 `ERROR: cannot open log file <path>: <原因>` 并退出 1。没给 `--log` 时控制台输出逐字节不变（11 组命令与改造前比 stdout+stderr 哈希与退出码全部相同）。
- `--proxy` 环境变量回退：`--proxy` > `RIP_PROXY`/`PIP_PROXY` > `HTTPS_PROXY` > `HTTP_PROXY` > `ALL_PROXY` > 配置文件，每个名字的大写与小写写法都认；新增 `no_proxy`/`NO_PROXY` 豁免（`*`、前导点、带端口、按标签边界的域名后缀匹配），命中的请求改用第二个无代理 agent。
- `rip index versions` 支持 `--platform`/`--python-version`/`--implementation`/`--abi`，与 download/install/wheel 共用同一套目标 tag 构造（列的是该目标平台可用的版本）。
- `--debug` 在命令失败时于 `ERROR: ...` 之后再补一行 `DEBUG: <RipError 变体名> at <出错位置简述>`（URL / 待解析包名列表 / wheel 文件名 / 落盘路径），stderr 与 `--log` 文件各一份；`--debug` 同时等价于至少 `-v`（打引导行）。
- `rip debug -v` 按 `pip debug --verbose` 的格式列出全部兼容 tag（`Compatible tags: N` + 每行一个）；本机 cp312/win_amd64 为 42 条，与 pip 24.2 同数同序。

### Fixed

- `check` 此前跳过所有带 marker 的 `Requires-Dist`，且两行问题的先后与 pip 相反：现在 marker 按当前解释器求值（`extra == ...` 的条目自然为假），先报缺失依赖再报版本冲突，输出与 `pip check` 逐行一致。
- `--platform` 的架构名解析此前取最后一个 `_` 段，`manylinux2014_x86_64` 会被切成 `64`：改为按 `manylinux`/`musllinux`/`linux` 前缀剥掉档位后整体取。
- `pep425` 补上 `cp<mm>-none-any` 一档，Windows cp312 的兼容 tag 由 41 条变为 42 条，与 pip 完全一致。
- `docs/COMPAT.md` 把 `--log` 的 ❌ 与 `--proxy`/`--debug`/`index versions`/`debug`/`check` 的 ⚠️ 改为 ✅，并写清行为与剩余差异。

## [0.4.0] - 2026-12-09

### Added

- 完整接受 pip 的选项面：`pip <cmd> --help` 列出的长选项在对应子命令上一项不缺（离线探测器逐项调用，`install`/`download`/`wheel`/`list`/`show`/`freeze`/`cache`/`config`/`check`/`debug`/`hash`/`completion`/`inspect`/`uninstall` 的「不接受」数全部为 0）。
- `--trusted-host <hostname>` 提为全局选项（`global = true`，可重复）：`show`/`freeze`/`cache`/`config`/`check`/`debug`/`hash`/`completion`/`inspect`/`uninstall` 等全部子命令都接受它，子命令前后位置均可；语义不变（允许 http、不做证书链降级）。`rip mirror add <name> <url> --trusted-host` 改由该全局项判定（裸给即标可信，给出与镜像 host 相同的主机名同样标可信），子命令行为不变。
- `list`：`-i/--index-url`、`--extra-index-url`、`-f/--find-links`、`--no-index`（`--outdated` 走同一套索引选项，自定义源/镜像可直接查询）与 `--exclude <pkg>`（按 canonical name 排除，对 `columns`/`freeze`/`json` 三种格式都生效）。
- `freeze`：`--exclude <pkg>`，与 `--skip` 同义，两个都给时取并集。
- `cache`：`--format human|abspath`；`abspath` 只输出规范化绝对路径（`dir` 一行，`info` 依次给 HTTP 缓存、wheel 缓存、缓存根），`human` 与原有输出一致。
- `config`：`--editor <cmd>` 与 `--edit` 搭配，前台调用编辑器（未给则读 `$VISUAL`/`$EDITOR`），成功退出后打印 `Writing to <path>`；都没有时报 `ERROR: no editor found; set $VISUAL, $EDITOR or pass --editor` 退出 1。
- `download`：`--require-hashes`（需求必须 `==` 钉版本，否则报 pip 同款错误并退出 1）与 `--progress-bar <mode>`（接受 `off`/`on`/`raw`，`raw` 等价 `on`）。
- `wheel`：`-c/--constraint`（参与解析不安装）、`-e/--editable`（PEP 660 构建，产出 `*-0.editable-py3-none-any.whl`）、`--require-hashes`、`--progress-bar`、`--no-verify` 与 `--build-option`（后两者接受并各打一行 WARNING，pip 已废弃，建议改用 `-C`）。
- 上一轮补齐的 install 选项面在文档中逐条标注：PEP 668 守卫与 `--break-system-packages`、`--upgrade-strategy`、`--prefer-binary`、`-C/--config-settings`、`--src`、`--cache-dir`、`--root-user-action`、`--platform/--python-version/--implementation/--abi`。
- `inspect` 字段面对齐 pip：`metadata` 按 pip 的 `msg_to_json`（`METADATA_FIELDS` 顺序与多值规则）映射，键名小写、`-` 换 `_`，`description` 取正文并按 pip 的口径去掉尾部那个多余换行；`environment` 改成 `packaging.markers.default_environment()` 的 11 个键（跑目标解释器取 `platform_release`/`platform_version`/`platform_machine`/`platform_python_implementation` 等真实值）；dist 条目补齐 `metadata_location`、`direct_url`（原样带 `dir_info`/`vcs_info`/`subdirectory`）与按 pip 判定给出的 `installer`/`requested`；`-l/--local` 真正生效（只留 `<prefix>` 下的发行版），`requested` 改为看 `REQUESTED` 文件而不是 `INSTALLER`。
- `lock` 按 PEP 751 补全：`environments`/`requires-python`、`[[packages]]` 的 `marker`/`requires-python`/`index`/`dependencies`（只记当前环境下真正生效的依赖，表数组 `{name, version}`）、`[[packages.wheels]]` 的 `size`、以及 sdist 的 `[packages.sdist]`；`index` 按文件 URL 前缀归属到主源或 `--extra-index-url`，URL 一律去凭据。
- `--keyring-provider auto|disabled|subprocess|import` 真正生效：索引返回 401/403 时调 `keyring get <服务名> <用户名>` 取密码并按 Basic 认证重试，服务名 = 去凭据补尾斜杠的索引 URL（退而 netloc），用户名 = 索引 URL 的 userinfo > `RIP_KEYRING_USERNAME` > `PIP_KEYRING_USERNAME` > `__token__`；`auto` 在 `--no-input` 下不查，`subprocess`/`import` 强制查且取不到直接报错，`import` 走 CLI 而不做进程内 import。rip 只在显式给出该选项时才探测，默认 `auto` 不额外发请求。

### Fixed

- `docs/COMPAT.md` 订正两处过时结论：`download --no-binary` 已支持 sdist 构建（不再标 ⚠️）；`completion` 四种 shell 全部实现、脚本列出全部 19 个子命令（不再标「前三者已实现」）。
- `docs/COMPAT.md` 把上一轮新增的选项从 ❌/⚠️ 改为 ✅ 并写清行为（`--progress-bar` 的 `raw`、`--break-system-packages`、`-C/--config-settings` 此前分别被标成 ⚠️/❌/❌）。
- `docs/COMPAT.md`、`README.md` 中 `pip config edit`「未实现」的说法删除（本轮已实现）。
- `rip --version`（`-V`）此前会因缺子命令直接报错（`requires a subcommand but one was not provided`）：改用 clap 标准版本选项并开启 `propagate_version`，`rip --version` 输出 `rip <版本>` 退出 0，`rip <子命令> --version` 同样可用。
- `--cert` / `--client-cert` 接入 TLS 后端：CLI 侧把 PEM 路径经 `IndexConfig.tls` 交给 `src/core/tls.rs`，不再只打「已忽略 / 使用平台信任库」的告警；路径读不到时后端打 `WARNING: ignoring TLS options: …` 后回退默认信任配置。
- `inspect` 的 `installer` 此前无条件给 `rip`（`installer` 缺省时也造值）、`direct_url` 只给一个裸 URL 字符串、`--local` 被忽略：现在都按 pip 的 `_dist_to_dict` 判定与形状输出。
- METADATA 解析两处对齐 pip 的 email 解析器：头/正文的分界只认真正空行（此前「只有空格的行」也算分界，`License:` 这类折叠头里出现这种行时，后面所有头都会被吞进正文，`classifier`/`requires_dist`/`project_url` 等成批丢失）；折叠头续行按 pip 的 `textwrap.dedent("        " + v)` 归一，不再一律剥掉缩进。
- `--report` 的 `environment` 此前只有 4 个键、`download_info.archive_info` 只有 `hash`：现在前者是完整的 11 个标记键，后者同时给 `hash` 与 `hashes`，与 pip 的安装报告对齐。

## [0.3.0] - 2026-12-08

### Added

- PEP 660 可编辑安装：`install -e/--editable <本地目录>`（含 requirements 文件里的 `-e` 条目）走后端 `build_editable`，产出 `*-0.editable-py3-none-any.whl` 并写 `direct_url.json` 的 `dir_info.editable`；后端没有该钩子时回退普通 wheel 并打 `WARNING: editable installs are built as regular wheels`。
- VCS 依赖：`git+http`/`git+https`/`git+ssh`/`git+git`/`git+file` 支持 `@rev`（含裸 sha）、`#egg=`、`#subdirectory=`；非可编辑安装按 PEP 610 写 `vcs_info`，可编辑安装克隆到 `<cache>/src/<name>` 并按 `dir_info` 记录。`rip wheel` 与 `-r` 文件同样接受 VCS 输入。

### Fixed

- `-e/--editable` 此前只被解析、未真正生效（等于没装）：现在真正构建可编辑 wheel 并安装。
- 普通（非可编辑）本地目录安装不再被标成 editable：`install_wheel` 的可编辑标志改由调用方 `Plan.editable` 给出，不再按 URL 猜；`rip list --editable` 与 `rip freeze` 不再误报。
- `freeze` 对 editable/VCS 安装的行形态对齐 pip：可编辑目录先补 pip 的来源注释行（有 `.git` 打 `# Editable Git install with no remote`，否则 `# Editable install with no version control`）再输出 `-e <本地路径>`（盘符按 pip 的 `normcase` 转小写、百分号转义解码），普通本地目录 `<name> @ file:///…`（`direct_url.json` 写 `dir_info{}`，不再是 `archive_info`），非可编辑 VCS `<name> @ git+<url>@<commit_id>`，可编辑 VCS `-e git+<url>@<commit_id>#egg=<name>`；可编辑目录本身是带远端的 git 工作树时，同 pip 用该目录的 remote 与 HEAD 拼 `git+` 形态。

## [0.2.0] - 2026-12-08

### Added

- 默认多线程下载（rip 扩展）：全局 `-j, --jobs <N>` 指定并发下载数，默认 **8**；环境变量 `RIP_JOBS` 兜底，命令行优先。`--single-thread`（别名 `--no-parallel-downloads`）回到单线程顺序下载，等价 `-j 1`。`install` / `download` / `wheel` 默认并行取多个文件；单个文件 ≥ 4 MiB 且服务端支持 `Range` 时按 `min(jobs, ceil(size/1MiB))` 分块并行，任一环节失败（非 206、大小不符、不支持 `Range`、hash 不符）自动回退单流，不留残留临时文件。`-v` 时打印 `  Using N parallel downloads` 或 `  Using single-threaded downloads`。
- 多镜像源管理（rip 扩展）：新增第 19 个子命令 `rip mirror`（pip 无对应命令）——`list`/`add`/`remove`/`enable`/`disable`/`use`/`test`/`current`。内置 `pypi`/`tsinghua`/`aliyun`/`ustc`/`tencent`/`huawei` 六个源，配置写在 `<dirs::config_dir()>/rip/mirrors.json`（Windows 为 `%APPDATA%\rip\mirrors.json`），JSON 缩进 2；可用环境变量 `RIP_MIRRORS_FILE`（整条路径）或 `RIP_CONFIG_DIR`（目录）覆盖该位置。
- 全局 `--mirror <NAME>`（读 `RIP_MIRROR`，命令行优先）强制指定镜像源；`--no-mirror-auto` 只用主源。源排序：`--mirror` 指定 > `default` > 其它 `enabled` 源（`priority` 升序，再实测延迟升序，无记录排最后，再按名字）。`rip mirror test` 真实测速并输出 `Fastest: <name> (<ms> ms)`。
- 镜像源故障转移：单个源超时或连接失败只打 `WARNING: <url>: <原因>`，其余源继续服务；全部失败才报 `ERROR: all indexes failed` 并列出每个源的原因。`rip mirror use <name>` 顺带把该源设为 `enabled=true`；安装结果回写只更新 `last_ok`/`last_check`，不覆盖 `last_ms`（避免安装耗时污染延迟排序）。

### Changed

- 索引全部失败时不再被吞成 `No matching distribution`，而是透传真实网络错误。

## [0.1.3] - 2026-12-08

### Changed

- 代码格式统一为 rustfmt，`cargo clippy --release -- -D warnings` 清零；无行为变化。
- CI：wheel 在 Windows 构建，再由 Linux job 发布到 PyPI（`pypa/gh-action-pypi-publish` 仅支持 Linux 运行），并开启 `skip-existing` 让同版本重跑不再整体失败。
- `cargo fmt --check` 与 clippy 现在是 CI 门禁，Release 流程四段（三平台二进制 + wheel 构建 + PyPI 发布 + GitHub Release）全绿。
## [0.1.2] - 2026-12-08

### Fixed

- `--user` 真正落盘到用户级 site-packages；list/show/uninstall 同时搜索 user site；venv 内拒绝 `--user`，报与 pip 完全相同的错误与退出码。
- `rip` 装在 venv 内时自动锁定该环境（按自身所在的 `Scripts`/`bin` 推断解释器），不再误装到系统解释器。

## [0.1.1] - 2026-12-08

### Added

- 自身环境解释器探测 `python_from_self`，优先级 `RIP_PYTHON` > 自身环境 > `VIRTUAL_ENV` > `PYTHON` > PATH。

### Fixed

- sdist 构建链可用：隔离构建环境带 pip 并先安装 `[build-system] requires`；PEP 517 后端按 `模块:对象` 取钩子，setuptools `__legacy__` 实例同样可用。
- `pyproject.toml` 的 `requires` 数组按引号切分，`setuptools>=68,<84.3` 这类含逗号的约束不再被拆坏。
- `install` 的本地目录判定对齐 pip：裸包名即使撞上同名目录也按包名解析。
- RECORD 对齐 pip：记录字节码编译产物 `.pyc`，自身只出现一次且 hash/size 留空。
## [0.1.0] - 2026-12-08

### Added

- CLI 骨架与 pip 风格命令面：`install`、`uninstall`、`list`、`show`、`freeze`、`check`、`download`、`wheel`、`index`、`cache`、`config`、`hash`、`inspect`、`debug`、`help`、`completion`，选项名与 `pip <command> [options]` 形式对齐。
- PEP 440 版本引擎 `src/core/pep440.rs`：`Version` / `Specifier` / `SpecifierSet`，支持 epoch、pre/post/dev、local 版本段、`~=`、`==1.4.*`、`===`，以及 pip 的预发布过滤规则。
- 统一错误类型 `RipError` 与 `ERROR: ` 前缀输出，错误信息不回源码回溯。
- PEP 503 simple index 客户端：`--index-url`、`--extra-index-url`、`--find-links`、`--no-index`，按最佳版本匹配候选。
- wheel 安装与卸载：zip/deflate 解包、写入与读取 `*.dist-info/RECORD`、按 RECORD 删除文件。
- 依赖解析与安装：`--no-deps`、`-U/--upgrade`、`--force-reinstall`、`-I/--ignore-installed`、`--pre`、`-t/--target`。
- requirements 文件：`-r`、`-c`、注释行、`-e` 可编辑条目、`--require-hashes` 哈希校验。
- 自省类输出：`list`（`columns`/`freeze`/`json` 三种格式、`--outdated`、`--not-required`）、`show`、`freeze`、`check`、`index versions`、`cache dir`、`debug`。
- 环境变量兼容层：`PIP_*` 对应的 `RIP_*` 同名变量，取值优先级为命令行 > 环境变量 > 配置文件。
- Windows 控制台启动器：`build.rs` 编译 `launcher/launcher.rs` 并嵌入生成的 console script，转发参数到目标解释器。
- PyPI 分发：`rip-pip` 包与 `rip_cli` 模块，支持 `python -m rip_cli`。
- 工程化：GitHub Actions CI（三平台 fmt/clippy/build/test/冒烟）与 tag 触发的 Release 工作流（三平台产物 + wheel 发布 PyPI）。
- 端到端测试脚本 `tests/e2e/run_e2e.ps1`，结果写入 `tests/e2e/report.md`。

### Known issues

- `search` 依赖 XML-RPC search 接口，PyPI 已停用该接口，仅对仍提供该接口的索引可用。
- `lock`（PEP 751）未实现。
- VCS 依赖（`git+https://...`）与源码构建（PEP 517 build backend、`--no-build-isolation`）未实现，遇到此类需求直接报错。

[0.1.0]: https://github.com/DFFurina/rip/releases/tag/v0.1.0
[0.1.1]: https://github.com/DFFurina/rip/releases/tag/v0.1.1
[0.1.2]: https://github.com/DFFurina/rip/releases/tag/v0.1.2
[0.1.3]: https://github.com/DFFurina/rip/releases/tag/v0.1.3
[0.2.0]: https://github.com/DFFurina/rip/releases/tag/v0.2.0
[0.3.0]: https://github.com/DFFurina/rip/releases/tag/v0.3.0
[0.4.0]: https://github.com/DFFurina/rip/releases/tag/v0.4.0
[0.5.0]: https://github.com/DFFurina/rip/releases/tag/v0.5.0
[0.5.1]: https://github.com/DFFurina/rip/releases/tag/v0.5.1
