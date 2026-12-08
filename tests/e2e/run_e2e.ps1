# tests/e2e/run_e2e.ps1 —— rip 端到端验收主脚本
# 跑法：pwsh -NoProfile -File tests/e2e/run_e2e.ps1 [-SkipBuild] [-Filter 正则] [-KeepVenv] [-SkipNet] [-Json] [-Rip 可执行文件]
# 用例表在 cases.ps1，README 在 tests/e2e/README.md

[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [string]$Filter = '',
    [switch]$KeepVenv,
    [switch]$SkipNet,
    [switch]$Json,
    [string]$Rip = ''
)

$ErrorActionPreference = 'Stop'

$root       = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$e2eDir     = Join-Path $root '.e2e'
$tmpRoot    = Join-Path $e2eDir 'tmp'
$venvDir    = Join-Path $e2eDir 'venv'
$venvPy     = Join-Path $venvDir 'Scripts\python.exe'
$ripExe     = Join-Path $root 'target\release\rip.exe'
$cacheDir   = Join-Path $e2eDir 'pipcache'
$cfgFile    = Join-Path $tmpRoot 'config\pip.ini'
$reportMd   = Join-Path $PSScriptRoot 'report.md'
$reportJson = Join-Path $PSScriptRoot 'report.json'

$script:JsonOut = [bool]$Json
$script:sysPy   = ''
$script:useRip  = ''

function Say([string]$m) { if (-not $script:JsonOut) { Write-Host $m } }

# Windows 命令行参数加引号
function Quote-Arg([string]$s) {
    if ([string]::IsNullOrEmpty($s)) { return '""' }
    if ($s -notmatch '[\s"]') { return $s }
    $t = $s -replace '(\\*)"', '$1$1\"'
    if ($t -match '\\+$') { $t = $t -replace '(\\+)$', '$1$1' }
    return '"' + $t + '"'
}

# 跑一个进程，返回 @{ rc; out; err; timedOut; launchError; cmd }
function Invoke-Proc {
    param(
        [string]$Path,
        [string[]]$Arg,
        [string]$Cwd,
        [int]$Timeout = 180000,
        [string]$Stdin = '',
        [string]$OutDir = ''
    )
    $res = @{ rc = -1; out = ''; err = ''; timedOut = $false; launchError = ''; cmd = '' }
    if (-not (Test-Path -LiteralPath $Path)) { $res.launchError = 'not found: ' + $Path; return $res }
    if ([string]::IsNullOrEmpty($OutDir)) { $OutDir = Join-Path $tmpRoot 'proc' }
    if (-not (Test-Path -LiteralPath $OutDir)) { New-Item -ItemType Directory -Force -Path $OutDir | Out-Null }
    if (-not (Test-Path -LiteralPath $Cwd)) { $Cwd = $root }

    $cmdline = ((@($Arg) | ForEach-Object { Quote-Arg $_ }) -join ' ')
    $res.cmd = (Quote-Arg $Path) + ' ' + $cmdline

    $so = Join-Path $OutDir 'stdout.txt'
    $se = Join-Path $OutDir 'stderr.txt'
    Remove-Item -LiteralPath $so, $se -Force -ErrorAction SilentlyContinue

    $opts = @{
        FilePath               = $Path
        ArgumentList           = $cmdline
        WorkingDirectory       = $Cwd
        NoNewWindow            = $true
        RedirectStandardOutput = $so
        RedirectStandardError  = $se
        PassThru               = $true
    }
    if ($Stdin -ne '') {
        $si = Join-Path $OutDir 'stdin.txt'
        Set-Content -LiteralPath $si -Value $Stdin -Encoding ASCII
        $opts.RedirectStandardInput = $si
    }

    try { $p = Start-Process @opts } catch { $res.launchError = $_.Exception.Message; return $res }

    $done = $false
    try { $done = $p.WaitForExit($Timeout) } catch { }
    if (-not $done) {
        $res.timedOut = $true
        try { & "$env:SystemRoot\System32\taskkill.exe" /T /F /PID $p.Id | Out-Null } catch { }
        try { $p.WaitForExit(5000) | Out-Null } catch { }
    }
    try { $res.rc = $p.ExitCode } catch { $res.rc = -999 }

    if (Test-Path -LiteralPath $so) { $res.out = (Get-Content -LiteralPath $so -Raw -Encoding UTF8) }
    if (Test-Path -LiteralPath $se) { $res.err = (Get-Content -LiteralPath $se -Raw -Encoding UTF8) }
    if ($null -eq $res.out) { $res.out = '' }
    if ($null -eq $res.err) { $res.err = '' }
    return $res
}

