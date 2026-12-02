param(
    [Parameter(Mandatory = $true)][string]$ExePath,
    [string]$Label = "",
    [string]$SamplePath = "",
    [int]$WaitAfterPage0Sec = 2,
    [int]$FlipCount = 0,
    [int]$FlipIntervalMs = 250,
    [switch]$SpreadMode,
    [switch]$JumpEndHome,
    [string]$WgpuBackend = ""
)

$ErrorActionPreference = "Stop"

$win32 = @"
using System;
using System.Runtime.InteropServices;

public class FlippyBenchWinInput {
    [DllImport("user32.dll")]
    public static extern bool PostMessage(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);
    public const uint WM_KEYDOWN = 0x0100;
    public const uint WM_KEYUP   = 0x0101;
    public const int VK_SPACE = 0x20;
    public const int VK_END   = 0x23;
    public const int VK_HOME  = 0x24;
    public const int VK_D     = 0x44;
    public const int VK_F     = 0x46;

    public static void SendKey(IntPtr hwnd, int vk) {
        PostMessage(hwnd, WM_KEYDOWN, (IntPtr)vk, IntPtr.Zero);
        System.Threading.Thread.Sleep(20);
        PostMessage(hwnd, WM_KEYUP, (IntPtr)vk, IntPtr.Zero);
    }
}
"@
if (-not ("FlippyBenchWinInput" -as [type])) {
    Add-Type -TypeDefinition $win32
}

$prevRustLog = $env:RUST_LOG
$prevBackend = $env:WGPU_BACKEND
$env:RUST_LOG = "flippy_viewer=debug"
if ($WgpuBackend -ne "") {
    $env:WGPU_BACKEND = $WgpuBackend
} else {
    Remove-Item Env:WGPU_BACKEND -ErrorAction SilentlyContinue
}

$errLog = [System.IO.Path]::GetTempFileName()
$outLog = [System.IO.Path]::GetTempFileName()

