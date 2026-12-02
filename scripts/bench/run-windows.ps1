param(
    [switch]$SkipBuild,
    [switch]$SkipTests,
    [switch]$Quick,
    [string]$OutMarkdown = ""
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$samplesDir = Join-Path $repoRoot "samples"
$decodeImgsDir = Join-Path $samplesDir "decode_imgs"
$measureScript = Join-Path $PSScriptRoot "measure-gui.ps1"
$exePath = Join-Path $repoRoot "target\release\flippy-viewer.exe"

function Invoke-CargoMsvc {
    param([string[]]$CargoArgs)
    $argLine = ($CargoArgs | ForEach-Object { if ($_ -match '\s') { "`"$_`"" } else { $_ } }) -join ' '
    if (Get-Command link.exe -ErrorAction SilentlyContinue) {
        & cargo @CargoArgs
        if ($LASTEXITCODE -ne 0) { throw "cargo failed with exit code $LASTEXITCODE" }
        return
    }
    $vcvars = @(
        "C:\Program Files\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
        "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
        "C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat",
        "C:\Program Files\Microsoft Visual Studio\2022\Professional\VC\Auxiliary\Build\vcvars64.bat",
        "C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Auxiliary\Build\vcvars64.bat"
    ) | Where-Object { Test-Path $_ } | Select-Object -First 1

    if (-not $vcvars) {
        throw "MSVC link.exe not found. Run from a Visual Studio Developer Prompt or install Visual Studio Build Tools."
    }
    cmd /c "call `"$vcvars`" >nul && cargo $argLine"
    if ($LASTEXITCODE -ne 0) { throw "cargo failed with exit code $LASTEXITCODE" }
}

Push-Location $repoRoot
try {
    if (-not $SkipBuild) {
        Write-Host "==> Building flippy-viewer (--release)"
        Invoke-CargoMsvc @("build", "--release")
    }
    if (-not (Test-Path $exePath)) {
        throw "Release binary not found at $exePath. Re-run without -SkipBuild."
    }

    $binMB = [math]::Round((Get-Item $exePath).Length / 1MB, 2)
    $cpuName = (Get-ItemProperty "HKLM:\HARDWARE\DESCRIPTION\System\CentralProcessor\0" -ErrorAction SilentlyContinue).ProcessorNameString
    $osVer = [System.Environment]::OSVersion.ToString()
    $cores = [System.Environment]::ProcessorCount
    $rustcVer = (& rustc --version)

    Write-Host "==> Environment"
    Write-Host "OS:     $osVer"
    Write-Host "CPU:    $cpuName ($cores logical processors)"
    Write-Host "Rust:   $rustcVer"
    Write-Host "Binary: $exePath ($binMB MB)"

    if (-not $SkipTests) {
        Write-Host ""
        Write-Host "==> Running cargo test --release"
        Invoke-CargoMsvc @("test", "--release")
    }

    if (Test-Path $decodeImgsDir) {
        Write-Host ""
        Write-Host "==> Running decode_samples microbenchmark (target 1600x2400)"
        $prevSamples = $env:FLIPPY_VIEWER_SAMPLES
        $env:FLIPPY_VIEWER_SAMPLES = $decodeImgsDir
        try {
            Invoke-CargoMsvc @("test", "--release", "decode_samples", "--", "--ignored", "--nocapture")
        } finally {
            if ($null -ne $prevSamples) { $env:FLIPPY_VIEWER_SAMPLES = $prevSamples } else { Remove-Item Env:FLIPPY_VIEWER_SAMPLES -ErrorAction SilentlyContinue }
        }
    } else {
        Write-Warning "samples/decode_imgs not found; run scripts/bench/setup-corpus.ps1 first."
    }

    Write-Host ""
    Write-Host "==> Running GUI scenarios"

    $scenarios = @(
        @{ Label = "Idle (cold)"; Sample = ""; Wait = 2; Flips = 0; Interval = 250; Spread = $false; Jump = $false; Backend = "" },
        @{ Label = "Pepper&Carrot Ep.6 (CBZ)"; Sample = "peppercarrot_episode06.cbz"; Wait = 2; Flips = 5; Interval = 250; Spread = $false; Jump = $false; Backend = "" },
        @{ Label = "Black Terror #24 (CBR)"; Sample = "Black_Terror_024_42p.cbr"; Wait = 2; Flips = 8; Interval = 250; Spread = $false; Jump = $false; Backend = "" },
        @{ Label = "Black Terror #24 (CBR End->Home)"; Sample = "Black_Terror_024_42p.cbr"; Wait = 2; Flips = 0; Interval = 250; Spread = $false; Jump = $true; Backend = "" },
        @{ Label = "Black Jack Vol.1 (CBZ 209p)"; Sample = "blackjack_ni_yoroshiku_01.cbz"; Wait = 2; Flips = 15; Interval = 150; Spread = $false; Jump = $false; Backend = "" },
        @{ Label = "Black Jack Vol.1 (Spread, fullscreen)"; Sample = "blackjack_ni_yoroshiku_01.cbz"; Wait = 2; Flips = 8; Interval = 250; Spread = $true; Jump = $false; Backend = "" },
        @{ Label = "4K JPEG Stored (3840x5400)"; Sample = "bench_4k_jpeg_stored.cbz"; Wait = 3; Flips = 10; Interval = 250; Spread = $false; Jump = $false; Backend = "" },
        @{ Label = "4K JPEG Deflate (3840x5400)"; Sample = "bench_4k_jpeg_deflate.cbz"; Wait = 3; Flips = 10; Interval = 250; Spread = $false; Jump = $false; Backend = "" },
        @{ Label = "4K PNG Stored (3840x5400)"; Sample = "bench_4k_png_stored.cbz"; Wait = 3; Flips = 5; Interval = 350; Spread = $false; Jump = $false; Backend = "" },
        @{ Label = "8K JPEG Stored (6000x8400)"; Sample = "bench_8k_jpeg_stored.cbz"; Wait = 4; Flips = 5; Interval = 500; Spread = $false; Jump = $false; Backend = "" },
        @{ Label = "Black Jack Vol.1 (DX12)"; Sample = "blackjack_ni_yoroshiku_01.cbz"; Wait = 2; Flips = 15; Interval = 150; Spread = $false; Jump = $false; Backend = "dx12" }
    )

    if ($Quick) {
        $scenarios = $scenarios | Where-Object { $_.Label -in @("Pepper&Carrot Ep.6 (CBZ)", "Black Jack Vol.1 (CBZ 209p)", "4K JPEG Stored (3840x5400)") }
    }

    $results = @()
    foreach ($sc in $scenarios) {
        $samplePath = ""
        if ($sc.Sample -ne "") {
            $samplePath = Join-Path $samplesDir $sc.Sample
            if (-not (Test-Path $samplePath)) {
                Write-Warning "Skipping '$($sc.Label)': missing $samplePath"
                continue
            }
        }
        Write-Host "  -> $($sc.Label)..."
        $params = @{
            ExePath           = $exePath
            Label             = $sc.Label
            SamplePath        = $samplePath
            WaitAfterPage0Sec = $sc.Wait
            FlipCount         = $sc.Flips
            FlipIntervalMs    = $sc.Interval
            WgpuBackend       = $sc.Backend
        }
        if ($sc.Spread) { $params.SpreadMode = $true }
        if ($sc.Jump) { $params.JumpEndHome = $true }
        $r = & $measureScript @params
        $results += $r
    }

    $lines = @()
    $lines += "| Scenario | Backend | Window (ms) | Page0 Wall (ms) | Page0 Dec (ms) | Avg Dec (ms) | Min-Max (ms) | Final WS (MB) | Peak WS (MB) | Priv (MB) | CPU (ms) | OK |"
    $lines += "|---|---|---:|---:|---:|---:|---|---:|---:|---:|---:|:---:|"
    foreach ($r in $results) {
        $p0w = if ($r.Page0WallMs -ge 0) { "$($r.Page0WallMs)" } else { "-" }
        $p0d = if ($null -ne $r.Page0Ms) { "$($r.Page0Ms)" } else { "-" }
        $avg = if ($null -ne $r.AvgDecodeMs) { "$($r.AvgDecodeMs)" } else { "-" }
        $mm = if ($null -ne $r.MinDecodeMs) { "$($r.MinDecodeMs)-$($r.MaxDecodeMs)" } else { "-" }
        $lines += "| $($r.Label) | $($r.Backend) | $($r.HwndMs) | $p0w | $p0d | $avg | $mm | $($r.FinalWsMB) | $($r.PeakWsMB) | $($r.FinalPrivMB) | $($r.CpuMs) | $($r.Responding) |"
    }

    Write-Host ""
    Write-Host "==> GUI Benchmark Summary"
    $lines | ForEach-Object { Write-Host $_ }

    if ($OutMarkdown -ne "") {
        $lines | Set-Content -Path $OutMarkdown -Encoding UTF8
        Write-Host "Saved summary table to $OutMarkdown"
    }
}
finally {
    Pop-Location
}
