# Changelog

本文件格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循 [Semantic Versioning](https://semver.org/)。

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
