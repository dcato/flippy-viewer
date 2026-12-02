param(
    [switch]$Force,
    [switch]$SkipDownloads
)

$ErrorActionPreference = "Stop"

$repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$samplesDir = Join-Path $repoRoot "samples"
$decodeImgsDir = Join-Path $samplesDir "decode_imgs"
$manifestPath = Join-Path $PSScriptRoot "corpus.json"

New-Item -ItemType Directory -Force -Path $samplesDir | Out-Null

# Locate MSVC vcvars64.bat if link.exe is not already on PATH
function Invoke-CargoBenchCorpus {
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
    Write-Host "==> Building bench-corpus helper (--release)"
    Invoke-CargoBenchCorpus @("build", "--release", "-p", "bench-corpus")
    $benchExe = Join-Path $repoRoot "target\release\bench-corpus.exe"

    if (-not $SkipDownloads) {
        $manifest = Get-Content $manifestPath -Raw | ConvertFrom-Json
        Write-Host "==> Downloading public-domain / CC / free-use comics into samples/"
        foreach ($item in $manifest.downloads) {
            $dest = Join-Path $samplesDir $item.filename
            if ((Test-Path $dest) -and -not $Force) {
                $mb = [math]::Round((Get-Item $dest).Length / 1MB, 2)
                Write-Host "skip  $($item.filename) ($mb MB, already exists)"
                continue
            }
            if ($item.format -eq "pdf-zip-to-cbz") {
                $tmpZip = Join-Path $samplesDir ($item.filename + ".src.zip")
                Write-Host "fetch $($item.url) -> $tmpZip"
                & curl.exe -fSL -o $tmpZip $item.url
                if ($LASTEXITCODE -ne 0) { throw "curl failed for $($item.url)" }
                Write-Host "conv  $tmpZip -> $dest"
                & $benchExe pdf-zip-to-cbz $tmpZip $dest
                if ($LASTEXITCODE -ne 0) { throw "pdf-zip-to-cbz failed for $tmpZip" }
                Remove-Item $tmpZip -ErrorAction SilentlyContinue
            } else {
                Write-Host "fetch $($item.url) -> $dest"
                & curl.exe -fSL -o $dest $item.url
                if ($LASTEXITCODE -ne 0) { throw "curl failed for $($item.url)" }
            }
        }
    }

    Write-Host "==> Generating deterministic 4K / 8K synthetic CBZ benchmarks"
    $genArgs = @("generate", $samplesDir)
    if ($Force) { $genArgs += "--force" }
    & $benchExe @genArgs
    if ($LASTEXITCODE -ne 0) { throw "bench-corpus generate failed" }

    Write-Host "==> Extracting representative images for decode_samples into samples/decode_imgs/"
    & $benchExe extract-decode-samples $samplesDir $decodeImgsDir
    if ($LASTEXITCODE -ne 0) { throw "bench-corpus extract-decode-samples failed" }

    Write-Host "==> Verifying the corpus against scripts/bench/corpus.json (SHA-256)"
    & $benchExe verify $samplesDir $manifestPath
    if ($LASTEXITCODE -ne 0) { throw "bench-corpus verify failed: the corpus differs from corpus.json" }

    Write-Host "==> Corpus ready:"
    Get-ChildItem $samplesDir -File | Select-Object Name, @{N='SizeMB';E={[math]::Round($_.Length/1MB,2)}} | Format-Table -AutoSize
}
finally {
    Pop-Location
}
