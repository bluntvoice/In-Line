[CmdletBinding()]
param([string]$OutputDirectory)
$ErrorActionPreference = 'Stop'
$repository = [IO.Directory]::GetParent($PSScriptRoot).FullName
if (!$OutputDirectory) { $OutputDirectory = Join-Path $repository ('release/installer-guard-tests-' + [guid]::NewGuid().ToString('N')) }
$testRoot = [IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path -LiteralPath $testRoot) { throw 'Use a new isolated output directory' }
New-Item -ItemType Directory -Path $testRoot | Out-Null
Add-Type -Path (Join-Path $repository 'src-tauri/windows/InstallGuard.cs'),(Join-Path $repository 'src-tauri/windows/InstallMetadata.cs') -ReferencedAssemblies 'System.dll','System.Core.dll','System.Xml.dll'
$names = [InLine.Installer.Guard]::Names
$results = [Collections.Generic.List[object]]::new()
function Assert($condition, [string]$message) { if (!$condition) { throw $message } }
function Fixture([string]$name, [bool]$old = $true) {
    $root = Join-Path $testRoot $name
    $payload = Join-Path $testRoot ($name + '-payload')
    New-Item -ItemType Directory -Path $root,$payload | Out-Null
    foreach ($file in $names) {
        [IO.File]::WriteAllText((Join-Path $payload $file), ('new-' + $file))
        if ($old) { [IO.File]::WriteAllText((Join-Path $root $file), ('old-' + $file)) }
    }
    foreach ($file in @('inline.db','authorization.dpapi','preferences.json','config.toml')) { [IO.File]::WriteAllText((Join-Path $root $file), 'synthetic protected bytes') }
    return @{root=$root;payload=$payload}
}
function Snapshot([string]$root) {
    $map = @{}
    Get-ChildItem -LiteralPath $root -File | ForEach-Object { $map[$_.Name] = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash }
    return $map
}
function EqualSnapshot($a, $b) { Assert ($a.Count -eq $b.Count) 'File count changed'; foreach ($name in $a.Keys) { Assert ($a[$name] -eq $b[$name]) ('Changed bytes: ' + $name) } }
function Pass([string]$name) { $results.Add(@{name=$name;passed=$true}) }

$legacy='D:(A;ID;FA;;;BA)(A;ID;FA;;;SY)(A;ID;0x1200a9;;;BU)'
Assert ([InLine.Installer.Guard]::AccessEquivalent($legacy,$legacy.Replace('D:','D:AI'))) 'Documented AI conversion rejected'
Assert (![InLine.Installer.Guard]::AccessEquivalent($legacy.Replace('D:','D:AI'),$legacy)) 'AI downgrade accepted'
foreach($different in @($legacy.Replace('D:','D:P'),$legacy.Replace('0x1200a9','FA'),$legacy.Replace(';;;BU',';;;WD'),$legacy.Replace(';ID;',';;'),($legacy+'(A;;FA;;;WD)'),'D:(A;ID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;0x1200a9;;;BU)')) {
    Assert (![InLine.Installer.Guard]::AccessEquivalent($legacy,$different)) 'Changed ACL security policy accepted'
}
Pass 'documented legacy AI conversion only; reject changed protection, SID, rights, flags, extra or reordered ACEs'

$f=Fixture 'fresh' $false; $before=Snapshot $f.root
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1); Assert ($r.Code -eq 0) $r.Message
foreach ($name in $names) { Assert ((Get-FileHash (Join-Path $f.root $name)).Hash -eq (Get-FileHash (Join-Path $f.payload $name)).Hash) 'Incomplete fresh group' }
Assert (Test-Path (Join-Path $f.root '.in-line-install-transaction')) 'Missing launch barrier'
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'finalize',-1); Assert ($r.Code -eq 0) $r.Message
foreach ($name in $before.Keys) { Assert ((Snapshot $f.root)[$name] -eq $before[$name]) 'Protected data changed' }; Pass 'fresh install, full group and protected data'

