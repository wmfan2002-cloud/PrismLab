#Requires -Version 7.0
<# File-only launcher checks: temporary synthetic records, no user directories, Agent or service. #>
[CmdletBinding()]
param([string]$EvidenceDirectory)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
. (Join-Path $PSScriptRoot '../lib/launcher.ps1')
if (-not $EvidenceDirectory) { $EvidenceDirectory = Join-Path ([IO.Path]::GetTempPath()) "prismlab-launch-receipt-$([Guid]::NewGuid().ToString('N'))" }
$root = [IO.Path]::GetFullPath($EvidenceDirectory)
if (Test-Path -LiteralPath $root) { throw 'Choose a new synthetic receipt fixture directory.' }
$workspace = Join-Path $root '中文 workspace'
$private = Join-Path $root 'private'
foreach ($path in @($workspace, $private)) { [IO.Directory]::CreateDirectory($path) | Out-Null }
$ready = Join-Path $private 'web-ready-this-attempt.json'
$path = $ready + '.startup-error.json'
$code = 'project_workspace_conflict'
$message = '此 Project 已登记在另一个工作区。请返回原工作区，或将此副本作为新 Project 创建。'
$receipt = @{ schema_version = 1; ready_file = $ready; workspace = $workspace; project_id = 'fixture'; error = @{ code = $code; message = $message } }
$passed = [Collections.Generic.List[string]]::new()
function Assert-True([bool]$Condition, [string]$Message) { if (-not $Condition) { throw $Message } }
function Save-Receipt($Value) { $Value | ConvertTo-Json -Depth 5 -Compress | Set-Content -LiteralPath $path -Encoding utf8NoBOM }

Assert-True ($null -eq (Get-PrismStartupFailure $private $workspace 'fixture' $ready)) 'Absent receipt was invented.'
Save-Receipt $receipt
$failure = Get-PrismStartupFailure $private $workspace 'fixture' $ready
Assert-True ($failure -ceq "[$code]: $message") 'Exact startup reason was lost.'
$observation = Get-PrismLaunchObservation $private $workspace 'fixture' $ready
Assert-True ($null -eq $observation.Connection -and $observation.Failure -ceq $failure) 'Background failure requires a process handle or stderr.'
$passed.Add('background_without_stderr_or_process_handle_uses_exact_receipt')

foreach ($field in @('project_id', 'workspace', 'ready_file')) {
    $wrong = $receipt.Clone()
    $wrong[$field] = switch ($field) { 'project_id' { 'another' }; 'workspace' { Join-Path $root 'other' }; 'ready_file' { Join-Path $private 'other-ready.json' } }
    Save-Receipt $wrong
    Assert-True ($null -eq (Get-PrismStartupFailure $private $workspace 'fixture' $ready)) "Mismatched $field was treated as this attempt."
}
Save-Receipt $receipt
Assert-True ($null -eq (Get-PrismStartupFailure $private $workspace 'fixture' (Join-Path $private 'not-this-ready.json'))) 'Reader selected a newest receipt instead of the named attempt.'
$passed.Add('project_workspace_and_attempt_identity_are_required')

foreach ($invalid in @('{"schema_version":1,', ('x' * 16385), '{}', '{"schema_version":99}')) {
    [IO.File]::WriteAllText($path, $invalid, [Text.UTF8Encoding]::new($false))
    Assert-True ($null -eq (Get-PrismStartupFailure $private $workspace 'fixture' $ready)) 'Partial or oversized data became a diagnosis.'
}
Save-Receipt $receipt
Assert-True ($null -ne (Get-PrismStartupFailure $private $workspace 'fixture' $ready)) 'A partial write prevented a later complete receipt.'
$passed.Add('partial_invalid_and_oversized_receipts_are_ignored_and_retried')

$savedReader = (Get-Item Function:Get-PrismLiveService).ScriptBlock
try {
    function Get-PrismLiveService { param($PrivateState, $Workspace, $Project) return @{ ServiceId = 'winning-owner'; ReadyFile = 'another-ready-file' } }
    $winner = Get-PrismLaunchObservation $private $workspace 'fixture' $ready
    Assert-True ($winner.Connection.ServiceId -ceq 'winning-owner' -and $null -eq $winner.Failure) 'A failed candidate displaced a verified winning service.'
} finally { Set-Item Function:Get-PrismLiveService $savedReader }
$passed.Add('verified_winner_precedes_losing_candidates_receipt')

$serviceRecord = @{ schema_version = 1; service_id = 'old-service'; project_id = 'fixture'; workspace = (Join-Path $root 'original-workspace'); ready_file = $ready }
$serviceRecord | ConvertTo-Json -Compress | Set-Content -LiteralPath (Join-Path $private 'web-service.json') -Encoding utf8NoBOM
$cause = $null
try { Get-PrismLiveService $private $workspace 'fixture' | Out-Null } catch { $cause = $_.Exception.Message }
Assert-True ($cause -like '*此启动记录属于另一个工作区*请返回原工作区*新 Project*') 'Existing mismatched startup publication still has a generic cause.'
Assert-True ($cause -notlike '*已登记*') 'Publication mismatch was falsely presented as a verified registry fact.'
$passed.Add('old_service_publication_mismatch_is_actionable_without_registry_claim')

$fallback = Get-PrismUnconfirmedLaunchMessage $null
Assert-True ($fallback -like '*去掉 -Background*前台重试*' -and $fallback -notlike '*lifecycle*') 'Missing receipt points to nonexistent lifecycle evidence.'
Assert-True ((Get-PrismUnconfirmedLaunchMessage $failure).Contains($message)) 'Unconfirmed launch discarded a valid fixed error.'
$passed.Add('missing_diagnostics_offer_foreground_retry')

if ($IsWindows) {
    $outside = Join-Path $root 'outside'
    [IO.Directory]::CreateDirectory($outside) | Out-Null
    $linked = Join-Path $private 'linked'
    $null = New-Item -ItemType Junction -Path $linked -Target $outside
    $linkedReady = Join-Path $linked 'ready.json'
    $linkedReceipt = $receipt.Clone(); $linkedReceipt.ready_file = $linkedReady
    $linkedReceipt | ConvertTo-Json -Depth 5 -Compress | Set-Content -LiteralPath (Join-Path $outside 'ready.json.startup-error.json') -Encoding utf8NoBOM
    Assert-True ($null -eq (Get-PrismStartupFailure $private $workspace 'fixture' $linkedReady)) 'Linked receipt parent was followed.'
    $passed.Add('linked_parent_is_rejected')
}

@{ passed = $passed.ToArray(); count = $passed.Count; native_model_calls = 0 } | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $root 'result.json') -Encoding utf8NoBOM
Write-Host "Launcher startup receipt fixtures passed: $($passed.Count). Evidence: $root"
