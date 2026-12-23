# Installs over a fake driver, talks through the logger, checks the log, uninstalls.
$ErrorActionPreference = 'Stop'
$test = $PSScriptRoot
$dist = Join-Path $test '..\dist'
$keys = @{ 32 = 'HKLM:\SOFTWARE\WOW6432Node\PassThruSupport.04.04'; 64 = 'HKLM:\SOFTWARE\PassThruSupport.04.04' }
foreach ($bits in 32, 64) {
    $k = Join-Path $keys[$bits] 'Fake Device'
    New-Item $k -Force | Out-Null
    Set-ItemProperty $k Name 'Fake Device'
    Set-ItemProperty $k FunctionLibrary (Join-Path $test "fake$bits.dll")
    New-ItemProperty $k -Name CAN -Value 1 -PropertyType DWord -Force | Out-Null
}
& (Join-Path $dist 'install.ps1')
& (Join-Path $dist 'install.ps1')  # twice must be harmless
foreach ($bits in 32, 64) {
    $new = Get-ItemProperty (Join-Path $keys[$bits] 'Fake Device + Logger')
    if ($new.CAN -ne 1) { throw "capability flag not copied ($bits)" }
    & (Join-Path $test "harness$bits.exe") $new.FunctionLibrary
    if ($LASTEXITCODE -ne 0) { throw "harness$bits failed: $LASTEXITCODE" }
}
$logs = Get-ChildItem "$env:PUBLIC\Documents\PassThruLog\*.log"
$text = ($logs | Get-Content) -join "`n"
$logs | Get-Content
foreach ($want in '> proto=6', '00 00 07 E0 18 02', '< proto=6', '00 00 07 E8 58 00 00') {
    if (-not $text.Contains($want)) { throw "missing in log: $want" }
}
& (Join-Path $dist 'install.ps1') -Uninstall
foreach ($bits in 32, 64) {
    if (Test-Path (Join-Path $keys[$bits] 'Fake Device + Logger')) { throw "not removed ($bits)" }
    if (-not (Test-Path (Join-Path $keys[$bits] 'Fake Device'))) { throw "original removed ($bits)" }
}
'PASS'
