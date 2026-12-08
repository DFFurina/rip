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
$mirrorsUser = Join-Path $env:APPDATA 'rip\mirrors.json'
$mirrorsBak  = Join-Path $e2eDir 'proof\mirrors.user.bak'
$mirrorsMeta = Join-Path $e2eDir 'proof\mirrors.user.meta'

$script:JsonOut = [bool]$Json
$script:sysPy   = ''
$script:useRip  = ''
$script:mirGuard = @{ path = $mirrorsUser; existed = $false; before = ''; after = ''; mtimeBefore = ''; mtimeAfter = ''; changed = $false; restored = $false }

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
# 用 ProcessStartInfo 而不是 Start-Process：PassThru 拿不到退出码
function Invoke-Proc {
    param(
        [string]$Path,
        [string[]]$Arg,
        [string]$Cwd,
        [int]$Timeout = 180000,
        [string]$Stdin = ''
    )
    $res = @{ rc = -1; out = ''; err = ''; timedOut = $false; launchError = ''; cmd = '' }
    if (-not (Test-Path -LiteralPath $Path)) { $res.launchError = 'not found: ' + $Path; return $res }
    if (-not (Test-Path -LiteralPath $Cwd)) { $Cwd = $root }

    $cmdline = ((@($Arg) | ForEach-Object { Quote-Arg $_ }) -join ' ')
    $res.cmd = (Quote-Arg $Path) + ' ' + $cmdline

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Path
    $psi.Arguments = $cmdline
    $psi.WorkingDirectory = $Cwd
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.RedirectStandardInput = $true
    $psi.StandardOutputEncoding = [System.Text.Encoding]::UTF8
    $psi.StandardErrorEncoding = [System.Text.Encoding]::UTF8

    $pr = New-Object System.Diagnostics.Process
    $pr.StartInfo = $psi
    try { $null = $pr.Start() } catch { $res.launchError = $_.Exception.Message; return $res }

    # 先挂异步读，避免管道写满卡死
    $tOut = $pr.StandardOutput.ReadToEndAsync()
    $tErr = $pr.StandardError.ReadToEndAsync()
    try {
        if ($Stdin -ne '') { $pr.StandardInput.Write($Stdin) }
        $pr.StandardInput.Close()
    }
    catch { }

    $done = $false
    try { $done = $pr.WaitForExit($Timeout) } catch { }
    if (-not $done) {
        $res.timedOut = $true
        try { & "$env:SystemRoot\System32\taskkill.exe" /T /F /PID $pr.Id | Out-Null } catch { }
        try { $pr.WaitForExit(5000) | Out-Null } catch { }
    }
    try { $res.rc = $pr.ExitCode } catch { $res.rc = -999 }
    try { $res.out = $tOut.Result } catch { }
    try { $res.err = $tErr.Result } catch { }
    if ($null -eq $res.out) { $res.out = '' }
    if ($null -eq $res.err) { $res.err = '' }
    try { $pr.Dispose() } catch { }
    return $res
}

# setup / teardown 里跑一条 rip 命令
function Invoke-RipStep {
    param([string[]]$Arg, $ctx, [int]$Timeout = 180000)
    return Invoke-Proc -Path $script:useRip -Arg $Arg -Cwd $ctx.Root -Timeout $Timeout
}