foreach ($operation in @('install','uninstall')) {
    foreach ($point in 1..5) {
        $f=Fixture ($operation+'-fault-'+$point); $before=Snapshot $f.root
        $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,$operation,$point)
        Assert ($r.Code -eq 1 -and $r.Reason -eq 'transaction' -and $r.RolledBack) ('Failure not classified as a transaction rollback: '+$r.Message)
        EqualSnapshot $before (Snapshot $f.root)
        Assert (!(Test-Path (Join-Path $f.root '.in-line-install-transaction'))) 'Rollback barrier not cleared'
        Pass ($operation+' failure rollback after file '+$point)
    }
}
$f=Fixture 'fresh-failure' $false; $before=Snapshot $f.root
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',2); Assert $r.RolledBack $r.Message
EqualSnapshot $before (Snapshot $f.root); Pass 'failed fresh install leaves no partial programs'

$f=Fixture 'different-file-sizes'; [IO.File]::WriteAllBytes((Join-Path $f.root 'in-line.exe'),(New-Object byte[] 2097152)); [IO.File]::WriteAllBytes((Join-Path $f.payload 'in-line-mcp.exe'),(New-Object byte[] 2097152))
$before=Snapshot $f.root; $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',3)
Assert $r.RolledBack $r.Message; EqualSnapshot $before (Snapshot $f.root); Pass 'different old/new file sizes restore as a complete group'

$f=Fixture 'held-file'; $before=Snapshot $f.root
$held=[IO.File]::Open((Join-Path $f.root 'in-line-cli.exe'),[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
try {
    foreach ($attempt in 1..3) {
        $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1)
        Assert ($r.Code -eq 1 -and $r.Reason -eq 'file_busy' -and !$r.RolledBack) "Attempt $attempt did not report a pre-write sharing conflict"
        EqualSnapshot $before (Snapshot $f.root)
        foreach ($state in @('.in-line-install.lock','.in-line-install-preparation','.in-line-install-transaction')) {
            Assert (!(Test-Path (Join-Path $f.root $state))) "Attempt $attempt left $state"
        }
    }
} finally { $held.Dispose() }
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1)
Assert ($r.Code -eq 0) $r.Message
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'finalize',-1)
Assert ($r.Code -eq 0) $r.Message
foreach ($name in $names) {
    Assert ((Get-FileHash (Join-Path $f.root $name)).Hash -eq (Get-FileHash (Join-Path $f.payload $name)).Hash) "Retry installed an incomplete group: $name"
}
$after=Snapshot $f.root
foreach ($name in $before.Keys) {
    if ($name -notin $names) { Assert ($after[$name] -eq $before[$name]) "Retry changed protected file: $name" }
}
Pass 'repeated sharing conflicts leave no write or preparation, release allows one verified installation'

$f=Fixture 'denied-access'; $before=Snapshot $f.root; $denied=Join-Path $f.root 'in-line-mcp.exe'
$acl=Get-Acl -LiteralPath $denied; $saved=$acl.Sddl
$rule=[Security.AccessControl.FileSystemAccessRule]::new([Security.Principal.WindowsIdentity]::GetCurrent().User,[Security.AccessControl.FileSystemRights]'Write,Delete',[Security.AccessControl.AccessControlType]::Deny)
$acl.AddAccessRule($rule); Set-Acl -LiteralPath $denied -AclObject $acl
try { $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1); Assert ($r.Code -eq 1 -and $r.Reason -eq 'permission' -and !$r.RolledBack) 'Ignored or misclassified pre-write access denial'; EqualSnapshot $before (Snapshot $f.root) } finally { $restore=Get-Acl -LiteralPath $denied; $restore.SetSecurityDescriptorSddlForm($saved); Set-Acl -LiteralPath $denied -AclObject $restore }
Pass 'access denial stops without fallback or data change'

$f=Fixture 'serialized-installers'; $before=Snapshot $f.root
$lockPath=Join-Path $f.root '.in-line-install.lock'
$lock=[IO.File]::Open($lockPath,[IO.FileMode]::CreateNew,[IO.FileAccess]::ReadWrite,[IO.FileShare]::None)
try { $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1); Assert ($r.Code -ne 0) 'Concurrent installer accepted' } finally { $lock.Dispose(); [IO.File]::Delete($lockPath) }
EqualSnapshot $before (Snapshot $f.root); Pass 'concurrent installer rejected without deleting another lock'

