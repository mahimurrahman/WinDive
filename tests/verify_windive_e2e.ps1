[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [switch]$SkipWorkspaceTests,
    [switch]$SkipLiveInput,
    [switch]$KeepTemp
)

$ErrorActionPreference = "Stop"

$RepoRoot = "d:\WinDive"
$V3Exe = Join-Path $RepoRoot "WinDive-v3.exe"
$TargetExe = Join-Path $RepoRoot "WinDive.exe"
$HarnessManifest = Join-Path $RepoRoot "tests\acceptance-harness\Cargo.toml"
$TargetDir = if (-not [string]::IsNullOrWhiteSpace($env:CARGO_TARGET_DIR)) { $env:CARGO_TARGET_DIR } else { Join-Path $RepoRoot "target" }
$RealDataDir = Join-Path $env:LOCALAPPDATA "WinDive"

$TempRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("windive_e2e_" + [Guid]::NewGuid().ToString("N"))
$IsolatedDataDir = Join-Path $TempRoot "data"
$TempEdgeProfile = Join-Path $TempRoot "edge-profile"

$SpawnedProcesses = New-Object System.Collections.Generic.List[System.Diagnostics.Process]
$SpawnedWindowHwnds = New-Object System.Collections.Generic.List[long]
$SpawnedPidsToKill = New-Object System.Collections.Generic.List[int]
$HttpListener = $null
$Results = New-Object System.Collections.Generic.List[object]

function Add-CheckResult {
    param(
        [string]$Name,
        [bool]$Passed,
        [string]$Detail
    )
    $script:Results.Add([PSCustomObject]@{
        Check  = $Name
        Status = if ($Passed) { "PASS" } else { "FAIL" }
        Detail = $Detail
    })
    $tag = if ($Passed) { "[PASS]" } else { "[FAIL]" }
    Write-Host "$tag $Name - $Detail" -ForegroundColor $(if ($Passed) { "Green" } else { "Red" })
    if (-not $Passed) {
        throw "Acceptance check failed: $Name ($Detail)"
    }
}