# setup / teardown 里跑一条 rip 命令
function Invoke-RipStep {
    param([string[]]$Arg, $ctx, [int]$Timeout = 180000)
    $d = Join-Path $ctx.Tmp ('step-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory -Force -Path $d | Out-Null
    return Invoke-Proc -Path $script:useRip -Arg $Arg -Cwd $ctx.Root -Timeout $Timeout -OutDir $d
}

function Expand-Tpl([string]$s, $ctx) {
    if ($null -eq $s) { return $s }
    $t = $s
    $t = $t -replace '\{ROOT\}', [regex]::Escape($ctx.Root)
    $t = $t -replace '\{RIP\}', [regex]::Escape($ctx.Rip)
    $t = $t -replace '\{VENV\}', [regex]::Escape($ctx.Venv)
    $t = $t -replace '\{PY\}', [regex]::Escape($ctx.Py)
    $t = $t -replace '\{TMP\}', [regex]::Escape($ctx.Tmp)
    $t = $t -replace '\{DL\}', [regex]::Escape($ctx.Dl)
    $t = $t -replace '\{TGT\}', [regex]::Escape($ctx.Tgt)
    $t = $t -replace '\{CFG\}', [regex]::Escape($ctx.Cfg)
    $t = $t -replace '\{CACHE\}', [regex]::Escape($ctx.Cache)
    return $t
}

function Test-Re([string]$txt, [string]$pat, [bool]$iCase) {
    $opt = [System.Text.RegularExpressions.RegexOptions]::Multiline
    if ($iCase) { $opt = $opt -bor [System.Text.RegularExpressions.RegexOptions]::IgnoreCase }
    return [regex]::IsMatch($txt, $pat, $opt)
}

function Trunc([string]$t, [int]$n = 40) {
    if ([string]::IsNullOrEmpty($t)) { return '' }
    $l = $t -split "`r?`n"
    if ($l.Count -le $n) { return ($l -join "`n") }
    return (($l[0..($n - 1)] -join "`n") + "`n... (" + ($l.Count - $n) + ' more lines)')
}

# 判定退出码是否符合 expect_exit
function Test-Exit([string[]]$exp, [int]$rc) {
    foreach ($e in $exp) {
        if ($e -eq 'nonzero') { if ($rc -ne 0) { return $true } ; continue }
        if ($rc -eq [int]$e) { return $true }
    }
    return $false
}

# 跑一条用例，返回结果 hashtable
function Invoke-OneCase {
    param($c, [string]$exePath)

    $name = $c.name
    $tmp = Join-Path $tmpRoot ($name -replace '[^A-Za-z0-9_.-]', '_')
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    $dl = Join-Path $tmp 'dl'
    $tgt = Join-Path $tmp 'target'
    New-Item -ItemType Directory -Force -Path $dl, $tgt | Out-Null

    $ctx = @{
        Root = $root; Rip = $exePath; Venv = $venvDir; Py = $venvPy
        Tmp = $tmp; Dl = $dl; Tgt = $tgt; Cfg = $cfgFile; Cache = $cacheDir
    }

    $r = @{
        name = $name; status = 'FAIL'; ms = 0; cmd = ''; expect = ''; reason = ''
        tags = @($c.tags); rc = $null; output = ''; tail = ''
    }
    $sw = [System.Diagnostics.Stopwatch]::StartNew()

    try {
        # skip_if 先判，命中就直接 SKIP
        if ($c.skip_if) {
            $why = (& $c.skip_if $ctx)
            if ($why) {
                $r.status = 'SKIP'; $r.reason = [string]$why
                return $r
            }
        }

        # 用例级环境变量覆盖（空串表示删除）
        $old = @{}
        if ($c.env) {
            foreach ($k in @($c.env.Keys)) {
                $old[$k] = [Environment]::GetEnvironmentVariable($k, 'Process')
                $v = Expand-Tpl ([string]$c.env[$k]) $ctx
                if ([string]::IsNullOrEmpty($v)) { Remove-Item -Path ('env:' + $k) -ErrorAction SilentlyContinue }
                else { Set-Item -Path ('env:' + $k) -Value $v }
            }
        }

        try {
            if ($c.setup) {
                try { & $c.setup $ctx | Out-Null }
                catch { $r.reason = 'setup failed: ' + $_.Exception.Message; return $r }
            }

            $exe = $script:useRip
            if ($c.exe -eq 'venvpy') { $exe = $venvPy }
            elseif ($c.exe -eq 'py') { if (-not $script:sysPy) { $r.status = 'SKIP'; $r.reason = 'python not in PATH'; return $r } ; $exe = $script:sysPy }

            $a = @()
            foreach ($x in $c.args) { $a += (Expand-Tpl $x $ctx) }
            $cwd = $root
            if ($c.cwd) { $cwd = Expand-Tpl $c.cwd $ctx }

            $pr = Invoke-Proc -Path $exe -Arg $a -Cwd $cwd -Timeout $c.timeout -Stdin $c.stdin -OutDir $tmp
            $r.cmd = $pr.cmd
            $r.rc = $pr.rc

            if ($pr.launchError) { $r.reason = 'launch failed: ' + $pr.launchError; return $r }
            if ($pr.timedOut) { $r.reason = ('timeout after ' + $c.timeout + 'ms'); return $r }

            $all = ($pr.out + "`n" + $pr.err)
            $r.output = Trunc $all 40
            $r.tail = Trunc $all 12

            # skip_match 命中即 SKIP（例如 PyPI 返回 403）
            foreach ($p in $c.skip_match) {
                if (Test-Re $all $p $true) { $r.status = 'SKIP'; $r.reason = ('skipped on match: ' + $p); return $r }
            }

            if (-not (Test-Exit $c.expect_exit $pr.rc)) {
                $r.reason = ('exit ' + $pr.rc + ', expect ' + ($c.expect_exit -join '|'))
                return $r
            }

            $miss = @()
            foreach ($p in $c.expect_regex) { if (-not (Test-Re $all $p $true)) { $miss += $p } }
            if ($miss.Count -gt 0) { $r.reason = ('expect miss: ' + ($miss -join ' ; ')); return $r }

            $bad = @()
            foreach ($p in $c.reject_regex) { if (Test-Re $all $p $false) { $bad += $p } }
            if ($bad.Count -gt 0) { $r.reason = ('reject hit: ' + ($bad -join ' ; ')); return $r }

            if ($c.validate) {
                $v = (& $c.validate $ctx $all)
                if ($v) { $r.reason = 'validate: ' + [string]$v; return $r }
            }

            $r.status = 'PASS'
        }
        finally {
            if ($c.teardown) { try { & $c.teardown $ctx | Out-Null } catch { } }
            foreach ($k in @($old.Keys)) {
                if ($null -eq $old[$k]) { Remove-Item -Path ('env:' + $k) -ErrorAction SilentlyContinue }
                else { Set-Item -Path ('env:' + $k) -Value $old[$k] }
            }
        }
    }
    finally {
        $sw.Stop()
        $r.ms = [int]$sw.ElapsedMilliseconds
        $r.expect = ('exit=' + ($c.expect_exit -join '|') + ' expect=' + ($c.expect_regex -join ' ; ') + ' reject=' + ($c.reject_regex -join ' ; '))
    }
    return $r
}

# ---------- 主流程 ----------

# 1. 载入用例表，语法错在这里就暴露
try {
    . (Join-Path $PSScriptRoot 'cases.ps1')
    $cases = @(Get-RipCases)
}
catch {
    Write-Host ('CASES LOAD FAILED: ' + $_.Exception.Message)
    exit 5
}
if ($cases.Count -eq 0) { Write-Host 'CASES LOAD FAILED: empty case list'; exit 5 }

$netCount = @($cases | Where-Object { $_.tags -contains 'net' }).Count
Say ('cases: ' + $cases.Count + ' (net ' + $netCount + ', local ' + ($cases.Count - $netCount) + ')')

# 2. 编译 / 定位 rip.exe
if ($Rip) {
    if (-not (Test-Path -LiteralPath $Rip)) { Write-Host ('BUILD MISSING: ' + $Rip); exit 6 }
    $script:useRip = (Resolve-Path -LiteralPath $Rip).Path
}
else {
    if (-not $SkipBuild) {
        Say 'cargo build --release ...'
        New-Item -ItemType Directory -Force -Path $e2eDir | Out-Null
        $blog = Join-Path $e2eDir 'build.log'
        Push-Location $root
        & cargo build --release *>&1 | Out-File -FilePath $blog -Encoding UTF8
        $brc = $LASTEXITCODE
        Pop-Location
        if ($brc -ne 0) {
            Write-Host ('BUILD FAILED: cargo exit ' + $brc + ' log=' + $blog)
            if (-not $script:JsonOut) { Get-Content -LiteralPath $blog -Tail 30 | Write-Host }
            exit 3
        }
    }
    if (-not (Test-Path -LiteralPath $ripExe)) { Write-Host ('BUILD MISSING: ' + $ripExe); exit 2 }
    $script:useRip = $ripExe
}

# 3. 临时 venv
New-Item -ItemType Directory -Force -Path $tmpRoot, $cacheDir, (Split-Path -Parent $cfgFile) | Out-Null
if (-not (Test-Path -LiteralPath $venvPy)) {
    Say ('creating venv: ' + $venvDir)
    & python -m venv $venvDir
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $venvPy)) {
        Write-Host ('VENV FAILED: ' + $venvDir)
        exit 4
    }
}
$script:sysPy = (Get-Command python -ErrorAction SilentlyContinue).Source

