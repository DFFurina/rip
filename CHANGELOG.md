# Changelog

本文件格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循 [Semantic Versioning](https://semver.org/)。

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