$f=Fixture 'incomplete-payload'; $before=Snapshot $f.root
[IO.File]::Delete((Join-Path $f.payload 'in-line-mcp.exe'))
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1); Assert ($r.Code -ne 0) 'Incomplete payload accepted'
EqualSnapshot $before (Snapshot $f.root); Pass 'missing payload member fails before target mutation'

$f=Fixture 'missing-finalize-journal'; $before=Snapshot $f.root
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'finalize',-1); Assert ($r.Code -ne 0) 'Claimed completion without journal'
EqualSnapshot $before (Snapshot $f.root); Pass 'missing completion journal cannot report success'

$f=Fixture 'unknown-lock'; $lockPath=Join-Path $f.root '.in-line-install.lock'; [IO.File]::WriteAllText($lockPath,'retain unknown lock')
$before=Snapshot $f.root; $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1)
Assert ($r.Code -ne 0) 'Accepted unknown lock'; EqualSnapshot $before (Snapshot $f.root); Pass 'unknown lock contents retained'

$f=Fixture 'post-install-rollback'; $before=Snapshot $f.root
$rollbackFile=Join-Path $f.root 'in-line-mcp.exe'; $beforeAcl=(Get-Acl -LiteralPath $rollbackFile).Sddl; $beforeTime=[IO.File]::GetLastWriteTimeUtc($rollbackFile).Ticks
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1); Assert ($r.Code -eq 0) $r.Message
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'rollback',-1); Assert ($r.Code -eq 0) $r.Message
EqualSnapshot $before (Snapshot $f.root)
Assert ((Get-Acl -LiteralPath $rollbackFile).Sddl -eq $beforeAcl -and [IO.File]::GetLastWriteTimeUtc($rollbackFile).Ticks -eq $beforeTime) 'Rollback changed ACL or write timestamp'
Pass 'metadata-phase rollback restores previous complete group, ACL and timestamp'

$f=Fixture 'uninstall-success'; $before=Snapshot $f.root
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'uninstall',-1); Assert ($r.Code -eq 0) $r.Message
foreach ($name in $names) { Assert (!(Test-Path (Join-Path $f.root $name))) 'Partial uninstall' }
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'finalize',-1); Assert ($r.Code -eq 0) $r.Message
foreach ($name in @('inline.db','authorization.dpapi','preferences.json','config.toml')) { Assert ((Snapshot $f.root)[$name] -eq $before[$name]) 'Uninstall changed protected data' }
Pass 'uninstall removes complete program group and retains historical data'

$f=Fixture 'uninstall-metadata-rollback'; $privateFile=Join-Path $f.root 'in-line-mcp.exe'
$privateAcl=Get-Acl -LiteralPath $privateFile; $privateAcl.SetAccessRuleProtection($true,$false)
$privateAcl.AddAccessRule([Security.AccessControl.FileSystemAccessRule]::new([Security.Principal.WindowsIdentity]::GetCurrent().User,[Security.AccessControl.FileSystemRights]::FullControl,[Security.AccessControl.AccessControlType]::Allow))
Set-Acl -LiteralPath $privateFile -AclObject $privateAcl
$before=Snapshot $f.root; $beforeAcl=(Get-Acl -LiteralPath $privateFile).Sddl; $beforeTime=[IO.File]::GetLastWriteTimeUtc($privateFile).Ticks
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'uninstall',-1); Assert ($r.Code -eq 0) $r.Message
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'rollback',-1); Assert ($r.Code -eq 0) $r.Message
EqualSnapshot $before (Snapshot $f.root); Assert ((Get-Acl -LiteralPath $privateFile).Sddl -eq $beforeAcl -and [IO.File]::GetLastWriteTimeUtc($privateFile).Ticks -eq $beforeTime) 'Recreated uninstall file lost ACL or timestamp'
Pass 'uninstall metadata failure recreates complete group with original protected ACL and time'

