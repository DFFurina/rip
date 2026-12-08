# tests/e2e/cases.ps1 —— rip 验收用例表，由 run_e2e.ps1 dot-source 后调用 Get-RipCases
# 用例字段：name / args / expect_exit / expect_regex / reject_regex / skip_match /
#           tags / exe / cwd / env / stdin / timeout / setup / teardown / validate / skip_if
# 占位符在运行期替换：{ROOT} {RIP} {VENV} {PY} {TMP} {DL} {TGT} {CFG} {CACHE}
# setup/teardown/validate/skip_if 是脚本块，参数 param($ctx) 或 param($ctx, $out)，$ctx 里带各路径
# expect_regex 匹配时忽略大小写，reject_regex 区分大小写

function New-Case {
    param(
        [Parameter(Mandatory = $true)][string]$Name,
        [string[]]$Arg = @(),
        [string[]]$Tags = @(),
        [string[]]$Exit = @('0'),
        [string[]]$Expect = @(),
        [string[]]$Reject = @(),
        [string[]]$SkipMatch = @(),
        [string]$Exe = 'rip',
        [string]$Cwd = '',
        [hashtable]$Env = $null,
        [string]$Stdin = '',
        [int]$Timeout = 180000,
        $Setup = $null,
        $Teardown = $null,
        $Validate = $null,
        $SkipIf = $null
    )
    return @{
        name         = $Name
        args         = @($Arg)
        tags         = @($Tags)
        expect_exit  = @($Exit)
        expect_regex = @($Expect)
        reject_regex = @($Reject)
        skip_match   = @($SkipMatch)
        exe          = $Exe
        cwd          = $Cwd
        env          = $Env
        stdin        = $Stdin
        timeout      = $Timeout
        setup        = $Setup
        teardown     = $Teardown
        validate     = $Validate
        skip_if      = $SkipIf
    }
}

# 往 venv 装 six，失败就抛给用例判定
$setupInstallSix = {
    param($ctx)
    $r = Invoke-RipStep -Arg @('install', '--no-deps', 'six') -ctx $ctx
    if ($r.rc -ne 0) { throw ('setup install six rc=' + $r.rc) }
}

# 从 venv 卸 six，失败忽略
$teardownDropSix = {
    param($ctx)
    Invoke-RipStep -Arg @('uninstall', '-y', 'six') -ctx $ctx | Out-Null
}

# 断言 venv 里没有 six，用于 --dry-run 后校验和 --no-index 前置清理
$dropSixQuiet = {
    param($ctx)
    Invoke-RipStep -Arg @('uninstall', '-y', 'six') -ctx $ctx | Out-Null
}

# mirror 用例的隔离：rip 支持 RIP_MIRRORS_FILE（整条路径），用例把它指到自己 {TMP} 下的
# 临时文件，运行期间完全不碰用户真实 mirrors.json，也不需要 teardown 还原。
# $ctx.Mirrors（真实路径）只用于「真实文件 sha256 前后一致」这类硬断言。
$mirEnv = @{ 'RIP_MIRRORS_FILE' = '{TMP}\mirrors.json' }

# 在用例的临时 store 里预置一个源；失败就抛给用例
function Add-TempMirror {
    param($ctx, [string]$name, [string]$url, [int]$prio = 5)
    $r = Invoke-RipStep -Arg @('mirror', 'add', $name, $url, '--priority', [string]$prio) -ctx $ctx
    if ($r.rc -ne 0) { throw ('setup mirror add ' + $name + ' rc=' + $r.rc) }
}

# 记下真实文件的 sha256，validate 里比一次前后是否一致
$snapRealSha = {
    param($ctx)
    if (Test-Path -LiteralPath $ctx.Mirrors) { $ctx.RealSha = (Get-FileHash -LiteralPath $ctx.Mirrors -Algorithm SHA256).Hash }
}

