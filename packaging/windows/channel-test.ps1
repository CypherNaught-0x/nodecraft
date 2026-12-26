<#
.SYNOPSIS
  Check that package.ps1 refuses a dev channel build before it does anything.
#>
$ErrorActionPreference = 'Stop'
$env:NODECRAFT_CHANNEL = 'dev'
try {
  & (Join-Path $PSScriptRoot 'package.ps1') -BuildOnly
} catch {
  if ("$_" -notmatch 'NODECRAFT_CHANNEL') { throw "package.ps1 failed for another reason: $_" }
  Write-Output 'release channel ok'
  exit 0
} finally {
  Remove-Item Env:NODECRAFT_CHANNEL
}
throw 'package.ps1 ran with the dev channel'
