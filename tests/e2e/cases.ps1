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