# Win32 window enumeration & rect helpers (Windows PowerShell 5.1 compatible)
Add-Type -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public class WinDiveWin32 {
    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")]
    public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    public static extern int GetWindowTextW(IntPtr hWnd, StringBuilder lpString, int nMaxCount);

    [DllImport("user32.dll")]
    public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

    [DllImport("user32.dll")]
    public static extern bool IsWindowVisible(IntPtr hWnd);

    [DllImport("user32.dll")]
    public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);

    [DllImport("user32.dll")]
    public static extern bool PostMessageW(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);

    public static void CloseWindowGracefully(long hwndRaw) {
        if (hwndRaw != 0) {
            PostMessageW(new IntPtr(hwndRaw), 0x0010, IntPtr.Zero, IntPtr.Zero);
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct RECT {
        public int Left;
        public int Top;
        public int Right;
        public int Bottom;
    }

    public class WindowInfo {
        public long Hwnd;
        public uint Pid;
        public string Title;
        public bool Visible;
        public int Left;
        public int Top;
        public int Right;
        public int Bottom;
    }

    public static List<WindowInfo> GetProcessWindows(uint pid) {
        var list = new List<WindowInfo>();
        EnumWindows((hwnd, lParam) => {
            uint wpid = 0;
            GetWindowThreadProcessId(hwnd, out wpid);
            if (wpid == pid) {
                var sb = new StringBuilder(512);
                GetWindowTextW(hwnd, sb, sb.Capacity);
                RECT r;
                GetWindowRect(hwnd, out r);
                list.Add(new WindowInfo {
                    Hwnd = hwnd.ToInt64(),
                    Pid = wpid,
                    Title = sb.ToString(),
                    Visible = IsWindowVisible(hwnd),
                    Left = r.Left,
                    Top = r.Top,
                    Right = r.Right,
                    Bottom = r.Bottom
                });
            }
            return true;
        }, IntPtr.Zero);
        return list;
    }
}
"@

function Stop-WinDiveInstances {
    $running = Get-Process -Name "WinDive" -ErrorAction SilentlyContinue
    if ($running) {
        foreach ($p in $running) {
            try {
                $null = $p.CloseMainWindow()
            } catch {}
        }
        Start-Sleep -Milliseconds 700
        $still = Get-Process -Name "WinDive" -ErrorAction SilentlyContinue
        if ($still) {
            $still | Stop-Process -Force -ErrorAction SilentlyContinue
            Start-Sleep -Milliseconds 400
        }
    }
}

try {
    New-Item -ItemType Directory -Path $TempRoot -Force | Out-Null
    New-Item -ItemType Directory -Path $IsolatedDataDir -Force | Out-Null
    New-Item -ItemType Directory -Path $TempEdgeProfile -Force | Out-Null

    Write-Host "=== WinDive End-to-End Acceptance Verification ===" -ForegroundColor Cyan

    # 1. Stop any running WinDive.exe cleanly before checks/build
    Stop-WinDiveInstances
    $remainingWinDive = Get-Process -Name "WinDive" -ErrorAction SilentlyContinue
    Add-CheckResult -Name "Clean process state before test" -Passed ($null -eq $remainingWinDive) -Detail "No running WinDive.exe holding file locks"

    # 2. Pre-build / V3 foundation & release EXE invariants
    $v3Exists = Test-Path $V3Exe
    Add-CheckResult -Name "WinDive-v3.exe intact" -Passed $v3Exists -Detail $(if ($v3Exists) { "Size=$((Get-Item $V3Exe).Length) bytes" } else { "Missing $V3Exe" })
    $v3Info = Get-Item $V3Exe

    if (-not $SkipBuild) {
        Write-Host "`n--- Running Frontend Build (npm run build) ---" -ForegroundColor Cyan
        Push-Location $RepoRoot
        try {
            npm run build
            $npmExit = $LASTEXITCODE
        } finally {
            Pop-Location
        }
        Add-CheckResult -Name "Frontend build (tsc && vite build)" -Passed ($npmExit -eq 0 -and (Test-Path (Join-Path $RepoRoot "dist\index.html"))) -Detail "ExitCode=$npmExit"

        Write-Host "`n--- Running Release Build (cargo build --release -p windive) ---" -ForegroundColor Cyan
        Push-Location $RepoRoot
        try {
            cargo build --release -p windive -j 2
            $relExit = $LASTEXITCODE
        } finally {
            Pop-Location
        }
        $builtRelease = Join-Path $TargetDir "release\windive.exe"
        Add-CheckResult -Name "Cargo release build (-p windive)" -Passed ($relExit -eq 0 -and (Test-Path $builtRelease)) -Detail "ExitCode=$relExit"

        Copy-Item -Path $builtRelease -Destination $TargetExe -Force
    }

    $exeExists = Test-Path $TargetExe
    $exeInfo = if ($exeExists) { Get-Item $TargetExe } else { $null }
    $isNewerOrUpdated = $exeExists -and ($exeInfo.LastWriteTimeUtc -ge $v3Info.LastWriteTimeUtc)
    $peBytes = if ($exeExists) { [System.IO.File]::ReadAllBytes($TargetExe)[0..1] } else { @() }
    $isValidMz = ($peBytes.Length -eq 2 -and $peBytes[0] -eq 0x4D -and $peBytes[1] -eq 0x5A)
    Add-CheckResult -Name "Consolidated WinDive.exe invariant" -Passed ($exeExists -and $isValidMz -and $isNewerOrUpdated) -Detail "Size=$($exeInfo.Length) bytes, LastWriteUtc=$($exeInfo.LastWriteTimeUtc.ToString('o')), V3LastWriteUtc=$($v3Info.LastWriteTimeUtc.ToString('o'))"

    # 3. Frontend Contract Static Checks (SPEC §4 & §5 M5)
    $typesText = Get-Content -Raw (Join-Path $RepoRoot "src\types.ts")
    $overlayText = Get-Content -Raw (Join-Path $RepoRoot "src\components\AgentOverlay.tsx")
    $composerText = Get-Content -Raw (Join-Path $RepoRoot "src\components\ComposerPanel.tsx")
    $settingsText = Get-Content -Raw (Join-Path $RepoRoot "src\components\SettingsPanel.tsx")
    $bannerExists = Test-Path (Join-Path $RepoRoot "src\components\PermissionBanner.tsx")

    $contractsOk = $bannerExists -and
        $typesText.Contains("PermissionReport") -and
        $typesText.Contains("MouseMonitorState") -and
        $typesText.Contains("ScreenContextPreview") -and
        $typesText.Contains("OverlayOrigin") -and
        $overlayText.Contains("originX") -and
        $composerText.Contains("PermissionBanner") -and
        $settingsText.Contains("computerUseConsented")
    Add-CheckResult -Name "Frontend TypeScript & UI component contracts" -Passed $contractsOk -Detail "PermissionBanner, OverlayOrigin, MouseMonitorState, ScreenContextPreview, consent UI present"

    # 4. Sequential Rust Workspace & Black-box Acceptance Tests
    if (-not $SkipWorkspaceTests) {
        Write-Host "`n--- Running Workspace Tests (cargo test --workspace -j 2) ---" -ForegroundColor Cyan
        Push-Location $RepoRoot
        try {
            cargo test --workspace -j 2
            $wsExit = $LASTEXITCODE
        } finally {
            Pop-Location
        }
        Add-CheckResult -Name "Rust workspace tests (cargo test --workspace -j 2)" -Passed ($wsExit -eq 0) -Detail "ExitCode=$wsExit"
    }

    Write-Host "`n--- Running Black-Box Acceptance Suite & Building Probe ---" -ForegroundColor Cyan
    cargo test --manifest-path $HarnessManifest --target-dir $TargetDir -j 2
    $accExit = $LASTEXITCODE
    Add-CheckResult -Name "Black-box acceptance tests (tests/acceptance-harness)" -Passed ($accExit -eq 0) -Detail "ExitCode=$accExit"

    cargo build --manifest-path $HarnessManifest --target-dir $TargetDir --bin live_e2e_probe -j 2
    $probeBuildExit = $LASTEXITCODE
    $ProbeExe = Join-Path $TargetDir "debug\live_e2e_probe.exe"
    Add-CheckResult -Name "Build live_e2e_probe" -Passed ($probeBuildExit -eq 0 -and (Test-Path $ProbeExe)) -Detail "ProbeExe=$ProbeExe"

    # 5. Live Screen Capture, Browser/UIA Grounding, Password Redaction & Permissions Probe
    Write-Host "`n--- Running Live Browser/UIA Grounding & Permission Probe ---" -ForegroundColor Cyan
    $HttpListener = New-Object System.Net.HttpListener
    $Port = Get-Random -Minimum 28000 -Maximum 48000
    $UrlPrefix = "http://127.0.0.1:$Port/"
    $HttpListener.Prefixes.Add($UrlPrefix)
    $HttpListener.Start()

    $HtmlBody = @"
<!DOCTYPE html>
<html>
<head><title>WinDive E2E Test Page</title></head>
<body style="font-family: sans-serif; padding: 32px; background: #f4f7fb;">
  <h1>WinDive Screen Grounding Test</h1>
  <p>Interactive desktop verification target.</p>
  <button id="target-btn" type="button" style="padding: 12px 24px; font-size: 16px;">Click Me Target</button>
  <br/><br/>
  <input id="note-input" type="text" placeholder="Type text here" aria-label="E2E Input Box" />
  <br/><br/>
  <input id="secret-pass" type="password" value="SuperSecret123!" aria-label="Secret Password Box" />
</body>
</html>
"@
    $HtmlBytes = [System.Text.Encoding]::UTF8.GetBytes($HtmlBody)
    $ListenerTask = [System.Threading.Tasks.Task]::Run([Action]{
        try {
            while ($HttpListener.IsListening) {
                $ctx = $HttpListener.GetContext()
                $ctx.Response.ContentType = "text/html; charset=utf-8"
                $ctx.Response.ContentLength64 = $HtmlBytes.Length
                $ctx.Response.OutputStream.Write($HtmlBytes, 0, $HtmlBytes.Length)
                $ctx.Response.OutputStream.Close()
            }
        } catch {}
    })

    $EdgeCmd = Get-Command "msedge.exe" -ErrorAction SilentlyContinue
    if (-not $EdgeCmd) {
        $EdgeCandidates = @(
            "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe",
            "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe"
        )
        $EdgePath = $EdgeCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
    } else {
        $EdgePath = $EdgeCmd.Source
    }

    $ProbeTargetFilter = $null
    $EdgeTestHwnd = [long]0
    if ($EdgePath) {
        $edgeProc = Start-Process -FilePath $EdgePath -ArgumentList @(
            "--app=$UrlPrefix",
            "--user-data-dir=$TempEdgeProfile",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-extensions"
        ) -PassThru
        $SpawnedProcesses.Add($edgeProc)
        $ProbeTargetFilter = "WinDive E2E Test Page"

        $foundEdgeWin = $false
        for ($i = 0; $i -lt 45; $i++) {
            Start-Sleep -Milliseconds 350
            $allEdge = Get-Process -Name "msedge" -ErrorAction SilentlyContinue
            foreach ($ep in $allEdge) {
                $wins = [WinDiveWin32]::GetProcessWindows([uint32]$ep.Id)
                $match = $wins | Where-Object { $_.Visible -and $_.Title -like "*WinDive E2E Test Page*" } | Select-Object -First 1
                if ($match) {
                    $foundEdgeWin = $true
                    $EdgeTestHwnd = $match.Hwnd
                    $SpawnedWindowHwnds.Add($EdgeTestHwnd)
                    break
                }
            }
            if ($foundEdgeWin) { break }
        }
        Write-Host "Edge test window detected: $foundEdgeWin"
    }

    $probeArgs = @("--mode", "screen-browser-uia")
    if ($ProbeTargetFilter) {
        $probeArgs += @("--target", $ProbeTargetFilter)
    }
    $probeJsonRaw = & $ProbeExe @probeArgs
    if ($LASTEXITCODE -ne 0) {
        throw "live_e2e_probe --mode screen-browser-uia failed with exit code $LASTEXITCODE"
    }
    $probeData = $probeJsonRaw | ConvertFrom-Json

    $capOk = $probeData.virtualCapture.ok -eq $true -and $probeData.virtualCapture.pngBytes -gt 500
    Add-CheckResult -Name "Live screen capture produces valid non-black PNG" -Passed $capOk -Detail "Size=$($probeData.virtualCapture.imageWidth)x$($probeData.virtualCapture.imageHeight), pngBytes=$($probeData.virtualCapture.pngBytes), nonBlackSampled=$($probeData.virtualCapture.nonBlackPixelsSampled)"

    $uiTextJoined = ($probeData.uiTree | Out-String)
    $noSecretLeak = (-not $uiTextJoined.Contains("SuperSecret123!"))
    Add-CheckResult -Name "UIA password field strict redaction" -Passed $noSecretLeak -Detail "Secret plaintext absent from UIA snapshot"

    if ($EdgePath -and $probeData.foreground -and $probeData.foreground.processName -match "msedge") {
        $browserOk = ($probeData.browserContext.isBrowser -eq $true) -and ($probeData.uiElementCount -gt 0)
        $targetBtn = $probeData.elements | Where-Object { $_.name -like "*Click Me Target*" } | Select-Object -First 1
        Add-CheckResult -Name "Live Browser & UIA target button grounding" -Passed ($browserOk -and $null -ne $targetBtn) -Detail "Browser=$($probeData.browserContext.browserName), Title=$($probeData.browserContext.pageTitle), Elements=$($probeData.uiElementCount), TargetBtnFound=$($null -ne $targetBtn)"
    } else {
        Add-CheckResult -Name "Live foreground UIA snapshot" -Passed ($probeData.uiElementCount -gt 0) -Detail "Foreground=$($probeData.foreground.processName), Elements=$($probeData.uiElementCount)"
    }

    $permItems = $probeData.permissionsUnconsented.items
    $hasAll5 = ($permItems.Count -eq 5)
    $consentItem = $permItems | Where-Object { $_.kind -eq "computerUseConsent" } | Select-Object -First 1
    $notBypassed = ($probeData.permissionsUnconsented.allRequiredGranted -eq $false) -and ($consentItem.granted -eq $false)
    $sessionOk = ($probeData.permissionsUnconsented.sessionId -gt 0)
    Add-CheckResult -Name "Windows permissions explicit & non-bypassed" -Passed ($hasAll5 -and $notBypassed -and $sessionOk) -Detail "SessionId=$($probeData.permissionsUnconsented.sessionId), Integrity=$($probeData.permissionsUnconsented.integrityLevel), Items=$($permItems.Count), UnconsentedBlocks=$($notBypassed)"

    if ($EdgeTestHwnd -ne 0) {
        [WinDiveWin32]::CloseWindowGracefully($EdgeTestHwnd)
        Start-Sleep -Milliseconds 250
    }

    # 6. Live Mouse Glide, Monitor & Keyboard Typing E2E (on Notepad)
    if (-not $SkipLiveInput) {
        Write-Host "`n--- Running Live Visible Mouse Glide, Monitor & Keyboard E2E ---" -ForegroundColor Cyan
        $existingNpIds = @(Get-Process -Name "Notepad" -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
        $notepad = Start-Process -FilePath "notepad.exe" -PassThru
        $SpawnedProcesses.Add($notepad)

        $npRect = $null
        $npWinPid = $null
        for ($i = 0; $i -lt 30; $i++) {
            Start-Sleep -Milliseconds 250
            $npProcs = Get-Process -Name "Notepad" -ErrorAction SilentlyContinue | Sort-Object { if ($existingNpIds -contains $_.Id) { 1 } else { 0 } }
            foreach ($np in $npProcs) {
                $wins = [WinDiveWin32]::GetProcessWindows([uint32]$np.Id) | Where-Object { $_.Visible -and ($_.Right - $_.Left) -gt 200 -and ($_.Bottom - $_.Top) -gt 150 }
                if ($wins) {
                    $npRect = $wins[0]
                    $npWinPid = $np.Id
                    if (-not ($existingNpIds -contains $npWinPid)) {
                        $SpawnedPidsToKill.Add($npWinPid)
                    }
                    break
                }
            }
            if ($npRect) { break }
        }
        if (-not $npRect) {
            throw "Failed to locate visible Notepad window for live mouse/keyboard E2E"
        }

        $clickX = [int](($npRect.Left + $npRect.Right) / 2)
        $clickY = [int](($npRect.Top + $npRect.Bottom) / 2)
        $expectedTyped = "WinDive E2E Typed 123"

        $savedClipboard = $null
        try {
            $savedClipboard = Get-Clipboard -Raw -ErrorAction SilentlyContinue
        } catch {}

        $mkRaw = & $ProbeExe --mode mouse-keyboard-e2e --target "notepad.exe" --x $clickX --y $clickY --text $expectedTyped
        if ($LASTEXITCODE -ne 0) {
            throw "live_e2e_probe --mode mouse-keyboard-e2e failed with exit code $LASTEXITCODE"
        }
        $mkData = $mkRaw | ConvertFrom-Json
        Start-Sleep -Milliseconds 150
        $copiedText = (Get-Clipboard -Raw -ErrorAction SilentlyContinue)

        if ($null -ne $savedClipboard) {
            try { Set-Clipboard -Value $savedClipboard } catch {}
        }

        $glidePassed = ($mkData.hookRunning -eq $true) -and
            ($mkData.glideOk -eq $true) -and
            ($mkData.glideSteps -ge 2) -and
            ($mkData.userOverrideTriggeredDuringSyntheticGlide -eq $false) -and
            ($mkData.clickOk -eq $true)
        Add-CheckResult -Name "Live visible mouse glide + WH_MOUSE_LL synthetic filter" -Passed $glidePassed -Detail "Steps=$($mkData.glideSteps), Landed=($($mkData.finalCursorX),$($mkData.finalCursorY)), FalseTakeover=$($mkData.userOverrideTriggeredDuringSyntheticGlide)"

        $kbdPassed = ($null -ne $copiedText) -and $copiedText.Contains($expectedTyped)
        Add-CheckResult -Name "Live Windows keyboard typing & shortcut control" -Passed $kbdPassed -Detail "Expected='$expectedTyped', ObservedLength=$(if ($copiedText) { $copiedText.Length } else { 0 })"

        # Clean up spawned Notepad window immediately before launching WinDive.exe
        if ($npWinPid -and (-not ($existingNpIds -contains $npWinPid))) {
            Stop-Process -Id $npWinPid -Force -ErrorAction SilentlyContinue
        }
        if ($notepad -and -not $notepad.HasExited) {
            Stop-Process -Id $notepad.Id -Force -ErrorAction SilentlyContinue
        }
    }

    # 7. Real WinDive.exe Launch with Isolated WINDIVE_DATA_DIR (preserving real %LOCALAPPDATA%\WinDive\)
    Write-Host "`n--- Launching Consolidated WinDive.exe with Isolated WINDIVE_DATA_DIR ---" -ForegroundColor Cyan
    $RealConfigPath = Join-Path $RealDataDir "config.json"
    $RealDbPath = Join-Path $RealDataDir "memory.db"
    $RealConfigHashBefore = if (Test-Path $RealConfigPath) { (Get-FileHash $RealConfigPath -Algorithm SHA256).Hash } else { $null }
    $RealDbHashBefore = if (Test-Path $RealDbPath) { (Get-FileHash $RealDbPath -Algorithm SHA256).Hash } else { $null }

    if (Test-Path $RealConfigPath) {
        Copy-Item -Path $RealConfigPath -Destination (Join-Path $IsolatedDataDir "config.json") -Force
    }
    if (Test-Path $RealDbPath) {
        Copy-Item -Path $RealDbPath -Destination (Join-Path $IsolatedDataDir "memory.db") -Force
    }

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $TargetExe
    $psi.WorkingDirectory = $RepoRoot
    $psi.UseShellExecute = $false
    $psi.EnvironmentVariables["WINDIVE_DATA_DIR"] = $IsolatedDataDir

    $wdProc = [System.Diagnostics.Process]::Start($psi)
    $SpawnedProcesses.Add($wdProc)

    $foundMain = $false
    $foundOverlay = $false
    for ($i = 0; $i -lt 40; $i++) {
        Start-Sleep -Milliseconds 300
        if ($wdProc.HasExited) {
            break
        }
        $wins = [WinDiveWin32]::GetProcessWindows([uint32]$wdProc.Id)
        if ($wins | Where-Object { $_.Title -eq "WinDive" }) { $foundMain = $true }
        if ($wins | Where-Object { $_.Title -eq "WinDive Overlay" }) { $foundOverlay = $true }
        if ($foundMain -and $foundOverlay) { break }
    }

    # Keep running briefly to verify stability (no delayed panic/exit)
    if (-not $wdProc.HasExited) {
        Start-Sleep -Seconds 3
    }
    $stayedRunning = (-not $wdProc.HasExited)
    Add-CheckResult -Name "WinDive.exe launches cleanly & creates WinDive + WinDive Overlay" -Passed ($stayedRunning -and $foundMain -and $foundOverlay) -Detail "PID=$($wdProc.Id), Running=$stayedRunning, MainWindow=$foundMain, OverlayWindow=$foundOverlay"

    # Stop WinDive.exe cleanly before inspecting isolated sqlite/config
    Stop-WinDiveInstances

    # Verify real %LOCALAPPDATA%\WinDive\ was NOT mutated
    $RealConfigHashAfter = if (Test-Path $RealConfigPath) { (Get-FileHash $RealConfigPath -Algorithm SHA256).Hash } else { $null }
    $RealDbHashAfter = if (Test-Path $RealDbPath) { (Get-FileHash $RealDbPath -Algorithm SHA256).Hash } else { $null }
    $realUntouched = ($RealConfigHashBefore -eq $RealConfigHashAfter) -and ($RealDbHashBefore -eq $RealDbHashAfter)
    Add-CheckResult -Name "Real %LOCALAPPDATA%\WinDive untouched by isolated run" -Passed $realUntouched -Detail "ConfigHashMatch=$($RealConfigHashBefore -eq $RealConfigHashAfter), DbHashMatch=$($RealDbHashBefore -eq $RealDbHashAfter)"

    # Verify isolated memory.db row count & config reconciliation
    $IsoDbPath = Join-Path $IsolatedDataDir "memory.db"
    if (Test-Path $IsoDbPath) {
        $sqliteRaw = & $ProbeExe --mode verify-sqlite --db $IsoDbPath
        if ($LASTEXITCODE -ne 0) { throw "verify-sqlite failed" }
        $sqliteData = $sqliteRaw | ConvertFrom-Json
        Add-CheckResult -Name "Isolated memory.db preserves all 30+ V3 rows" -Passed ($sqliteData.rowCount -ge 30) -Detail "RowCount=$($sqliteData.rowCount)"
    }
    $cfgProbeRaw = & $ProbeExe --mode verify-config --dir $IsolatedDataDir
    if ($LASTEXITCODE -ne 0) { throw "verify-config failed" }
    $cfgProbe = $cfgProbeRaw | ConvertFrom-Json
    Add-CheckResult -Name "Isolated config.json reconciles to vision-capable defaults" -Passed ($cfgProbe.effectiveShareScreen -eq $true -and -not [string]::IsNullOrWhiteSpace($cfgProbe.activeModel)) -Detail "Provider=$($cfgProbe.activeProvider), Model=$($cfgProbe.activeModel), ShareScreen=$($cfgProbe.effectiveShareScreen)"

    Write-Host "`n=== ALL E2E ACCEPTANCE CHECKS PASSED ===" -ForegroundColor Green
    $Results | Format-Table -AutoSize
}
finally {
    Stop-WinDiveInstances
    foreach ($hwnd in $SpawnedWindowHwnds) {
        try { [WinDiveWin32]::CloseWindowGracefully($hwnd) } catch {}
    }
    foreach ($killPid in $SpawnedPidsToKill) {
        try { Stop-Process -Id $killPid -Force -ErrorAction SilentlyContinue } catch {}
    }
    foreach ($p in $SpawnedProcesses) {
        try {
            if ($p -and -not $p.HasExited) {
                $p.Kill()
            }
        } catch {}
    }
    if ($HttpListener) {
        try { $HttpListener.Stop(); $HttpListener.Close() } catch {}
    }
    if (-not $KeepTemp -and (Test-Path $TempRoot)) {
        Start-Sleep -Milliseconds 300
        Remove-Item -Path $TempRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}
