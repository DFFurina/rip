# Changelog

本文件格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循 [Semantic Versioning](https://semver.org/)。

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
