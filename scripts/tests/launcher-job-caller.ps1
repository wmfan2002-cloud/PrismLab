param([string]$Launcher, [string]$Workspace, [string]$PrivateState, [string]$Signal, [string]$Result)
$ErrorActionPreference = 'Stop'
while (-not (Test-Path -LiteralPath $Signal)) { Start-Sleep -Milliseconds 30 }
& $Launcher -Workspace $Workspace -PrivateState $PrivateState -Project fixture -Port 0 -NoBrowser -SkipBuild -Background
@{ launched = $true } | ConvertTo-Json | Set-Content -LiteralPath $Result -Encoding utf8
# The test disposes the kill-on-close Job while this caller is still alive.
while ($true) { Start-Sleep -Milliseconds 100 }
