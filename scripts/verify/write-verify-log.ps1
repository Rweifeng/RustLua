# verify.ps1 的日志写入器：绕开 Add-Content 在长流水线/并发读取时的流 provider 错误。
#
# 历史故障：完整 verify 在捕获 cargo 输出时反复出现 `Add-Content: Stream was not readable`，
# 导致门已执行到后半段却无法落日志。这里用 FileStream 显式以 ReadWrite 共享追加，并对瞬时
# 文件锁做有界重试；仍失败则抛出最后一次异常，不静默丢日志。

function Write-VerifyLog {
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path,
        [Parameter(Mandatory = $true)]
        [AllowEmptyCollection()]
        [AllowEmptyString()]
        [string[]]$Lines
    )

    if ($null -eq $Lines -or $Lines.Count -eq 0) { return }
    $encoding = [System.Text.UTF8Encoding]::new($false)
    $text = ($Lines -join [Environment]::NewLine) + [Environment]::NewLine
    $bytes = $encoding.GetBytes($text)
    $lastError = $null

    for ($attempt = 0; $attempt -lt 6; $attempt++) {
        $stream = $null
        try {
            $stream = [System.IO.File]::Open(
                $Path,
                [System.IO.FileMode]::Append,
                [System.IO.FileAccess]::Write,
                [System.IO.FileShare]::ReadWrite
            )
            $stream.Write($bytes, 0, $bytes.Length)
            $stream.Flush()
            return
        }
        catch [System.IO.IOException] {
            $lastError = $_
            if ($attempt -lt 5) {
                Start-Sleep -Milliseconds (25 * ($attempt + 1))
            }
        }
        finally {
            if ($null -ne $stream) { $stream.Dispose() }
        }
    }

    throw $lastError
}