# 4. 全局基线环境：所有装/卸都指向临时 venv，缓存和配置也落在 .e2e 下
$baseEnv = @{
    'VIRTUAL_ENV'                   = $venvDir
    'RIP_TARGET'                    = $venvDir
    'PIP_CACHE_DIR'                 = $cacheDir
    'PIP_CONFIG_FILE'               = $cfgFile
    'PIP_DISABLE_PIP_VERSION_CHECK' = '1'
    'PIP_NO_INPUT'                  = '1'
    'PYTHONIOENCODING'              = 'utf-8'
}
$saved = @{}
foreach ($k in @($baseEnv.Keys)) {
    $saved[$k] = [Environment]::GetEnvironmentVariable($k, 'Process')
    Set-Item -Path ('env:' + $k) -Value $baseEnv[$k]
}
$savedPath = $env:PATH
$env:PATH = (Join-Path $venvDir 'Scripts') + ';' + $env:PATH

# 5. 跑用例
$results = New-Object System.Collections.ArrayList
$sel = 0
$pass = 0; $fail = 0; $skip = 0
try {
    if (-not $script:JsonOut) { Write-Host ('{0,-30} {1,-6} {2,7}  {3}' -f 'CASE', 'RESULT', 'MS', 'NOTE') }
    foreach ($c in $cases) {
        if ($Filter -and ($c.name -notmatch $Filter)) { continue }
        if ($SkipNet -and ($c.tags -contains 'net')) {
            $r = @{ name = $c.name; status = 'SKIP'; ms = 0; cmd = ''; expect = ''; reason = 'skip net (-SkipNet)'; tags = @($c.tags); rc = $null; output = ''; tail = '' }
        }
        else {
            $r = Invoke-OneCase -c $c -exePath $script:useRip
        }
        $sel++
        if ($r.status -eq 'PASS') { $pass++ } elseif ($r.status -eq 'FAIL') { $fail++ } else { $skip++ }
        [void]$results.Add($r)
        Say ('{0,-30} {1,-6} {2,7}  {3}' -f $r.name, $r.status, $r.ms, (Trunc $r.reason 1))
    }
}
finally {
    foreach ($k in @($baseEnv.Keys)) {
        if ($null -eq $saved[$k]) { Remove-Item -Path ('env:' + $k) -ErrorAction SilentlyContinue }
        else { Set-Item -Path ('env:' + $k) -Value $saved[$k] }
    }
    $env:PATH = $savedPath
}