function Expand-Tpl([string]$s, $ctx) {
    if ($null -eq $s) { return $s }
    $t = $s.Replace('{ROOT}', $ctx.Root).Replace('{RIP}', $ctx.Rip).Replace('{VENV}', $ctx.Venv).Replace('{PY}', $ctx.Py)
    $t = $t.Replace('{TMP}', $ctx.Tmp).Replace('{DL}', $ctx.Dl).Replace('{TGT}', $ctx.Tgt).Replace('{CFG}', $ctx.Cfg).Replace('{CACHE}', $ctx.Cache)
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

# 用户真实 mirrors.json 的守卫：rip 在 Windows 用 Known Folder 定位配置目录，改 APPDATA
# 不生效（实测：APPDATA 指到临时目录，`rip mirror add` 照样写真实路径），所以跑前备份、
# 跑完原样还回去，并对比 sha256 + 修改时间
function Get-Sha256([string]$p) {
    if (Test-Path -LiteralPath $p) { return (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash }
    return ''
}

function Save-UserMirrors {
    if (-not (Test-Path -LiteralPath $mirrorsUser)) {
        # 本次没有真身可备份，顺手清掉上一次的旧备份，免得被误还原
        Remove-Item -LiteralPath $mirrorsBak -Force -ErrorAction SilentlyContinue
        return
    }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $mirrorsBak) | Out-Null
    Copy-Item -LiteralPath $mirrorsUser -Destination $mirrorsBak -Force
    $t = (Get-Item -LiteralPath $mirrorsUser).LastWriteTime
    Set-Content -LiteralPath $mirrorsMeta -Value ($t.ToString('o') + "`n" + (Get-Sha256 $mirrorsUser)) -Encoding ASCII
    $script:mirGuard.existed = $true
    $script:mirGuard.before = (Get-Sha256 $mirrorsBak)
    $script:mirGuard.mtimeBefore = $t.ToString('o')
}

function Restore-UserMirrors {
    $g = $script:mirGuard
    if (-not (Test-Path -LiteralPath $mirrorsBak)) { return $g }
    $g.after = (Get-Sha256 $mirrorsUser)
    if ($g.after -ne $g.before) {
        $g.changed = $true
        Copy-Item -LiteralPath $mirrorsBak -Destination $mirrorsUser -Force
        if ($g.mtimeBefore) { (Get-Item -LiteralPath $mirrorsUser).LastWriteTime = [datetime]::Parse($g.mtimeBefore) }
        $g.after = (Get-Sha256 $mirrorsUser)
        $g.restored = $true
    }
    if (Test-Path -LiteralPath $mirrorsUser) { $g.mtimeAfter = (Get-Item -LiteralPath $mirrorsUser).LastWriteTime.ToString('o') }
    return $g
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
        Mirrors = $mirrorsUser
    }

    $r = @{
        name = $name; status = 'FAIL'; ms = 0; cmd = ''; expect = ''; reason = ''
        tags = @($c.tags); rc = $null; output = ''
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

            $pr = Invoke-Proc -Path $exe -Arg $a -Cwd $cwd -Timeout $c.timeout -Stdin $c.stdin
            $r.cmd = $pr.cmd
            $r.rc = $pr.rc

            if ($pr.launchError) { $r.reason = 'launch failed: ' + $pr.launchError; return $r }
            if ($pr.timedOut) { $r.reason = ('timeout after ' + $c.timeout + 'ms'); return $r }

            $all = ($pr.out + "`n" + $pr.err)
            $r.output = Trunc $all 40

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
# 用 RIP_MIRRORS_FILE 把 store 隔离到用例临时文件的用例数
$injectCount = @($cases | Where-Object { $_.env -and $_.env.ContainsKey('RIP_MIRRORS_FILE') }).Count
Say ('cases: ' + $cases.Count + ' (net ' + $netCount + ', local ' + ($cases.Count - $netCount) + ', mirrorsFile=' + $injectCount + ')')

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
        # cargo 往 stderr 写进度，PS 5.1 在 EAP=Stop 下会把它当终止错误，这里临时放开
        $eap = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        & cargo build --release *>&1 | Out-File -FilePath $blog -Encoding UTF8
        $brc = $LASTEXITCODE
        $ErrorActionPreference = $eap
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
Save-UserMirrors
$results = New-Object System.Collections.ArrayList
$sel = 0
$pass = 0; $fail = 0; $skip = 0
try {
    if (-not $script:JsonOut) { Write-Host ('{0,-30} {1,-6} {2,7}  {3}' -f 'CASE', 'RESULT', 'MS', 'NOTE') }
    foreach ($c in $cases) {
        if ($Filter -and ($c.name -notmatch $Filter)) { continue }
        if ($SkipNet -and ($c.tags -contains 'net')) {
            $r = @{ name = $c.name; status = 'SKIP'; ms = 0; cmd = ''; expect = ''; reason = 'skip net (-SkipNet)'; tags = @($c.tags); rc = $null; output = '' }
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
    try { Restore-UserMirrors | Out-Null } catch { Write-Host ('mirrors.json restore failed: ' + $_.Exception.Message) }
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
if ($script:mirGuard.existed) {
    [void]$rep.Add('- user mirrors.json: ' + $mirrorsUser)
    [void]$rep.Add('-   mirrorsFileInjected: ' + $injectCount + ' / ' + $cases.Count + ' cases')
    if ($injectCount -gt 0) {
        [void]$rep.Add('-   note: mirror 用例已用 RIP_MIRRORS_FILE 隔离到各自的 {TMP}\mirrors.json，运行期间不碰这个文件；')
        [void]$rep.Add('-         它的变化只可能来自 install 的 mark_main 回写（既有行为），守卫在 finally 里还原')
    }
    [void]$rep.Add('-   sha256 before: ' + $script:mirGuard.before + ' mtime ' + $script:mirGuard.mtimeBefore)
    [void]$rep.Add('-   sha256 after:  ' + $script:mirGuard.after + ' mtime ' + $script:mirGuard.mtimeAfter)
    [void]$rep.Add('-   changed during run: ' + $script:mirGuard.changed + ', restored: ' + $script:mirGuard.restored)
    if ($script:mirGuard.after -ne $script:mirGuard.before) { [void]$rep.Add('-   WARNING: user mirrors.json still differs from the backup') }
}
else {
    [void]$rep.Add('- user mirrors.json: (none at start)')
}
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
        userMirrors = [ordered]@{
            path                = $mirrorsUser
            existed             = $script:mirGuard.existed
            mirrorsFileInjected = $injectCount
            before              = $script:mirGuard.before
            after               = $script:mirGuard.after
            mtimeBefore         = $script:mirGuard.mtimeBefore
            mtimeAfter          = $script:mirGuard.mtimeAfter
            changed             = $script:mirGuard.changed
            restored            = $script:mirGuard.restored
        }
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
if ($script:mirGuard.existed) {
    Say ('user mirrors.json changed=' + $script:mirGuard.changed + ' restored=' + $script:mirGuard.restored + ' mirrorsFileInjected=' + $injectCount + ' sha256=' + $script:mirGuard.after)
}

if (-not $KeepVenv) { Remove-Item -LiteralPath $venvDir -Recurse -Force -ErrorAction SilentlyContinue }
if ($fail -gt 0) { exit 1 }
exit 0
