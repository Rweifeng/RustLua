[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\verify\write-verify-log.ps1')

$path = Join-Path ([System.IO.Path]::GetTempPath()) ('rustlua-verify-log-' + [guid]::NewGuid().ToString('N') + '.log')
try {
    Write-VerifyLog -Path $path -Lines @('alpha', '中文日志', '')
    Write-VerifyLog -Path $path -Lines @('omega')
    $lines = @(Get-Content -LiteralPath $path -Encoding UTF8)
    if ($lines.Count -ne 4 -or $lines[0] -ne 'alpha' -or $lines[1] -ne '中文日志' -or $lines[2] -ne '' -or $lines[3] -ne 'omega') {
        throw '日志追加、空行或 UTF-8 内容不符合预期'
    }

    $before = (Get-Item -LiteralPath $path).Length
    Write-VerifyLog -Path $path -Lines @()
    $after = (Get-Item -LiteralPath $path).Length
    if ($before -ne $after) { throw '空日志批次不应改变文件' }
}
finally {
    Remove-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue
}

Write-Host 'verify_log_writer_ok cases=3'
