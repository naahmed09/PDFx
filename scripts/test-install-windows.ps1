# Installs silently and runs every feature check with the app's outbound traffic blocked.
# Run from an elevated PowerShell:  scripts\test-install-windows.ps1 path\to\setup.exe
param([Parameter(Mandatory)][string]$Installer)
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot
# Not under TEMP: it can be a shortened 8.3 path, which firewall rules reject.
$target = Join-Path $env:SystemDrive "\pdfx-install-test"
$p = Start-Process -FilePath $Installer -ArgumentList "/S", "/D=$target" -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "installer failed with $($p.ExitCode)" }
foreach ($file in "pdfx.exe", "tesseract.exe", "pdfium.dll", "tessdata\eng.traineddata") {
  if (-not (Test-Path (Join-Path $target $file))) { throw "missing after install: $file" }
}
$rules = foreach ($exe in "pdfx.exe", "tesseract.exe") {
  New-NetFirewallRule -DisplayName "pdfx-test-$exe" -Direction Outbound -Action Block -Program (Join-Path $target $exe)
}
try {
  $report = Join-Path $env:TEMP "pdfx-selftest.txt"
  $run = Start-Process -FilePath (Join-Path $target "pdfx.exe") `
    -ArgumentList "--selftest", "`"$root\tests\fixtures`"", "`"$report`"" -Wait -PassThru
  Get-Content $report
  if ($run.ExitCode -ne 0) { throw "self-test failed" }
} finally {
  $rules | Remove-NetFirewallRule
}
