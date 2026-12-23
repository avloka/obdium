# Adds "<driver> + Logger" next to every installed PassThru driver.
# The original entries are not changed. -Uninstall removes everything again.
# Registry keys are handled through .NET: PowerShell's own path commands treat
# the "/" in names like "ISO/CAN" as a folder separator.
param([switch]$Uninstall)
$ErrorActionPreference = 'Stop'
$suffix = ' + Logger'
$home_ = Join-Path $env:ProgramFiles 'PassThruLogger'
$subkey = 'SOFTWARE\PassThruSupport.04.04'

$views = @()
if ([Environment]::Is64BitOperatingSystem) {
    $views += @{ View = 'Registry32'; Dll = 'logger32.dll'; Bits = 32 }
    $views += @{ View = 'Registry64'; Dll = 'logger64.dll'; Bits = 64 }
} else {
    $views += @{ View = 'Registry32'; Dll = 'logger32.dll'; Bits = 32 }
}

function Open-Root($view) {
    [Microsoft.Win32.RegistryKey]::OpenBaseKey('LocalMachine', $view).OpenSubKey($subkey, $true)
}

# True if this key, or one below it, points at the logger.
function Test-Ours($parent, $name) {
    $key = $parent.OpenSubKey($name)
    $dll = [string]$key.GetValue('FunctionLibrary')
    $found = $dll.StartsWith($home_, [StringComparison]::OrdinalIgnoreCase)
    if (-not $dll) {
        foreach ($child in $key.GetSubKeyNames()) { if (Test-Ours $key $child) { $found = $true } }
    }
    $key.Close()
    return $found
}

# Always start clean, so running it twice is harmless.
foreach ($v in $views) {
    $root = Open-Root $v.View
    if (-not $root) { continue }
    foreach ($name in $root.GetSubKeyNames()) {
        if (Test-Ours $root $name) { $root.DeleteSubKeyTree($name) }
    }
}
if (Test-Path $home_) { Remove-Item $home_ -Recurse -Force }
if ($Uninstall) { Write-Host 'Logger removed.'; return }

$count = 0
foreach ($v in $views) {
    $root = Open-Root $v.View
    if (-not $root) { continue }
    foreach ($keyName in $root.GetSubKeyNames()) {
        $entry = $root.OpenSubKey($keyName)
        $driver = [string]$entry.GetValue('FunctionLibrary')
        if (-not $driver) { continue }
        $count++
        $dir = Join-Path $home_ "$count-$($v.Bits)bit"
        New-Item -ItemType Directory -Force $dir | Out-Null
        $dll = Join-Path $dir 'logger.dll'
        Copy-Item (Join-Path $PSScriptRoot $v.Dll) $dll
        Set-Content (Join-Path $dir 'logger.ini') "[logger]`r`ndriver=$driver" -Encoding Unicode

        $new = $root.CreateSubKey($keyName + $suffix)
        foreach ($name in $entry.GetValueNames()) {
            $new.SetValue($name, $entry.GetValue($name, $null, 'DoNotExpandEnvironmentNames'), $entry.GetValueKind($name))
        }
        $label = [string]$entry.GetValue('Name')
        if (-not $label) { $label = $keyName }
        $new.SetValue('Name', $label + $suffix)
        $new.SetValue('FunctionLibrary', $dll)
        $new.Close()
        Write-Host "Added: $label$suffix ($($v.Bits)-bit)  ->  $driver"
    }
}
if ($count -eq 0) { Write-Host 'No PassThru driver found. Install the Openport driver first.' }
else { Write-Host "`nLogs will appear in $env:PUBLIC\Documents\PassThruLog" }
