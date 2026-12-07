param([string]$OutputFile, [Parameter(ValueFromRemainingArguments)][string[]]$Values)
$ErrorActionPreference = 'Stop'
@{
    arguments = @($Values)
    sentinel = [Environment]::GetEnvironmentVariable('PRISMLAB_LAUNCHER_TEST_SENTINEL', 'Process')
    working_directory = (Get-Location).Path
} | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $OutputFile -Encoding utf8
