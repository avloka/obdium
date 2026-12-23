# Adds "<driver> + Logger" next to every installed PassThru driver.
# The original entries are not changed. -Uninstall removes everything again.
param([switch]$Uninstall)
$ErrorActionPreference = 'Stop'
$suffix = ' + Logger'
$home_ = Join-Path $env:ProgramFiles 'PassThruLogger'

$views = @()
if ([Environment]::Is64BitOperatingSystem) {
    $views += @{ Key = 'HKLM:\SOFTWARE\WOW6432Node\PassThruSupport.04.04'; Dll = 'logger32.dll'; Bits = 32 }
    $views += @{ Key = 'HKLM:\SOFTWARE\PassThruSupport.04.04'; Dll = 'logger64.dll'; Bits = 64 }
} else {
    $views += @{ Key = 'HKLM:\SOFTWARE\PassThruSupport.04.04'; Dll = 'logger32.dll'; Bits = 32 }
}

# Always start clean, so running it twice is harmless.
foreach ($v in $views) {
    if (Test-Path $v.Key) {
        Get-ChildItem $v.Key | Where-Object { $_.PSChildName.EndsWith($suffix) } | Remove-Item -Recurse -Force
    }
}
if (Test-Path $home_) { Remove-Item $home_ -Recurse -Force }
if ($Uninstall) { Write-Host 'Logger removed.'; return }

$count = 0
foreach ($v in $views) {
    if (-not (Test-Path $v.Key)) { continue }
    foreach ($entry in @(Get-ChildItem $v.Key)) {
        $driver = $entry.GetValue('FunctionLibrary')
        if (-not $driver) { continue }
        $count++
        $dir = Join-Path $home_ "$count-$($v.Bits)bit"
        New-Item -ItemType Directory -Force $dir | Out-Null
        $dll = Join-Path $dir 'logger.dll'
        Copy-Item (Join-Path $PSScriptRoot $v.Dll) $dll
        Set-Content (Join-Path $dir 'logger.ini') "[logger]`r`ndriver=$driver" -Encoding Unicode

        $new = Join-Path $v.Key ($entry.PSChildName + $suffix)
        New-Item $new -Force | Out-Null
        foreach ($name in $entry.GetValueNames()) {
            if ($name -eq '') { continue }
            New-ItemProperty $new -Name $name -Value $entry.GetValue($name, $null, 'DoNotExpandEnvironmentNames') -PropertyType $entry.GetValueKind($name) -Force | Out-Null
        }
        $label = $entry.GetValue('Name')
        if (-not $label) { $label = $entry.PSChildName }
        Set-ItemProperty $new -Name 'Name' -Value ($label + $suffix)
        Set-ItemProperty $new -Name 'FunctionLibrary' -Value $dll
        Write-Host "Added: $label$suffix ($($v.Bits)-bit)  ->  $driver"
    }
}
if ($count -eq 0) { Write-Host 'No PassThru driver found. Install the Openport driver first.' }
else { Write-Host "`nLogs will appear in $env:PUBLIC\Documents\PassThruLog" }
