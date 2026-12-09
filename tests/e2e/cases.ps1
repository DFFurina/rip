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

# TLS 用例的前置探测：badssl 有时 TCP 通但握手极慢，rip 自己会卡到连接超时（实测 90 秒没回来）。
# 这里只探 TCP 通不通，握手卡顿交给用例自己的 180 秒超时兜底。
# 不用 SslStream 握手做探测：它的证书回调跑在别的线程上，PS 5.1 的 scriptblock 在那里没有 runspace
$tlsSkipIf = {
    param($ctx)
    $c = New-Object System.Net.Sockets.TcpClient
    try {
        $ar = $c.BeginConnect('self-signed.badssl.com', 443, $null, $null)
        if (-not $ar.AsyncWaitHandle.WaitOne(5000, $false)) { return 'tcp connect timeout' }
        $c.EndConnect($ar)
        return ''
    }
    catch { return ('tcp connect failed: ' + $_.Exception.Message) }
    finally { $c.Close() }
}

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

        # ---- pip 选项面接受（离线）----
        # 全局参数堆在一条命令里，只断言不出现 unexpected argument
        (New-Case -Name 'flags_global_accepted' -Timeout 60000 `
            -Arg @('--cache-dir', '{TMP}', '--no-input', '--debug', '--use-feature', 'x', '--use-deprecated', 'y',
                '--exists-action', 'w', '--keyring-provider', 'subprocess', '--no-python-version-warning',
                '--trusted-host', 'example.com', '--no-color', 'config', '--list') `
            -Expect @('(?m)^config\.file=') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        # --no-index 下解析不到 six 才是对的，所以期望 rc=nonzero，Reject 再兜一层
        (New-Case -Name 'flags_install_accepted' -Timeout 60000 -Exit 'nonzero' `
            -Arg @('install', '--no-index', '--dry-run', '--break-system-packages', '--upgrade-strategy', 'eager',
                '--prefer-binary', '--root-user-action', 'ignore', '--ignore-requires-python', '--compile', '--no-clean',
                '--check-build-dependencies', '--no-warn-conflicts', '--use-pep517', '-C', 'k=v', '--src', '{TMP}\src',
                '--progress-bar', 'raw', 'six') `
            -Expect @('(?i)(could not find|no matching distribution)') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        # 下面十几条各挑子命令里之前会被拒的参数，只验能被解析
        (New-Case -Name 'flags_list_accepted' -Timeout 60000 `
            -Arg @('list', '-i', 'https://pypi.org/simple', '--extra-index-url', 'https://pypi.org/simple',
                '-f', '{TMP}', '--no-index', '--exclude', 'pip', '--trusted-host', 'x') `
            -Expect @('(?m)^Package\s+Version') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        (New-Case -Name 'flags_show_accepted' -Timeout 60000 `
            -Arg @('show', '--trusted-host', 'x', 'pip') `
            -Expect @('(?m)^Name:\s*pip') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        (New-Case -Name 'flags_freeze_accepted' -Timeout 60000 `
            -Arg @('freeze', '--all', '--exclude', 'pip', '--skip', 'setuptools', '--trusted-host', 'x') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        (New-Case -Name 'flags_cache_accepted' -Timeout 60000 `
            -Arg @('cache', '--format', 'abspath', 'dir') `
            -Expect @('(?m)^[A-Za-z]:\\') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        # 这条会写 editor 键，把配置指到用例自己的 ini，不碰共享的 PIP_CONFIG_FILE
        (New-Case -Name 'flags_config_accepted' -Timeout 60000 `
            -Arg @('config', '--editor', 'cmd', '--trusted-host', 'x', '--list') `
            -Env @{ 'PIP_CONFIG_FILE' = '{TMP}\pip.ini' } `
            -Expect @('(?m)^config\.file=') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        (New-Case -Name 'flags_check_accepted' -Timeout 60000 `
            -Arg @('check', '--trusted-host', 'x') `
            -Expect @('(?i)no broken requirements found') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        (New-Case -Name 'flags_debug_accepted' -Timeout 60000 `
            -Arg @('debug', '--trusted-host', 'x') `
            -Expect @('(?i)python version') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        (New-Case -Name 'flags_hash_accepted' -Timeout 60000 `
            -Arg @('hash', '--trusted-host', 'x', '{TMP}\hash.bin') `
            -Setup {
                param($ctx)
                Set-Content -LiteralPath (Join-Path $ctx.Tmp 'hash.bin') -Value 'e2e' -Encoding ASCII
            } `
            -Expect @('(?m)^--hash=sha256:[0-9a-fA-F]{64}') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        (New-Case -Name 'flags_completion_accepted' -Timeout 60000 `
            -Arg @('completion', '--bash', '--trusted-host', 'x') `
            -Expect @('(?i)complete ') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        (New-Case -Name 'flags_inspect_accepted' -Timeout 60000 `
            -Arg @('inspect', '--trusted-host', 'x') `
            -Expect @('"environment"') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        (New-Case -Name 'flags_uninstall_accepted' -Timeout 60000 `
            -Arg @('uninstall', '--trusted-host', 'x', '--break-system-packages', '--root-user-action', 'ignore',
                '-y', 'xyzzy12345') `
            -Expect @('(?i)skipping') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        # --require-hashes 下 six 未 pin 必然报错，所以期望 nonzero
        (New-Case -Name 'flags_download_accepted' -Timeout 60000 -Exit 'nonzero' `
            -Arg @('download', '--progress-bar', 'raw', '--require-hashes', '--prefer-binary', '--no-clean',
                '--check-build-dependencies', '--use-pep517', '--src', '{TMP}\src', '--ignore-requires-python',
                '-r', '{TMP}\requirements.txt', '-d', '{DL}') `
            -Setup {
                param($ctx)
                Set-Content -LiteralPath (Join-Path $ctx.Tmp 'requirements.txt') -Value 'six' -Encoding ASCII
            } `
            -Expect @('(?i)must have their versions pinned with ==') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        # 同样 --require-hashes + 未 pin，期望 nonzero；--no-index 保证这条离线
        (New-Case -Name 'flags_wheel_accepted' -Timeout 60000 -Exit 'nonzero' `
            -Arg @('wheel', '-c', '{TMP}\cons.txt', '--no-verify', '--build-option', 'x', '--progress-bar', 'raw',
                '--require-hashes', '-C', 'k=v', '--no-index', '-w', '{DL}', 'six') `
            -Setup {
                param($ctx)
                Set-Content -LiteralPath (Join-Path $ctx.Tmp 'cons.txt') -Value '# e2e' -Encoding ASCII
            } `
            -Expect @('(?i)(could not find|no matching distribution|must have their versions pinned)') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        # --cert/--client-cert 也吃：证书文件缺失时 rip 给 ignoring TLS options 的 WARNING，说明选项已被解析
        (New-Case -Name 'flags_tls_cert_accepted' -Timeout 60000 -Exit 'nonzero' `
            -Arg @('install', '--cert', '{TMP}\ca.pem', '--client-cert', '{TMP}\cc.pem', '--no-index', 'six') `
            -Expect @('(?i)ignoring TLS options') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        # --version 回归位：三种写法都要 rc=0 且带版本号
        (New-Case -Name 'version_flag' -Timeout 60000 `
            -Arg @('--version') `
            -Expect @('rip\s+\d+\.\d+\.\d+') `
            -Validate {
                param($ctx, $out)
                foreach ($a in @(@('-V'), @('list', '--version'))) {
                    $r = Invoke-RipStep -Arg $a -ctx $ctx
                    if ($r.rc -ne 0) { return (($a -join ' ') + ' rc=' + $r.rc) }
                    if (($r.out + $r.err) -notmatch '\d+\.\d+\.\d+') { return ('no version in ' + ($a -join ' ')) }
                }
                return ''
            })

        # ---- 选项语义（离线）----
        # --exclude pip 生效的基线：不带它时 pip 应该在
        (New-Case -Name 'exclude_list' -Timeout 60000 `
            -Arg @('list', '--exclude', 'pip', '--format=freeze') `
            -Reject @('(?m)^pip==') `
            -Validate {
                param($ctx, $out)
                $a = Invoke-RipStep -Arg @('list', '--format=freeze') -ctx $ctx
                if (($a.out + $a.err) -notmatch '(?m)^pip==\d') { return 'baseline list has no pip==' }
                return ''
            })

        (New-Case -Name 'exclude_freeze' -Timeout 60000 `
            -Arg @('freeze', '--all', '--exclude', 'pip', '--skip', 'setuptools') `
            -Reject @('(?m)^(pip|setuptools)==') `
            -Validate {
                param($ctx, $out)
                $a = Invoke-RipStep -Arg @('freeze', '--all') -ctx $ctx
                if (($a.out + $a.err) -notmatch '(?m)^pip==\d') { return 'baseline freeze has no pip==' }
                return ''
            })

        # abspath 只出路径一行；human 与不带 --format 的输出要一致
        (New-Case -Name 'cache_abspath' -Timeout 60000 `
            -Arg @('cache', '--format', 'abspath', 'dir') `
            -Expect @('(?m)^[A-Za-z]:\\') `
            -Validate {
                param($ctx, $out)
                $p = $out.Trim()
                if ($p -ne $ctx.Cache) { return ('abspath ' + $p + ' != ' + $ctx.Cache) }
                if (@($out -split "`r?`n" | Where-Object { $_.Trim() -ne '' }).Count -ne 1) { return 'not a single line' }
                $h = Invoke-RipStep -Arg @('cache', '--format', 'human', 'dir') -ctx $ctx
                $n = Invoke-RipStep -Arg @('cache', 'dir') -ctx $ctx
                if (($h.out + $h.err).Trim() -ne ($n.out + $n.err).Trim()) { return 'human != plain' }
                return ''
            })

        (New-Case -Name 'require_hashes_download' -Timeout 60000 -Exit 'nonzero' `
            -Arg @('download', '--require-hashes', '-r', '{TMP}\requirements.txt', '-d', '{DL}') `
            -Setup {
                param($ctx)
                Set-Content -LiteralPath (Join-Path $ctx.Tmp 'requirements.txt') -Value 'six' -Encoding ASCII
            } `
            -Expect @('(?i)must have their versions pinned with ==') `
            -Reject @('(?i)(unexpected argument|unrecognized)'))

        # --prefix 造出 EXTERNALLY-MANAGED；第二条带 --break-system-packages 就不再拦
        (New-Case -Name 'pep668_guard' -Timeout 60000 -Exit 'nonzero' `
            -Arg @('install', '--prefix', '{TMP}\pfx', '--no-index', 'six') `
            -Env @{ 'VIRTUAL_ENV' = ''; 'RIP_TARGET' = '' } `
            -Setup {
                param($ctx)
                $pfx = Join-Path $ctx.Tmp 'pfx'
                New-Item -ItemType Directory -Force -Path (Join-Path $pfx 'Lib'), (Join-Path $pfx 'lib\python3.12') | Out-Null
                Set-Content -LiteralPath (Join-Path $pfx 'Lib\EXTERNALLY-MANAGED') -Value 'e2e' -Encoding ASCII
                Set-Content -LiteralPath (Join-Path $pfx 'lib\python3.12\EXTERNALLY-MANAGED') -Value 'e2e' -Encoding ASCII
                $ctx.Pfx = $pfx
            } `
            -Expect @('(?i)externally-managed-environment') `
            -Reject @('(?i)(unexpected argument|unrecognized)') `
            -Validate {
                param($ctx, $out)
                $r = Invoke-RipStep -Arg @('install', '--prefix', $ctx.Pfx, '--no-index', '--break-system-packages', 'six') -ctx $ctx
                if ($r.rc -eq 0) { return 'second run unexpectedly succeeded' }
                if (($r.out + $r.err) -match '(?i)externally-managed-environment') { return 'still externally-managed with --break-system-packages' }
                if (($r.out + $r.err) -notmatch '(?i)(could not find|no matching distribution)') { return 'second run error text unexpected' }
                return ''
            })

        # --trusted-host 放全局位也能被吃下
        (New-Case -Name 'trusted_host_global_position' -Timeout 60000 `
            -Arg @('--trusted-host', 'x', 'show', 'pip') `
            -Expect @('(?m)^Name:\s*pip') `
            -Validate {
                param($ctx, $out)
                $r = Invoke-RipStep -Arg @('show', '--trusted-host', 'x', 'pip') -ctx $ctx
                if ($r.rc -ne 0) { return ('subcmd-position show rc=' + $r.rc) }
                if (($r.out + $r.err) -notmatch '(?m)^Name:\s*pip') { return 'subcmd-position show has no Name line' }
                return ''
            })

        # ---- TLS（走系统信任库 / --trusted-host 跳过校验）----
        # 自签站点默认必须被拒；--no-mirror-auto 保证不会回退到镜像拿到结果
        (New-Case -Name 'tls_verify_default' -Tags @('net') -Timeout 180000 -Exit 'nonzero' -SkipIf $tlsSkipIf `
            -Arg @('index', 'versions', 'six', '-i', 'https://self-signed.badssl.com/simple', '--no-mirror-auto') `
            -Expect @('UnknownIssuer') `
            -SkipMatch @('(?i)(name resolution|could not resolve|dns error|timed out|timeout|network is unreachable|connection refused|connect error|error sending request|returned status 5\d\d|proxy)'))

        (New-Case -Name 'tls_trusted_host_skips' -Tags @('net') -Timeout 180000 -Exit @('0', 'nonzero') -SkipIf $tlsSkipIf `
            -Arg @('index', 'versions', 'six', '-i', 'https://self-signed.badssl.com/simple', '--no-mirror-auto',
                '--trusted-host', 'self-signed.badssl.com') `
            -Expect @('unverified certificate') `
            -Reject @('UnknownIssuer') `
            -SkipMatch @('(?i)(name resolution|could not resolve|dns error|timed out|timeout|network is unreachable|connection refused|connect error|error sending request|returned status 5\d\d|proxy)'))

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
