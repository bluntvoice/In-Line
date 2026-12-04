[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$InstallDirectory,
    [Parameter(Mandatory)][ValidateSet('install','uninstall','rollback','finalize','optional-desktop')][string]$Operation,
    [string]$PayloadDirectory,
    [string]$ProductVersion,
    [string]$Publisher,
    [string]$BundleId,
    [string]$DesktopDirectory,
    [string]$ProgramsDirectory,
    [string]$StartMenuFolder,
    [ValidateSet('CurrentUser','LocalMachine')][string]$RegistryHive = 'CurrentUser',
    [int]$CreateStartMenu = 0,
    [int]$CreateDesktop = 0,
    [int]$RemoveShortcuts = 1,
    [int]$EstimatedSize = 0,
    [ValidateSet(0,1)][int]$InteractiveMaintenance = 0
)
$ErrorActionPreference = 'Stop'
try {
    Add-Type -Path (Join-Path $PSScriptRoot 'InstallGuard.cs'),(Join-Path $PSScriptRoot 'InstallMetadata.cs') -ReferencedAssemblies 'System.dll','System.Core.dll','System.Xml.dll'
    $options = [InLine.Installer.MetadataOptions]::new()
    $options.Version=$ProductVersion; $options.Publisher=$Publisher; $options.BundleId=$BundleId
    if (!$StartMenuFolder.StartsWith('.')) { throw 'Invalid start menu folder transport' }
    $options.Desktop=$DesktopDirectory; $options.Programs=$ProgramsDirectory; $options.StartMenuFolder=$StartMenuFolder.Substring(1); $options.Hive=$RegistryHive
    $options.StartMenu=($CreateStartMenu -eq 1); $options.DesktopShortcut=($CreateDesktop -eq 1); $options.RemoveShortcuts=($RemoveShortcuts -eq 1); $options.EstimatedSize=$EstimatedSize
    $options.MaintenanceProtocol=$true
    $options.InteractiveMaintenance=($InteractiveMaintenance -eq 1)
    if ($Operation -eq 'install') {
        # Match the original NSIS EstimatedSize: packaged payload plus the
        # generated uninstaller, in whole KiB. Read only the private staged file.
        $uninstaller = [IO.FileInfo]::new((Join-Path $PayloadDirectory 'uninstall.exe'))
        $options.EstimatedSize += [int][Math]::Floor($uninstaller.Length / 1024)
    }
    if ($Operation -eq 'optional-desktop') {
        $result = [InLine.Installer.Guard]::OptionalDesktop($InstallDirectory,$options)
    } else {
        $result = [InLine.Installer.Guard]::Run($InstallDirectory, $PayloadDirectory, $Operation, -1, $options)
    }
    if ($result.Code -eq 0) {
        Write-Output '00'
    } else {
        $reason = switch ($result.Reason) {
            'legacy_holder' { '10' }
            'interaction_required' { '11' }
            'holder_unverified' { '12' }
            'confirmation_unavailable' { '13' }
            'cancelled' { '14' }
            'drain_pending' { '15' }
            'permission' { '16' }
            'transaction' { '17' }
            'file_busy' { '21' }
            default { '19' }
        }
        if ($result.Code -eq 2) { $reason = '18' }
        $summary = @($result.Holders | Where-Object { $_.IdentityConfirmed -and $_.Path -and $_.Pid -gt 0 } |
            Select-Object -First 4 | ForEach-Object { '{0} (PID {1})' -f [IO.Path]::GetFileName($_.Path), $_.Pid })
        try {
            $summary += [InLine.Installer.Guard]::SaveDiagnostic(($result | ConvertTo-Json -Depth 6 -Compress))
        } catch {
            $summary += 'Diagnostic unavailable'
        }
        Write-Output ($reason + ' ' + ($summary -join '; '))
    }
    exit $result.Code
} catch {
    Write-Output '20 Installer safety check unavailable'
    exit 3
}
