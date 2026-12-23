# Installs over a fake driver, talks through the logger, checks the log, uninstalls.
$ErrorActionPreference = 'Stop'
$test = $PSScriptRoot
$dist = Join-Path $test '..\dist'
$keys = @{ 32 = 'HKLM:\SOFTWARE\WOW6432Node\PassThruSupport.04.04'; 64 = 'HKLM:\SOFTWARE\PassThruSupport.04.04' }
# A name with "/", as the Tactrix driver has.
$name = 'Fake ISO/CAN Device'
function Root($bits) {
    [Microsoft.Win32.RegistryKey]::OpenBaseKey('LocalMachine', "Registry$bits").CreateSubKey('SOFTWARE\PassThruSupport.04.04')
}
foreach ($bits in 32, 64) {
    $k = (Root $bits).CreateSubKey($name)
    $k.SetValue('Name', $name)
    $k.SetValue('FunctionLibrary', (Join-Path $test "fake$bits.dll"))
    $k.SetValue('CAN', 1, 'DWord')
    # The nested leftover the first installer made.
    $junk = (Root $bits).CreateSubKey('Fake ISO\CAN Device + Logger')
    $junk.SetValue('FunctionLibrary', (Join-Path $env:ProgramFiles 'PassThruLogger\1-32bit\logger.dll'))
}
& (Join-Path $dist 'install.ps1')
& (Join-Path $dist 'install.ps1')  # twice must be harmless
foreach ($bits in 32, 64) {
    $names = (Root $bits).GetSubKeyNames()
    if ($names -contains 'Fake ISO') { throw "leftover not cleaned ($bits)" }
    $new = (Root $bits).OpenSubKey("$name + Logger")
    if (-not $new) { throw "entry missing ($bits): $names" }
    if ($new.GetValue('CAN') -ne 1) { throw "capability flag not copied ($bits)" }
    & (Join-Path $test "harness$bits.exe") $new.GetValue('FunctionLibrary')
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
    $names = @((Root $bits).GetSubKeyNames())
    if ($names -contains "$name + Logger") { throw "not removed ($bits)" }
    if ($names -notcontains $name) { throw "original removed ($bits)" }
}
'PASS'