$f=Fixture 'concurrent-change'; $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1); Assert ($r.Code -eq 0) $r.Message
[IO.File]::WriteAllText((Join-Path $f.root 'in-line-cli.exe'),'external edit')
$before=Snapshot $f.root; $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'rollback',-1)
Assert ($r.Code -ne 0) 'Overwrote concurrent edit'; EqualSnapshot $before (Snapshot $f.root)
Assert (Test-Path (Join-Path $f.root '.in-line-install-transaction')) 'Lost recovery barrier'; Pass 'concurrent edit refuses rollback and keeps backups/barrier'
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'finalize',-1); Assert ($r.Code -ne 0) 'Finalized mixed group'; Pass 'finalize refuses changed group'

$f=Fixture 'unknown-transaction'; $before=Snapshot $f.root; $pending=Join-Path $f.root '.in-line-install-transaction'
New-Item -ItemType Directory -Path $pending | Out-Null; [IO.File]::WriteAllText((Join-Path $pending 'unknown.txt'),'retain')
$r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1); Assert ($r.Code -ne 0) 'Overwrote pending recovery'
EqualSnapshot $before (Snapshot $f.root); Assert ([IO.File]::ReadAllText((Join-Path $pending 'unknown.txt')) -eq 'retain') 'Deleted old recovery'
Pass 'unknown pending transaction stops without cleanup'

$f=Fixture 'hard-link'; $link=Join-Path $testRoot 'other-hard-link.exe'
New-Item -ItemType HardLink -Path $link -Target (Join-Path $f.root 'in-line-mcp.exe') | Out-Null
$before=Snapshot $f.root; $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1)
Assert ($r.Code -ne 0) 'Accepted hard-linked target'; EqualSnapshot $before (Snapshot $f.root); Pass 'hard link cannot alter another directory'

$f=Fixture 'junction'; $junction=Join-Path $testRoot 'linked-install'
New-Item -ItemType Junction -Path $junction -Target $f.root | Out-Null
$before=Snapshot $f.root; $r=[InLine.Installer.Guard]::Run($junction,$f.payload,'install',-1)
Assert ($r.Code -ne 0) 'Accepted redirected directory'; EqualSnapshot $before (Snapshot $f.root); Pass 'junction target rejected'