function Get-RipCases {
    return @(

        # ---- 元信息 ----
        (New-Case -Name 'version' -Arg @('--version') `
            -Expect @('\brip\b', '\d+\.\d+\.\d+'))

        (New-Case -Name 'help' -Arg @('--help') `
            -Expect @('(?i)usage', '(?i)install', '(?i)uninstall', '(?i)\blist\b', '(?i)\bshow\b', '(?i)\bfreeze\b'))

        (New-Case -Name 'help_install_flag' -Arg @('install', '--help') `
            -Expect @('(?i)usage', '(?i)--target', '(?i)--no-deps'))

        (New-Case -Name 'help_subcmd' -Arg @('help', 'install') `
            -Expect @('(?i)(usage|options)'))

        # ---- list ----
        (New-Case -Name 'list' -Arg @('list') `
            -Expect @('(?i)package', '(?m)^pip\s'))

        (New-Case -Name 'list_json' -Arg @('list', '--format=json') `
            -Expect @('^\s*\[', '"name"', '"version"') `
            -Reject @('(?i)traceback') `
            -Validate {
                param($ctx, $out)
                try { $o = $out | ConvertFrom-Json } catch { return ('not json: ' + $_.Exception.Message) }
                if ($null -eq $o) { return 'json empty' }
                if (-not ($o | Where-Object { $_.name -eq 'pip' })) { return 'pip missing in json list' }
                return ''
            })

        (New-Case -Name 'list_freeze' -Arg @('list', '--format=freeze') `
            -Expect @('(?m)^pip==\d'))

        (New-Case -Name 'list_outdated' -Tags @('net') -Arg @('list', '--outdated') `
            -Expect @('(?i)package') `
            -SkipMatch @('(?i)(could not find|connection|timed out|timeout|ssl|proxy|temporary failure|network)'))

        # ---- freeze ----
        # pip 默认 freeze 排除 pip/setuptools/wheel/distribute，只有 --all 才包含；
        # 装一个 six 才能同时验证"该列的列出来、该排除的排除掉"
        (New-Case -Name 'freeze' -Tags @('net') -Arg @('freeze') `
            -Setup $setupInstallSix -Teardown $teardownDropSix `
            -Expect @('(?m)^six==\d') `
            -Reject @('(?i)(traceback|warning)', '(?m)^pip==\d'))

        (New-Case -Name 'freeze_all' -Arg @('freeze', '--all') `
            -Expect @('(?m)^pip==\d'))

        # ---- show ----
        (New-Case -Name 'show_pip' -Arg @('show', 'pip') `
            -Expect @('(?m)^Name:\s*pip', '(?m)^Version:\s*\S+', '(?m)^Summary:', '(?m)^Location:'))

        (New-Case -Name 'show_files' -Arg @('show', '--files', 'pip') `
            -Expect @('(?m)^Name:\s*pip', '(?m)^Files:'))

        (New-Case -Name 'show_missing' -Arg @('show', 'xyzzy12345') -Exit 'nonzero' `
            -Expect @('(?i)(warning|error)'))

        # ---- check ----
        (New-Case -Name 'check' -Arg @('check') `
            -Expect @('(?i)no broken requirements found'))

        # ---- config（PIP_CONFIG_FILE 指向 .e2e 下的临时 ini，不碰用户配置）----
        (New-Case -Name 'config_list' -Arg @('config', '--list'))

        # 与真 pip 一致：键未设置时 exit 1 + "No such key"
        (New-Case -Name 'config_get_index_url' -Arg @('config', '--get', 'global.index-url') -Exit 'nonzero' `
            -Expect @('(?i)no such key'))

        (New-Case -Name 'config_set_timeout' -Arg @('config', '--set', 'global.timeout', '30'))

        (New-Case -Name 'config_get_timeout' -Arg @('config', '--get', 'global.timeout') `
            -Expect @('(?m)^30\s*$'))

        (New-Case -Name 'config_unset_timeout' -Arg @('config', '--unset', 'global.timeout'))

        (New-Case -Name 'config_get_timeout_after_unset' -Arg @('config', '--get', 'global.timeout') -Exit 'nonzero' `
            -Expect @('(?i)no such key') `
            -Reject @('(?m)^30\s*$'))

        # ---- cache ----
        (New-Case -Name 'cache_dir' -Arg @('cache', 'dir') `
            -Expect @('[A-Za-z]:\\'))

        (New-Case -Name 'cache_info' -Arg @('cache', 'info') `
            -Expect @('(?i)(cache|dir|size|files)'))

        (New-Case -Name 'cache_list' -Arg @('cache', 'list'))

        (New-Case -Name 'cache_purge' -Arg @('cache', 'purge'))

        # ---- debug ----
        (New-Case -Name 'debug_verbose' -Arg @('debug', '--verbose') `
            -Expect @('(?i)python', '(?i)(version|implementation)'))

        (New-Case -Name 'debug_list_installed' -Arg @('debug', '--list-installed') `
            -Expect @('(?i)pip'))

        # ---- hash ----
        (New-Case -Name 'hash' -Arg @('hash', '{TMP}\hash.bin') `
            -Setup {
                param($ctx)
                $f = Join-Path $ctx.Tmp 'hash.bin'
                Set-Content -LiteralPath $f -Value 'the quick brown fox jumps over the lazy dog' -Encoding ASCII
                $ctx.File = $f
            } `
            -Validate {
                param($ctx, $out)
                $exp = (Get-FileHash -Algorithm SHA256 -LiteralPath $ctx.File).Hash.ToLower()
                if (($out -replace '\s', '').ToLower() -notmatch $exp) { return ('sha256 ' + $exp + ' not in output') }
                return ''
            })

        (New-Case -Name 'hash_algorithm' -Arg @('hash', '-a', 'sha256', '{TMP}\hash.bin') `
            -Setup {
                param($ctx)
                $f = Join-Path $ctx.Tmp 'hash.bin'
                Set-Content -LiteralPath $f -Value 'the quick brown fox jumps over the lazy dog' -Encoding ASCII
                $ctx.File = $f
            } `
            -Validate {
                param($ctx, $out)
                $exp = (Get-FileHash -Algorithm SHA256 -LiteralPath $ctx.File).Hash.ToLower()
                if (($out -replace '\s', '').ToLower() -notmatch $exp) { return ('sha256 ' + $exp + ' not in output') }
                return ''
            })

        # ---- mirror 子命令（离线；一律用 $mirEnv 把 store 指到用例自己的临时文件）----
        (New-Case -Name 'help_mirror_cmd' -Arg @('--help') `
            -Expect @('(?m)^\s{2}mirror\s{2,}Manage package index mirrors') `
            -Validate {
                param($ctx, $out)
                $ls = $out -split "`r?`n"
                $st = -1
                for ($i = 0; $i -lt $ls.Count; $i++) { if ($ls[$i].Trim() -eq 'Commands:') { $st = $i; break } }
                if ($st -lt 0) { return 'no Commands: section in --help' }
                $names = @()
                for ($i = $st + 1; $i -lt $ls.Count; $i++) {
                    if ($ls[$i].Trim() -eq '') { break }
                    if ($ls[$i] -match '^\s{2}(\S+)\s{2,}') { $names += $Matches[1] }
                }
                if ($names.Count -ne 19) { return ('subcommand count ' + $names.Count + ', expect 19') }
                if ($names -notcontains 'mirror') { return 'mirror not in command list' }
                return ''
            })

        (New-Case -Name 'help_mirror_subcmd' -Arg @('help', 'mirror') `
            -Expect @('(?i)usage', '(?m)^\s{2}list\s{2,}', '(?m)^\s{2}add\s{2,}', '(?m)^\s{2}remove\s{2,}',
                '(?m)^\s{2}enable\s{2,}', '(?m)^\s{2}disable\s{2,}', '(?m)^\s{2}use\s{2,}',
                '(?m)^\s{2}test\s{2,}', '(?m)^\s{2}current\s{2,}'))

        (New-Case -Name 'mirror_help_flag' -Arg @('mirror', '--help') `
            -Expect @('(?i)usage', '(?m)^\s{2}list\s{2,}', '(?m)^\s{2}add\s{2,}', '(?m)^\s{2}remove\s{2,}',
                '(?m)^\s{2}enable\s{2,}', '(?m)^\s{2}disable\s{2,}', '(?m)^\s{2}use\s{2,}',
                '(?m)^\s{2}test\s{2,}', '(?m)^\s{2}current\s{2,}'))

        (New-Case -Name 'mirror_list_table' -Arg @('mirror', 'list') `
            -Env $mirEnv `
            -Expect @('(?m)^Name\s+URL\s+Priority\b', '(?m)^pypi\s+https://pypi\.org/simple\b'))

        (New-Case -Name 'mirror_bare_list' -Arg @('mirror') `
            -Env $mirEnv `
            -Expect @('(?m)^Name\s+URL\s+Priority\b', '(?m)^pypi\s'))

        (New-Case -Name 'mirror_list_json' -Arg @('mirror', 'list', '--json') `
            -Env $mirEnv `
            -Expect @('(?m)^\s*\{', '"default"', '"mirrors"') `
            -Reject @('(?i)traceback') `
            -Validate {
                param($ctx, $out)
                try { $o = $out | ConvertFrom-Json } catch { return ('not json: ' + $_.Exception.Message) }
                if ($null -eq $o) { return 'json empty' }
                if (@($o.mirrors).Count -lt 6) { return ('mirrors count ' + @($o.mirrors).Count + ' < 6') }
                if (-not $o.default) { return 'no default mirror in json' }
                return ''
            })

        (New-Case -Name 'mirror_current' -Arg @('mirror', 'current') `
            -Env $mirEnv `
            -Expect @('(?m)^Default:\s+\S+', '(?m)^Auto:\s+(on|off)\s*$', '(?m)^Order:\s*$'))

        (New-Case -Name 'mirror_add' -Arg @('mirror', 'add', 'e2e-probe', 'https://pypi.org/simple', '--priority', '5') `
            -Env $mirEnv `
            -Setup $snapRealSha `
            -Expect @('(?i)writing to') `
            -Validate {
                param($ctx, $out)
                $inj = Join-Path $ctx.Tmp 'mirrors.json'
                if ($out -notmatch [regex]::Escape($inj)) { return ('write path not ' + $inj) }
                if ($out -match [regex]::Escape($ctx.Mirrors)) { return 'wrote to the real user config' }
                $r = Invoke-RipStep -Arg @('mirror', 'list') -ctx $ctx
                if ($r.rc -ne 0) { return ('mirror list rc=' + $r.rc) }
                if (($r.out + $r.err) -notmatch '(?m)^e2e-probe\s') { return 'e2e-probe not in mirror list' }
                try { $o = Get-Content -LiteralPath $inj -Raw | ConvertFrom-Json } catch { return ('temp store unreadable: ' + $_.Exception.Message) }
                $m = @($o.mirrors | Where-Object { $_.name -eq 'e2e-probe' })
                if ($m.Count -ne 1) { return ('e2e-probe persisted x' + $m.Count) }
                if ($m[0].priority -ne 5) { return ('priority ' + $m[0].priority + ', expect 5') }
                if ($m[0].url -ne 'https://pypi.org/simple') { return ('url ' + $m[0].url) }
                if (-not $m[0].enabled) { return 'e2e-probe not enabled' }
                if ($ctx.RealSha) {
                    $now = (Get-FileHash -LiteralPath $ctx.Mirrors -Algorithm SHA256).Hash
                    if ($now -ne $ctx.RealSha) { return 'real user mirrors.json changed' }
                }
                return ''
            })

        # RIP_CONFIG_DIR 给目录：落到 <dir>\rip\mirrors.json
        (New-Case -Name 'mirror_config_dir_env' -Arg @('mirror', 'add', 'e2e-cfg', 'https://example.com/simple') `
            -Env @{ 'RIP_CONFIG_DIR' = '{TMP}\cfg' } `
            -Setup $snapRealSha `
            -Expect @('(?i)writing to') `
            -Validate {
                param($ctx, $out)
                $inj = Join-Path $ctx.Tmp 'cfg\rip\mirrors.json'
                if ($out -notmatch [regex]::Escape($inj)) { return ('write path not ' + $inj) }
                if (-not (Test-Path -LiteralPath $inj)) { return 'temp store not created' }
                if ($ctx.RealSha) {
                    $now = (Get-FileHash -LiteralPath $ctx.Mirrors -Algorithm SHA256).Hash
                    if ($now -ne $ctx.RealSha) { return 'real user mirrors.json changed' }
                }
                return ''
            })

        (New-Case -Name 'mirror_add_duplicate' -Exit 'nonzero' `
            -Arg @('mirror', 'add', 'e2e-dup', 'https://example.com/simple') `
            -Env $mirEnv `
            -Setup { param($ctx) Add-TempMirror $ctx 'e2e-dup' 'https://example.com/simple' 7 } `
            -Expect @('(?i)already exists', 'e2e-dup'))

        (New-Case -Name 'mirror_remove_missing' -Arg @('mirror', 'remove', 'e2e-not-here') -Exit 'nonzero' `
            -Env $mirEnv `
            -Expect @('(?i)no such mirror', 'e2e-not-here'))

        (New-Case -Name 'mirror_use' -Arg @('mirror', 'use', 'e2e-use') `
            -Env $mirEnv `
            -Setup { param($ctx) Add-TempMirror $ctx 'e2e-use' 'https://example.com/simple' } `
            -Expect @('(?i)writing to') `
            -Validate {
                param($ctx, $out)
                $r = Invoke-RipStep -Arg @('mirror', 'current') -ctx $ctx
                if ($r.rc -ne 0) { return ('mirror current rc=' + $r.rc) }
                if (($r.out + $r.err) -notmatch '(?m)^Default:\s*e2e-use\s*$') { return 'Default is not e2e-use' }
                return ''
            })

        (New-Case -Name 'mirror_disable' -Arg @('mirror', 'disable', 'e2e-toggle') `
            -Env $mirEnv `
            -Setup { param($ctx) Add-TempMirror $ctx 'e2e-toggle' 'https://example.com/simple' } `
            -Expect @('(?i)writing to') `
            -Validate {
                param($ctx, $out)
                $r = Invoke-RipStep -Arg @('mirror', 'list') -ctx $ctx
                if (($r.out + $r.err) -notmatch '(?m)^e2e-toggle\s+\S+\s+\d+\s+no\s') { return 'e2e-toggle not disabled' }
                return ''
            })

        (New-Case -Name 'mirror_enable' -Arg @('mirror', 'enable', 'e2e-toggle') `
            -Env $mirEnv `
            -Setup {
                param($ctx)
                Add-TempMirror $ctx 'e2e-toggle' 'https://example.com/simple'
                $r = Invoke-RipStep -Arg @('mirror', 'disable', 'e2e-toggle') -ctx $ctx
                if ($r.rc -ne 0) { throw ('setup mirror disable rc=' + $r.rc) }
            } `
            -Expect @('(?i)writing to') `
            -Validate {
                param($ctx, $out)
                $r = Invoke-RipStep -Arg @('mirror', 'list') -ctx $ctx
                if (($r.out + $r.err) -notmatch '(?m)^e2e-toggle\s+\S+\s+\d+\s+yes\s') { return 'e2e-toggle not enabled' }
                return ''
            })

        (New-Case -Name 'mirror_force_unknown' -Arg @('install', '--mirror', 'e2e-nope', 'six') -Exit 'nonzero' `
            -Env $mirEnv `
            -Expect @('(?i)no such mirror', 'e2e-nope') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        (New-Case -Name 'completion_bash_mirror' -Arg @('completion', '--bash') `
            -Expect @('(?i)\bmirror\b'))

        (New-Case -Name 'help_jobs_flags' -Arg @('--help') `
            -Expect @('-j, --jobs <N>', '(?i)--single-thread\b', '(?i)--mirror <NAME>', '(?i)--no-mirror-auto'))

        # --no-parallel-downloads 是 --single-thread 的隐藏别名，help 里不列，只能这样验它能被解析
        (New-Case -Name 'install_alias_no_parallel' -Arg @('install', '--no-parallel-downloads', '--no-index', 'six') -Exit 'nonzero' `
            -Setup $dropSixQuiet `
            -Expect @('(?i)(could not find|no matching distribution)') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        # ---- 网络用例 ----
        (New-Case -Name 'index_versions' -Tags @('net') -Arg @('index', 'versions', 'pip') `
            -Expect @('(?i)(available versions|latest)') `
            -SkipMatch @('(?i)(could not find|connection|timed out|timeout|ssl|proxy|temporary failure|network is unreachable)'))

        (New-Case -Name 'search' -Tags @('net') -Arg @('search', 'requests') `
            -Expect @('(?i)requests') `
            -SkipMatch @('(?i)(403|xmlrpc|not supported|disabled|connection|timed out|timeout|ssl|proxy|network)'))

        (New-Case -Name 'download_no_deps' -Tags @('net') -Arg @('download', '--no-deps', '-d', '{DL}', 'six') `
            -SkipMatch @('(?i)(could not find|connection|timed out|timeout|ssl|proxy|network)') `
            -Validate {
                param($ctx, $out)
                $h = @(Get-ChildItem -LiteralPath $ctx.Dl -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^six-' -and $_.Name -match '\.(whl|tar\.gz|zip)$' })
                if ($h.Count -eq 0) { return ('no six archive in ' + $ctx.Dl) }
                return ''
            })

        (New-Case -Name 'wheel_no_deps' -Tags @('net') -Arg @('wheel', '--no-deps', '-w', '{DL}', 'six') `
            -SkipMatch @('(?i)(could not find|connection|timed out|timeout|ssl|proxy|network)') `
            -Validate {
                param($ctx, $out)
                $h = @(Get-ChildItem -LiteralPath $ctx.Dl -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^six-' -and $_.Name -match '\.whl$' })
                if ($h.Count -eq 0) { return ('no six wheel in ' + $ctx.Dl) }
                return ''
            })

        (New-Case -Name 'install_dry_run' -Tags @('net') -Arg @('install', '--dry-run', 'six') `
            -Setup $dropSixQuiet `
            -Expect @('(?i)(would install|dry.run)') `
            -SkipMatch @('(?i)(could not find|connection|timed out|timeout|ssl|proxy|network)') `
            -Validate {
                param($ctx, $out)
                $r = Invoke-Proc -Path $ctx.Py -Arg @('-c', "import importlib.util,sys; sys.exit(0 if importlib.util.find_spec('six') else 3)") -Cwd $ctx.Root -Timeout 60000
                if ($r.rc -eq 0) { return 'six got installed by --dry-run' }
                return ''
            })

        (New-Case -Name 'install_target' -Tags @('net') -Arg @('install', '--target', '{TGT}', '--no-deps', 'six') `
            -Env @{ 'RIP_TARGET' = ''; 'VIRTUAL_ENV' = '' } `
            -SkipMatch @('(?i)(could not find|connection|timed out|timeout|ssl|proxy|network)') `
            -Validate {
                param($ctx, $out)
                $h = @(Get-ChildItem -LiteralPath $ctx.Tgt -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^six(\.py)?$' -or $_.Name -match '^six-.*\.dist-info$' })
                if ($h.Count -eq 0) { return ('no six under ' + $ctx.Tgt) }
                return ''
            } `
            -Teardown {
                param($ctx)
                Remove-Item -LiteralPath $ctx.Tgt -Recurse -Force -ErrorAction SilentlyContinue
            })

        (New-Case -Name 'install_no_index' -Arg @('install', '--no-index', 'six') -Exit 'nonzero' `
            -Setup $dropSixQuiet `
            -Expect @('(?i)(error|could not find|no matching distribution)'))

        (New-Case -Name 'install_requirements' -Tags @('net') -Arg @('install', '-r', '{TMP}\requirements.txt') `
            -Setup {
                param($ctx)
                Set-Content -LiteralPath (Join-Path $ctx.Tmp 'requirements.txt') -Value 'six' -Encoding ASCII
            } `
            -Expect @('(?i)(successfully installed|already satisfied)') `
            -SkipMatch @('(?i)(could not find|connection|timed out|timeout|ssl|proxy|network)') `
            -Teardown $teardownDropSix)

        (New-Case -Name 'install_missing_package' -Tags @('net') -Arg @('install', 'xyzzy12345-zzz-not-a-package') -Exit 'nonzero' `
            -Expect @('(?i)error') `
            -SkipMatch @('(?i)(connection|timed out|timeout|ssl|proxy|network)'))

        (New-Case -Name 'install_repeat' -Tags @('net') -Arg @('install', '--no-deps', 'six') `
            -Setup $setupInstallSix `
            -Expect @('(?i)already satisfied') `
            -Teardown $teardownDropSix)

        (New-Case -Name 'uninstall_installed' -Tags @('net') -Arg @('uninstall', '-y', 'six') `
            -Setup $setupInstallSix `
            -Expect @('(?i)successfully uninstalled') `
            -Teardown $teardownDropSix)

        # 与真 pip 一致：未安装时 exit 0 + WARNING: Skipping ... as it is not installed.
        (New-Case -Name 'uninstall_missing' -Arg @('uninstall', '-y', 'xyzzy12345') `
            -Setup $dropSixQuiet `
            -Expect @('(?i)skipping.*not installed'))

        # ---- 默认多线程下载 / mirror 测速（联网）----
        (New-Case -Name 'install_jobs4' -Tags @('net') -Arg @('install', '-j', '4', '--target', '{TGT}', '--no-deps', 'six') `
            -Env @{ 'RIP_TARGET' = ''; 'VIRTUAL_ENV' = ''; 'RIP_JOBS' = '' } `
            -Expect @('(?i)successfully installed') `
            -SkipMatch @('(?i)(could not find|connection|timed out|timeout|ssl|proxy|network)') `
            -Validate {
                param($ctx, $out)
                $h = @(Get-ChildItem -LiteralPath $ctx.Tgt -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^six(\.py)?$' -or $_.Name -match '^six-.*\.dist-info$' })
                if ($h.Count -eq 0) { return ('no six under ' + $ctx.Tgt) }
                return ''
            } `
            -Teardown {
                param($ctx)
                Remove-Item -LiteralPath $ctx.Tgt -Recurse -Force -ErrorAction SilentlyContinue
            })

        (New-Case -Name 'install_single_thread' -Tags @('net') -Arg @('install', '--single-thread', '--target', '{TGT}', '--no-deps', 'six') `
            -Env @{ 'RIP_TARGET' = ''; 'VIRTUAL_ENV' = ''; 'RIP_JOBS' = '' } `
            -Expect @('(?i)successfully installed') `
            -SkipMatch @('(?i)(could not find|connection|timed out|timeout|ssl|proxy|network)') `
            -Validate {
                param($ctx, $out)
                $h = @(Get-ChildItem -LiteralPath $ctx.Tgt -ErrorAction SilentlyContinue | Where-Object { $_.Name -match '^six(\.py)?$' -or $_.Name -match '^six-.*\.dist-info$' })
                if ($h.Count -eq 0) { return ('no six under ' + $ctx.Tgt) }
                return ''
            } `
            -Teardown {
                param($ctx)
                Remove-Item -LiteralPath $ctx.Tgt -Recurse -Force -ErrorAction SilentlyContinue
            })

        (New-Case -Name 'install_jobs4_verbose' -Tags @('net') -Arg @('install', '-v', '-j', '4', '--target', '{TGT}', '--no-deps', 'six') `
            -Env @{ 'RIP_TARGET' = ''; 'VIRTUAL_ENV' = ''; 'RIP_JOBS' = '' } `
            -Expect @('(?i)using 4 parallel downloads') `
            -SkipMatch @('(?i)(could not find|connection|timed out|timeout|ssl|proxy|network)') `
            -Teardown {
                param($ctx)
                Remove-Item -LiteralPath $ctx.Tgt -Recurse -Force -ErrorAction SilentlyContinue
            })

        (New-Case -Name 'mirror_test_rounds1' -Tags @('net') -Arg @('mirror', 'test', '--rounds', '1') -Timeout 90000 `
            -Env $mirEnv `
            -Expect @('(?i)testing \d+ mirrors', '(?i)Fastest:') `
            -SkipMatch @('(?m)^Fastest: none\s*$') `
            -Validate {
                param($ctx, $out)
                $ok = @($out -split "`r?`n" | Where-Object { $_ -match '\sok\s*$' })
                if ($ok.Count -lt 1) { return 'no mirror probed ok' }
                return ''
            })

        # ---- 兼容面 ----
        (New-Case -Name 'py_module_version' -Exe 'py' -Arg @('-m', 'rip_cli', '--version') `
            -Expect @('\d+\.\d+\.\d+') `
            -SkipIf {
                param($ctx)
                if (-not $script:sysPy) { return 'python not in PATH' }
                $r = Invoke-Proc -Path $script:sysPy -Arg @('-c', 'import rip_cli') -Cwd $ctx.Root -Timeout 60000
                if ($r.rc -ne 0) { return 'rip_cli module not importable' }
                return ''
            })
    )
}
