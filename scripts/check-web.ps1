#Requires -Version 7.0
<#
.SYNOPSIS
Run the Web type, component/client test and production build checks, or coverage.
#>
[CmdletBinding()]
param([switch]$Coverage)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$repositoryRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$webRoot = Join-Path $repositoryRoot 'web'
Push-Location -LiteralPath $webRoot
try {
    if (-not (Test-Path -LiteralPath 'node_modules' -PathType Container)) {
        throw 'Frontend dependencies are missing. Run: npm --prefix web ci'
    }
    # npm.ps1 reconstructs its calling expression; the Windows native shim keeps arguments literal.
    $npmCommand = if ($IsWindows) { 'npm.cmd' } else { 'npm' }
    $npm = (Get-Command $npmCommand -ErrorAction Stop).Source
    $steps = if ($Coverage) { @('test:coverage') } else { @('check', 'build') }
    foreach ($step in $steps) {
        Write-Host "`n==> Web: $step"
        & $npm run $step
        if ($LASTEXITCODE -ne 0) { throw "Web $step failed (exit code $LASTEXITCODE)." }
    }
    Write-Host "`nWeb checks passed."
}
catch {
    [Console]::Error.WriteLine("PrismLab Web check failed: $($_.Exception.Message)")
    exit 1
}
finally { Pop-Location }