# Real, harmless fixture executables: controlled only by their private exit file.
$fixtureSource='using System; using System.IO; using System.Threading; class Fixture { static void Main(string[] args) { File.WriteAllText(args[0]+".ready","ready"); while (!File.Exists(args[0])) Thread.Sleep(20); } }'
function Wait-Fixture($Process,[string]$Signal) {
    $until=[DateTime]::UtcNow.AddSeconds(8)
    while (!(Test-Path -LiteralPath ($Signal+'.ready')) -and !$Process.HasExited -and [DateTime]::UtcNow -lt $until) {
        Start-Sleep -Milliseconds 40
    }
    Assert ((Test-Path -LiteralPath ($Signal+'.ready')) -and !$Process.HasExited) 'Fixture process did not become ready'
}
$fixtureExe=Join-Path $testRoot 'fixture.exe'
Add-Type -TypeDefinition $fixtureSource -OutputAssembly $fixtureExe -OutputType ConsoleApplication
$f=Fixture 'live-target'; $other=Fixture 'other-install'
Copy-Item -LiteralPath $fixtureExe -Destination (Join-Path $f.root 'in-line-mcp.exe') -Force
Copy-Item -LiteralPath $fixtureExe -Destination (Join-Path $other.root 'in-line-mcp.exe') -Force
$targetSignal=Join-Path $testRoot 'target.exit'; $otherSignal=Join-Path $testRoot 'other.exit'
$target=Start-Process -FilePath (Join-Path $f.root 'in-line-mcp.exe') -ArgumentList ('"'+$targetSignal+'"') -WindowStyle Hidden -PassThru
$nonTarget=Start-Process -FilePath (Join-Path $other.root 'in-line-mcp.exe') -ArgumentList ('"'+$otherSignal+'"') -WindowStyle Hidden -PassThru
try {
    Wait-Fixture $target $targetSignal
    Wait-Fixture $nonTarget $otherSignal
    $targetStart=$target.StartTime.Ticks; $otherStart=$nonTarget.StartTime.Ticks; $before=Snapshot $f.root; $otherBefore=Snapshot $other.root
    $identified=[InLine.Installer.Guard]::Inspect($f.root)
    Assert (@($identified | Where-Object { $_.Pid -eq $target.Id -and $_.IdentityConfirmed }).Count -eq 1) 'Target holder identity not confirmed'
    Assert (@($identified | Where-Object { $_.Pid -eq $nonTarget.Id }).Count -eq 0) 'Other directory misidentified'
    $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1); Assert ($r.Code -ne 0) 'Ignored mapped executable'
    EqualSnapshot $before (Snapshot $f.root); EqualSnapshot $otherBefore (Snapshot $other.root)
    Assert (!$target.HasExited -and !$nonTarget.HasExited) 'Guard stopped a process'
    Assert ($target.StartTime.Ticks -eq $targetStart -and $nonTarget.StartTime.Ticks -eq $otherStart) 'Process replaced'
    Pass 'running target blocks; same-name other directory and both process identities unchanged'
    $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'uninstall',-1); Assert ($r.Code -ne 0) 'Uninstall ignored mapped executable'
    EqualSnapshot $before (Snapshot $f.root); EqualSnapshot $otherBefore (Snapshot $other.root)
    Assert (!$target.HasExited -and !$nonTarget.HasExited) 'Uninstall stopped a process'
    Pass 'uninstall also stops before removing files while a target is running'
    $silentMaintenance=[InLine.Installer.MetadataOptions]::new()
    $silentMaintenance.MaintenanceProtocol=$true
    $silentMaintenance.InteractiveMaintenance=$false
    $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1,$silentMaintenance)
    Assert ($r.Code -ne 0 -and $r.Reason -eq 'interaction_required') 'Silent installation did not require interactive consent'
    Assert (!$target.HasExited -and !$nonTarget.HasExited) 'Silent guard disturbed a process'
    Assert (!(Test-Path -LiteralPath (Join-Path $f.root '.in-line-install-preparation'))) 'Silent guard issued an approval marker'
    Assert (!(Test-Path -LiteralPath (Join-Path $f.root '.in-line-install.lock'))) 'Refusal retained the ordinary installer lock'
    EqualSnapshot $before (Snapshot $f.root); EqualSnapshot $otherBefore (Snapshot $other.root)
    Pass 'silent installer with a verified live holder requires consent and changes no files'
    [IO.File]::WriteAllText($targetSignal,'exit'); Assert ($target.WaitForExit(5000)) 'Fixture did not exit'
    $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'install',-1); Assert ($r.Code -eq 0) $r.Message
    Assert (!$nonTarget.HasExited) 'Exited PID was used to affect unrelated process'
    EqualSnapshot $otherBefore (Snapshot $other.root); Pass 'target exits after identification; retry succeeds without stale-PID action'
    $r=[InLine.Installer.Guard]::Run($f.root,$f.payload,'finalize',-1); Assert ($r.Code -eq 0) $r.Message
} finally {
    [IO.File]::WriteAllText($targetSignal,'exit'); [IO.File]::WriteAllText($otherSignal,'exit')
    Assert ($target.WaitForExit(5000) -and $nonTarget.WaitForExit(5000)) 'Fixture cleanup failed'
    $target.Dispose(); $nonTarget.Dispose()
}