try {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    if ($SamplePath -ne "") {
        $p = Start-Process -FilePath $ExePath -ArgumentList "`"$SamplePath`"" -PassThru -RedirectStandardError $errLog -RedirectStandardOutput $outLog
    } else {
        $p = Start-Process -FilePath $ExePath -PassThru -RedirectStandardError $errLog -RedirectStandardOutput $outLog
    }

    $hwndMs = -1
    $page0WallMs = -1
    while ($sw.ElapsedMilliseconds -lt 20000 -and -not $p.HasExited) {
        $p.Refresh()
        if ($hwndMs -lt 0 -and $p.MainWindowHandle -ne [IntPtr]::Zero -and $p.MainWindowTitle -ne "") {
            $hwndMs = $sw.ElapsedMilliseconds
        }
        if ($SamplePath -eq "" -and $hwndMs -ge 0) { break }
        if ($SamplePath -ne "") {
            $txt = Get-Content $errLog -Raw -ErrorAction SilentlyContinue
            if ($txt -and $txt -match 'page 0 decoded in') {
                $page0WallMs = $sw.ElapsedMilliseconds
                break
            }
        }
        Start-Sleep -Milliseconds 30
    }

    Start-Sleep -Seconds $WaitAfterPage0Sec

    if ($SpreadMode -and -not $p.HasExited) {
        # 見開きは横長の画面でないと 2 ページ並ばない（初期のウィンドウはほぼ正方形）ので、
        # フルスクリーンにしてから見開きにする。
        $p.Refresh()
        [FlippyBenchWinInput]::SendKey($p.MainWindowHandle, [FlippyBenchWinInput]::VK_F)
        Start-Sleep -Milliseconds 1500
        $p.Refresh()
        [FlippyBenchWinInput]::SendKey($p.MainWindowHandle, [FlippyBenchWinInput]::VK_D)
        Start-Sleep -Milliseconds 600
    }

    if ($JumpEndHome -and -not $p.HasExited) {
        $p.Refresh()
        [FlippyBenchWinInput]::SendKey($p.MainWindowHandle, [FlippyBenchWinInput]::VK_END)
        Start-Sleep -Milliseconds 1800
        [FlippyBenchWinInput]::SendKey($p.MainWindowHandle, [FlippyBenchWinInput]::VK_HOME)
        Start-Sleep -Milliseconds 1800
    }

    for ($i = 0; $i -lt $FlipCount; $i++) {
        if ($p.HasExited) { break }
        $p.Refresh()
        [FlippyBenchWinInput]::SendKey($p.MainWindowHandle, [FlippyBenchWinInput]::VK_SPACE)
        Start-Sleep -Milliseconds $FlipIntervalMs
    }

    if ($FlipCount -gt 0 -or $SpreadMode -or $JumpEndHome) {
        Start-Sleep -Seconds 2
    }

    $p.Refresh()
    $finalTitle = $p.MainWindowTitle
    $finalWsMB = [math]::Round($p.WorkingSet64 / 1MB, 1)
    $finalPrivMB = [math]::Round($p.PrivateMemorySize64 / 1MB, 1)
    $peakWsMB = [math]::Round($p.PeakWorkingSet64 / 1MB, 1)
    $cpuMs = [math]::Round($p.TotalProcessorTime.TotalMilliseconds, 0)
    $responding = $p.Responding

    if (-not $p.HasExited) {
        $p.CloseMainWindow() | Out-Null
        Start-Sleep -Milliseconds 800
        if (-not $p.HasExited) { $p.Kill() }
    }

    $logs = Get-Content $errLog -ErrorAction SilentlyContinue
    $decodeTimes = @()
    foreach ($line in $logs) {
        if ($line -match 'page (\d+) decoded in ([0-9.]+) ms \(ok=(true|false)\)') {
            $decodeTimes += [PSCustomObject]@{
                Page = [int]$Matches[1]
                Ms = [double]$Matches[2]
                Ok = $Matches[3]
            }
        }
    }

    $p0Obj = $decodeTimes | Where-Object { $_.Page -eq 0 } | Select-Object -First 1
    $p0 = if ($p0Obj) { [math]::Round($p0Obj.Ms, 1) } else { $null }
    $avgMs = if ($decodeTimes.Count -gt 0) { [math]::Round(($decodeTimes | Measure-Object -Property Ms -Average).Average, 1) } else { $null }
    $minMs = if ($decodeTimes.Count -gt 0) { [math]::Round(($decodeTimes | Measure-Object -Property Ms -Minimum).Minimum, 1) } else { $null }
    $maxMs = if ($decodeTimes.Count -gt 0) { [math]::Round(($decodeTimes | Measure-Object -Property Ms -Maximum).Maximum, 1) } else { $null }

    [PSCustomObject]@{
        Label        = if ($Label -ne "") { $Label } elseif ($SamplePath) { Split-Path $SamplePath -Leaf } else { "(idle)" }
        Backend      = if ($WgpuBackend -ne "") { $WgpuBackend } else { "default" }
        HwndMs       = $hwndMs
        Page0WallMs  = $page0WallMs
        Page0Ms      = $p0
        AvgDecodeMs  = $avgMs
        MinDecodeMs  = $minMs
        MaxDecodeMs  = $maxMs
        DecodedCount = $decodeTimes.Count
        FinalWsMB    = $finalWsMB
        PeakWsMB     = $peakWsMB
        FinalPrivMB  = $finalPrivMB
        CpuMs        = $cpuMs
        Responding   = $responding
        FinalTitle   = $finalTitle
    }
}
finally {
    if ($null -ne $prevRustLog) { $env:RUST_LOG = $prevRustLog } else { Remove-Item Env:RUST_LOG -ErrorAction SilentlyContinue }
    if ($null -ne $prevBackend) { $env:WGPU_BACKEND = $prevBackend } else { Remove-Item Env:WGPU_BACKEND -ErrorAction SilentlyContinue }
    Remove-Item $errLog, $outLog -ErrorAction SilentlyContinue
}
