<#
.SYNOPSIS
Builds (or runs) SoundCraft on Windows with ASIO driver support enabled.

.DESCRIPTION
Enables cpal's ASIO backend (`--features asio`), verifies that LLVM (libclang.dll) is
available for bindgen, and sets CXXFLAGS so Steinberg's ASIO SDK headers resolve cleanly.
#>
[CmdletBinding()]
param(
    [switch]$DebugBuild,
    [switch]$Run,
    [switch]$Demo
)

$ErrorActionPreference = "Stop"

# Locate libclang.dll required by bindgen for asio-sys.
if (-not $env:LIBCLANG_PATH) {
    $candidates = @(
        "C:\Program Files\LLVM\bin",
        "C:\Program Files (x86)\LLVM\bin",
        "C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Tools\Llvm\x64\bin",
        "C:\Program Files\Microsoft Visual Studio\2022\BuildTools\VC\Tools\Llvm\x64\bin",
        "C:\Program Files (x86)\Microsoft Visual Studio\2019\BuildTools\VC\Tools\Llvm\x64\bin"
    )
    foreach ($dir in $candidates) {
        if (Test-Path (Join-Path $dir "libclang.dll")) {
            $env:LIBCLANG_PATH = $dir
            break
        }
    }
}

if (-not $env:LIBCLANG_PATH -or -not (Test-Path (Join-Path $env:LIBCLANG_PATH "libclang.dll"))) {
    Write-Error @"
LLVM (libclang.dll) was not found. It is required to compile cpal's ASIO bindings (asio-sys).
Install LLVM and re-run this script:
  winget install --id LLVM.LLVM
Then open a new terminal (or set `$env:LIBCLANG_PATH = 'C:\Program Files\LLVM\bin') and run .\build-asio.ps1 again.
"@
    exit 1
}

# Steinberg's ASIO SDK headers include "host/pc/asiolist.h" relative to the SDK root,
# which asio-sys's build script does not pass as an include directory (needed by both cl.exe and bindgen).
$asioDir = if ($env:CPAL_ASIO_DIR) { $env:CPAL_ASIO_DIR } else { Join-Path $env:TEMP "asio_sdk" }
$includeFlag = "/I$asioDir"
if ([string]::IsNullOrWhiteSpace($env:CXXFLAGS)) {
    $env:CXXFLAGS = $includeFlag
} elseif ($env:CXXFLAGS -notlike "*$includeFlag*") {
    $env:CXXFLAGS = "$env:CXXFLAGS $includeFlag"
}
$asioDirSlash = $asioDir -replace '\\', '/'
$clangInclude = "-I$asioDirSlash"
if ([string]::IsNullOrWhiteSpace($env:BINDGEN_EXTRA_CLANG_ARGS)) {
    $env:BINDGEN_EXTRA_CLANG_ARGS = $clangInclude
} elseif ($env:BINDGEN_EXTRA_CLANG_ARGS -notlike "*$clangInclude*") {
    $env:BINDGEN_EXTRA_CLANG_ARGS = "$env:BINDGEN_EXTRA_CLANG_ARGS $clangInclude"
}

$argsList = @()
if ($Run) {
    $argsList += "run"
} else {
    $argsList += "build"
}
if (-not $DebugBuild) {
    $argsList += "--release"
}
$argsList += @("-p", "soundcraft", "--features", "asio")
if ($Run -and $Demo) {
    $argsList += @("--", "--demo")
}

Write-Host "LIBCLANG_PATH = $env:LIBCLANG_PATH"
Write-Host "CXXFLAGS      = $env:CXXFLAGS"
Write-Host "Running: cargo $($argsList -join ' ')"
& cargo @argsList
exit $LASTEXITCODE