# 6. 报告
$cargoV = (& cargo --version) 2>$null
$pyV = (& $venvPy --version) 2>$null
$rep = New-Object System.Collections.ArrayList
[void]$rep.Add('# rip e2e report')
[void]$rep.Add('')
[void]$rep.Add('- time: ' + (Get-Date).ToString('yyyy-MM-dd HH:mm:ss'))
[void]$rep.Add('- case count: ' + $cases.Count + ' / selected: ' + $sel + ' (net ' + $netCount + ')')
[void]$rep.Add('- filter: ' + $(if ($Filter) { $Filter } else { '(none)' }) + ' skipnet: ' + [bool]$SkipNet)
[void]$rep.Add('- rip: ' + $script:useRip)
[void]$rep.Add('- venv: ' + $venvDir)
[void]$rep.Add('- cargo: ' + $cargoV)
[void]$rep.Add('- venv python: ' + $pyV)
[void]$rep.Add('')
[void]$rep.Add('| case | result | ms | note |')
[void]$rep.Add('| --- | --- | --- | --- |')
foreach ($r in $results) {
    $note = (Trunc $r.reason 1) -replace '\|', '\|'
    [void]$rep.Add('| ' + $r.name + ' | ' + $r.status + ' | ' + $r.ms + ' | ' + $note + ' |')
}
[void]$rep.Add('')
foreach ($r in $results) {
    [void]$rep.Add('## ' + $r.name + ' - ' + $r.status + ' (' + $r.ms + ' ms)')
    [void]$rep.Add('')
    [void]$rep.Add('- tags: ' + ($r.tags -join ','))
    [void]$rep.Add('- command: ' + $r.cmd)
    [void]$rep.Add('- expect: ' + $r.expect)
    [void]$rep.Add('- exit: ' + $r.rc)
    if ($r.reason) { [void]$rep.Add('- note: ' + $r.reason) }
    [void]$rep.Add('- output (first 40 lines):')
    [void]$rep.Add('')
    [void]$rep.Add('```text')
    foreach ($ln in ($r.output -split "`r?`n")) { [void]$rep.Add($ln) }
    [void]$rep.Add('```')
    [void]$rep.Add('')
}
[void]$rep.Add('SUMMARY: ' + $pass + ' passed, ' + $fail + ' failed, ' + $skip + ' skipped')
Set-Content -LiteralPath $reportMd -Value ($rep -join "`n") -Encoding UTF8

if ($script:JsonOut) {
    $doc = [ordered]@{
        time    = (Get-Date).ToString('s')
        rip     = $script:useRip
        venv    = $venvDir
        filter  = $Filter
        skipNet = [bool]$SkipNet
        summary = [ordered]@{ passed = $pass; failed = $fail; skipped = $skip; selected = $sel; total = $cases.Count }
        cases   = @($results)
    }
    $jt = $doc | ConvertTo-Json -Depth 8
    Set-Content -LiteralPath $reportJson -Value $jt -Encoding ASCII
    Write-Output $jt
}

Say ''
Say ('report: ' + $reportMd)
Say ('SUMMARY: ' + $pass + ' passed, ' + $fail + ' failed, ' + $skip + ' skipped')

if (-not $KeepVenv) { Remove-Item -LiteralPath $venvDir -Recurse -Force -ErrorAction SilentlyContinue }
if ($fail -gt 0) { exit 1 }
exit 0
