[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$engineRoot = Join-Path $repoRoot "engine"
$previousRequireGpu = $env:RUSTLUA_REQUIRE_GPU
$requireGpu = if ($env:CI -eq "true") { "0" } else { "1" }

Push-Location $engineRoot
try {
    $env:RUSTLUA_REQUIRE_GPU = $requireGpu
    Write-Host "gpu_suite_begin mode=single-thread require_gpu=$requireGpu ci=$($env:CI)"
    & cargo test -p rustlua-gpu --lib -- --test-threads=1
    $code = $LASTEXITCODE
    if ($code -ne 0) { exit $code }
    Write-Host "gpu_suite_ok mode=single-thread require_gpu=$requireGpu"
    exit 0
}
finally {
    $env:RUSTLUA_REQUIRE_GPU = $previousRequireGpu
    Pop-Location
}