# Test-only instrumentation launches a second process directly between the actual
# Restart Manager sizing/read calls. Neither the installed code nor the trust checks are stubbed.
$probe=Join-Path $testRoot 'growing-holder-list'
New-Item -ItemType Directory -Path $probe | Out-Null
$guardPath=Join-Path $repository 'src-tauri/windows/InstallGuard.cs'
$metadataPath=Join-Path $repository 'src-tauri/windows/InstallMetadata.cs'
$probeSource=[IO.File]::ReadAllText($guardPath).Replace('namespace InLine.Installer {','namespace InLine.InstallerEnumerationTest {')
$actualQuery='error=RmGetList(session,out needed,ref count,list,ref reason);'
Assert ([regex]::Matches($probeSource,[regex]::Escape($actualQuery)).Count -eq 1) 'Restart Manager query instrumentation marker changed'
$probeSource=$probeSource.Replace('public static class Guard {','public static class Guard { public static Action BeforeFilledHolderQuery;')
$probeSource=$probeSource.Replace($actualQuery,'if(capacity>0 && BeforeFilledHolderQuery!=null) BeforeFilledHolderQuery(); '+$actualQuery)
$probeGuard=Join-Path $probe 'InstallGuard.cs'
$probeMetadata=Join-Path $probe 'InstallMetadata.cs'
[IO.File]::WriteAllText($probeGuard,$probeSource)
[IO.File]::WriteAllText($probeMetadata,[IO.File]::ReadAllText($metadataPath).Replace('namespace InLine.Installer {','namespace InLine.InstallerEnumerationTest {'))
Add-Type -Path $probeGuard,$probeMetadata -ReferencedAssemblies 'System.dll','System.Core.dll','System.Xml.dll'
$image=Join-Path $probe 'in-line-mcp.exe'
Copy-Item -LiteralPath $fixtureExe -Destination $image
$firstSignal=Join-Path $probe 'first.exit'
$secondSignal=Join-Path $probe 'second.exit'
$first=Start-Process -FilePath $image -ArgumentList ('"'+$firstSignal+'"') -WindowStyle Hidden -PassThru
$script:addedHolder=$null
try {
    Wait-Fixture $first $firstSignal
    [InLine.InstallerEnumerationTest.Guard]::BeforeFilledHolderQuery=[Action]{
        [InLine.InstallerEnumerationTest.Guard]::BeforeFilledHolderQuery=$null
        $script:addedHolder=Start-Process -FilePath $image -ArgumentList ('"'+$secondSignal+'"') -WindowStyle Hidden -PassThru
        Wait-Fixture $script:addedHolder $secondSignal
    }
    $found=@([InLine.InstallerEnumerationTest.Guard]::Inspect($probe))
    Assert ($null -ne $script:addedHolder -and $found.Count -eq 2 -and
        @($found | Where-Object { $_.IdentityConfirmed -and $_.Pid -in @($first.Id,$script:addedHolder.Id) }).Count -eq 2) 'Restart Manager did not re-read and verify both exact holders after the buffer grew'
    Pass 'real Windows holder-list growth rechecks both exact process identities'
} finally {
    [InLine.InstallerEnumerationTest.Guard]::BeforeFilledHolderQuery=$null
    [IO.File]::WriteAllText($firstSignal,'exit'); [IO.File]::WriteAllText($secondSignal,'exit')
    Assert ($first.WaitForExit(8000)) 'First enumeration fixture did not close normally'
    $first.Dispose()
    if ($script:addedHolder) {
        Assert ($script:addedHolder.WaitForExit(8000)) 'Second enumeration fixture did not close normally'
        $script:addedHolder.Dispose()
    }
}

$oldTemp=$env:TEMP
$oldTmp=$env:TMP
try {
    $env:TEMP=$testRoot; $env:TMP=$testRoot
    $diagName=[InLine.Installer.Guard]::SaveDiagnostic('{"reason":"holder_unverified"}')
    $diag=Join-Path $testRoot $diagName
    $acl=Get-Acl -LiteralPath $diag
    Assert ($acl.AreAccessRulesProtected -and @($acl.Access).Count -eq 1) 'Installer diagnostics inherited another access grant'
    Assert ((Get-Content -LiteralPath $diag -Raw | ConvertFrom-Json).reason -eq 'holder_unverified') 'Diagnostic denied correct readback'
    Pass 'raw installer diagnostics are written with a protected current-user ACL'
} finally { $env:TEMP=$oldTemp; $env:TMP=$oldTmp }
$report=@{passed=$true;cases=$results.Count;checks=@($results);root=$testRoot;formalEnvironmentTouched=$false;processTerminationUsed=$false;differentUserProcessTerminationTested=$false;differentUserProtection='No process-termination API exists; actual second-user session remains untested';nativeInstallerExecuted=$false}
$report | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath (Join-Path $testRoot 'results.json') -Encoding UTF8
Write-Output ('PASS: ' + $results.Count + ' isolated installer guard cases; no process termination or native installation.')
