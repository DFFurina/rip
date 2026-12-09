# rip e2e

## 怎么跑

```
pwsh -NoProfile -File tests/e2e/run_e2e.ps1
```

参数：

- `-SkipBuild`：不跑 cargo build，直接用已有的 target\release\rip.exe
- `-Filter <正则>`：只跑名字匹配的用例，例如 `-Filter 'help'`
- `-SkipNet`：跳过真走 PyPI 的用例（标签 net）
- `-KeepVenv`：跑完不删 .e2e\venv
- `-Json`：结果打到 stdout 并写 tests/e2e/report.json，不打表格
- `-Rip <exe>`：换掉被测可执行文件，只用于 harness 自检

默认流程：`cargo build --release` → 取 target\release\rip.exe → 建 .e2e\venv → 逐条跑用例 → 打表格 → 写 report.md。

退出码：0 全过，1 有用例 FAIL，2 rip.exe 不存在（BUILD MISSING），3 cargo 编译失败，4 venv 建不出来，5 用例表加载失败。

pwsh 7 没装时用 `powershell -NoProfile -File tests/e2e/run_e2e.ps1 ...` 一样能跑。

## 隔离

跑用例前设好 `VIRTUAL_ENV` / `RIP_TARGET` / `PIP_CACHE_DIR` / `PIP_CONFIG_FILE` / `PIP_DISABLE_PIP_VERSION_CHECK` / `PIP_NO_INPUT`，PATH 前面插 venv\Scripts，装/卸都落在 .e2e\venv，不碰主解释器环境。

每条用例有独立临时目录 .e2e\tmp\<用例名>，install 类用例跑完会把 six 卸掉；单条用例默认 180 秒超时，超了 taskkill /T /F 杀进程树并判 FAIL。选项面/语义用例给 60 秒，TLS 两条给 180 秒。默认跑完删掉 .e2e\venv。

## mirror 用例的配置隔离

`APPDATA` 没用：rip 用 `dirs::config_dir()`，Windows 上走 Known Folder API，把 APPDATA 指到临时目录它照样写真实路径（实测）。

现在用 rip 的 `RIP_MIRRORS_FILE`（整条路径；`RIP_CONFIG_DIR` 给目录也行）：mirror_* 用例统一 `-Env $mirEnv`，把 store 指到自己 `{TMP}\mirrors.json`，运行期间一次都不碰用户真实配置，所以也没有 teardown 还原。

兜底守卫还在：整轮开跑前把真实文件备份到 .e2e\proof\，finally 里比 sha256，变了就还原、时间也还原。隔离到位后它只会被 net 用例的 `install` 触发——install 成功会 `mark_main` 回写主源的 last_ok/last_check（既有行为，不是用例污染）。report.md 里 `mirrorsFileInjected` 那几行把这两种情况写清。

## mirror / 下载并发用例

离线：`help_mirror_cmd` `help_mirror_subcmd` `mirror_help_flag` `mirror_list_table` `mirror_bare_list` `mirror_list_json` `mirror_current` `mirror_add` `mirror_config_dir_env` `mirror_add_duplicate` `mirror_remove_missing` `mirror_use` `mirror_disable` `mirror_enable` `mirror_force_unknown` `completion_bash_mirror` `help_jobs_flags` `install_alias_no_parallel`

联网（net）：`install_jobs4` `install_single_thread` `install_jobs4_verbose` `mirror_test_rounds1`（单条给了 90s 超时，测 6 个源）

只跑这些：`-Filter 'mirror|jobs|help_'`。

## pip 选项面 / 选项语义（离线）

选项面（只断言不出现 `unexpected argument`，`-Reject @('(?i)(unexpected argument|unrecognized)')`）：

- 全局：`flags_global_accepted`（一条命令堆 `--cache-dir --no-input --debug --use-feature --use-deprecated --exists-action --keyring-provider --no-python-version-warning --trusted-host --no-color`）
- `flags_install_accepted`：install 的 `--upgrade-strategy --prefer-binary --root-user-action --ignore-requires-python --compile --no-clean --check-build-dependencies --no-warn-conflicts --use-pep517 -C --src --progress-bar`
- 各子命令一条：`flags_list_accepted` `flags_show_accepted` `flags_freeze_accepted` `flags_cache_accepted` `flags_config_accepted` `flags_check_accepted` `flags_debug_accepted` `flags_hash_accepted` `flags_completion_accepted` `flags_inspect_accepted` `flags_uninstall_accepted` `flags_download_accepted` `flags_wheel_accepted`
- `version_flag`：`--version` / `-V` / `list --version` 三种写法都 rc=0 且带版本号

