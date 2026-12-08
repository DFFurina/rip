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

每条用例有独立临时目录 .e2e\tmp\<用例名>，install 类用例跑完会把 six 卸掉；单条用例 180 秒超时，超了 taskkill /T /F 杀进程树并判 FAIL。默认跑完删掉 .e2e\venv。

## mirror 用例的配置隔离

`APPDATA` 没用：rip 用 `dirs::config_dir()`，Windows 上走 Known Folder API，把 APPDATA 指到临时目录它照样写真实路径（实测）。

现在用 rip 的 `RIP_MIRRORS_FILE`（整条路径；`RIP_CONFIG_DIR` 给目录也行）：mirror_* 用例统一 `-Env $mirEnv`，把 store 指到自己 `{TMP}\mirrors.json`，运行期间一次都不碰用户真实配置，所以也没有 teardown 还原。

兜底守卫还在：整轮开跑前把真实文件备份到 .e2e\proof\，finally 里比 sha256，变了就还原、时间也还原。隔离到位后它只会被 net 用例的 `install` 触发——install 成功会 `mark_main` 回写主源的 last_ok/last_check（既有行为，不是用例污染）。report.md 里 `mirrorsFileInjected` 那几行把这两种情况写清。

## mirror / 下载并发用例

离线：`help_mirror_cmd` `help_mirror_subcmd` `mirror_help_flag` `mirror_list_table` `mirror_bare_list` `mirror_list_json` `mirror_current` `mirror_add` `mirror_config_dir_env` `mirror_add_duplicate` `mirror_remove_missing` `mirror_use` `mirror_disable` `mirror_enable` `mirror_force_unknown` `completion_bash_mirror` `help_jobs_flags` `install_alias_no_parallel`

联网（net）：`install_jobs4` `install_single_thread` `install_jobs4_verbose` `mirror_test_rounds1`（单条给了 90s 超时，测 6 个源）

只跑这些：`-Filter 'mirror|jobs|help_'`。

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