`install`、`download`、`wheel` 带 `--no-index` 或 `--require-hashes` 时按设计必然失败（解析不到包 / 未 pin 版本），所以这三条期望 `-Exit 'nonzero'`，再用 `-Reject` 兜住参数被拒的情况。`flags_config_accepted` 会写 editor 键，用 `-Env @{ 'PIP_CONFIG_FILE' = '{TMP}\pip.ini' }` 指到用例自己的 ini。

语义：

- `exclude_list` `exclude_freeze`：`--exclude pip` 后 `pip==` 行为 0，validate 里再跑一次不带 `--exclude` 的证明基线里有
- `cache_abspath`：`cache --format abspath dir` 只输出一行绝对路径且等于 `PIP_CACHE_DIR`；`--format human dir` 与裸 `cache dir` 输出逐字一致
- `require_hashes_download`：未 pin 的 requirements 触发 `must have their versions pinned with ==`
- `pep668_guard`：setup 造 `<TMP>\pfx\Lib\EXTERNALLY-MANAGED` 与 `lib\python3.12\EXTERNALLY-MANAGED`，`--prefix` 下安装被 `externally-managed-environment` 拦住，validate 里加 `--break-system-packages` 后该文案必须消失
- `trusted_host_global_position`：`rip --trusted-host x show pip` 与 `rip show --trusted-host x pip` 都 rc=0

## TLS 用例（net）

- `tls_verify_default`：`index versions six -i https://self-signed.badssl.com/simple --no-mirror-auto` 必须非 0 退出且输出含 `UnknownIssuer`
- `tls_trusted_host_skips`：同上加 `--trusted-host self-signed.badssl.com`，必须出现 `unverified certificate` 的 WARNING 且不再出现 `UnknownIssuer`（站点上没这个项目，所以 HTTP 报错也算通过，rc 不限）

`--no-mirror-auto` 是必须的：不加时 rip 会回退到镜像源拿到结果，rc 变 0，就不能证明证书校验生效了。两条都带 `-SkipMatch`，网络/DNS 不通或站点 5xx 时判 SKIP；另外还用 `-SkipIf` 先 TCP 探一次 `self-signed.badssl.com:443`（5 秒），TCP 不通直接 SKIP。badssl 有时 TCP 通但握手极慢，rip 自己要卡到连接超时（实测 90 秒没回来），所以两条超时给到 180 秒——慢到这个地步再让 `-SkipMatch` 兜住，而不是让 harness 杀掉判 FAIL。

探测只用 TCP 不用 SslStream：SslStream 的证书回调跑在别的线程上，PS 5.1 的 scriptblock 在那里没有 runspace，会直接抛异常。

## 怎么看报告

tests/e2e/report.md：汇总表 + 每条用例的命令、expect、退出码、输出前 40 行。

## 怎么加用例

在 tests/e2e/cases.ps1 的 Get-RipCases 里加一条 New-Case，参数：

- `-Name`：用例名，`-Filter` 匹配的就是它
- `-Arg`：命令行参数数组，可含占位符
- `-Tags @('net')`：真走网络的打 net
- `-Exit`：期望退出码，`0` 或 `0,1` 或 `nonzero`
- `-Expect`：正则数组，每个都要匹配（忽略大小写、逐行）
- `-Reject`：正则数组，一个都不能匹配（区分大小写）
- `-SkipMatch`：正则数组，命中就判 SKIP 而不是 FAIL
- `-Setup` / `-Teardown` / `-Validate` / `-SkipIf`：脚本块，参数 `param($ctx)` 或 `param($ctx, $out)`；Validate 返回非空字符串即 FAIL
- `-Env`：用例级环境变量覆盖，空串表示删除该变量
- `-Exe`：`rip`（默认）/ `venvpy` / `py`

占位符：`{ROOT}` `{RIP}` `{VENV}` `{PY}` `{TMP}` `{DL}` `{TGT}` `{CFG}` `{CACHE}`。

`$ctx` 里除了各路径还有 `Mirrors`（用户真实 mirrors.json 的路径）。mirror 用例不拿它改配置，只在 validate 里比一次 sha256，证明真实文件没被动过。

setup/teardown 里跑 rip 用 `Invoke-RipStep -Arg @('install','six') -ctx $ctx`，它返回 `@{ rc; out; err }`。
