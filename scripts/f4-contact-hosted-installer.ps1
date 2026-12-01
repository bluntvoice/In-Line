[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$BuildRun,
    [Parameter(Mandatory)][string]$Commit,
    [Parameter(Mandatory)][string]$BuildBranch,
    [Parameter(Mandatory)][string]$OutputDirectory
)
$ErrorActionPreference='Stop'
if($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -ne 'bluntvoice/In-Line' -or $env:GITHUB_REF -ne 'refs/heads/diagnostics/v050-contact-association-r1-native-20261201'){
    throw 'Install validation requires the pinned hosted Windows workflow'
}
if((git rev-parse HEAD) -ne $env:GITHUB_SHA -or (git status --porcelain)){throw 'Harness checkout mismatch'}
if($BuildRun -notmatch '^\d+$' -or $Commit -notmatch '^[a-f0-9]{40}$'){throw 'Expected immutable build identity'}
$admission=& (Join-Path $PSScriptRoot 'f4-hosted-admission.ps1') -Desktop
$admission|Write-Host
if(!($admission -match '^F4_DESKTOP admission=True\b')){throw 'No admitted interactive desktop'}
$lab=Join-Path $env:RUNNER_TEMP ('inline-r2-installed-'+[guid]::NewGuid().ToString('N'))
$install=Join-Path $lab 'installed'
$download=Join-Path $lab 'download'
$output=[IO.Path]::GetFullPath($OutputDirectory)
$artifactName="In-Line-dev-windows-x64-$Commit"
$metadata=$null
$deadline=[datetime]::UtcNow.AddMinutes(16)
do{
    $raw=gh api "repos/$env:GITHUB_REPOSITORY/actions/runs/$BuildRun"
    if($LASTEXITCODE){throw 'Cannot read exact development build'}
    $metadata=$raw | ConvertFrom-Json
    if($metadata.head_sha -ne '25f0d0911172233aff591afb8767238922ebf714' -or $metadata.head_branch -ne $BuildBranch -or $metadata.path -ne '.github/workflows/v050-contact-association-native.yml' -or $metadata.event -ne 'push'){
        throw 'Development build does not match the admitted branch and commit'
    }
    $jobs=gh api "repos/$env:GITHUB_REPOSITORY/actions/runs/$BuildRun/jobs" | ConvertFrom-Json
    if($LASTEXITCODE){throw 'Cannot read package job status'}
    $package=@($jobs.jobs | Where-Object name -eq 'package')
    if($package.Count -eq 1 -and $package[0].status -eq 'completed'){break}
    if($metadata.status -eq 'completed'){break}
    Start-Sleep -Seconds 15
}while([datetime]::UtcNow -lt $deadline)
if($package.Count -ne 1 -or $package[0].conclusion -ne 'success'){throw 'Bounded wait ended without passing development package job'}
[void][IO.Directory]::CreateDirectory($output)
[void][IO.Directory]::CreateDirectory($install)
gh run download $BuildRun --repo $env:GITHUB_REPOSITORY --name $artifactName --dir $download
if($LASTEXITCODE){throw 'Could not retrieve pinned installer artifact'}
$exe=@(Get-ChildItem -LiteralPath $download -Recurse -File -Filter '*-setup.exe')
$verify=@(Get-ChildItem -LiteralPath $download -Recurse -File -Filter 'installer-verification.json')
$payload=@(Get-ChildItem -LiteralPath $download -Recurse -File -Filter 'installer-payload.json')
if($exe.Count -ne 1 -or $verify.Count -ne 1 -or $payload.Count -ne 1){throw 'Unexpected installer evidence set'}
$v=Get-Content -LiteralPath $verify[0].FullName -Raw | ConvertFrom-Json
$p=Get-Content -LiteralPath $payload[0].FullName -Raw | ConvertFrom-Json
$sha=(Get-FileHash -LiteralPath $exe[0].FullName).Hash
if($v.ExpectedCommit -ne $Commit -or !$v.PayloadMatched -or $v.Sha256 -ne $sha -or $p.build.exactCommit -ne $Commit -or $p.build.sourceDirty -or !$p.nsisPayloadMatched -or $p.build.databaseSchemaVersion -ne 16 -or $p.build.mcpVersion -ne 1){
    throw 'Development installer identity, payload or schema mismatch'
}
$evidence=[ordered]@{productCommit=$Commit;harnessCommit=$env:GITHUB_SHA;buildRun=$BuildRun;installerSha256=$sha;installed=$false;uninstalled=$false;payload=@();guiExit=$null;uninstallStubExit=$null;remainingPayload=@();remainingRegistration=$null;remainingProductProcesses=@()}
try{
    $setup=Start-Process -FilePath $exe[0].FullName -ArgumentList "/S /D=$install" -WindowStyle Hidden -PassThru
    if(!$setup.WaitForExit(120000) -or $setup.ExitCode -ne 0){throw 'Isolated NSIS install did not complete successfully'}
    $evidence.installed=$true
    foreach($name in 'in-line','in-line-cli','in-line-mcp'){
        $items=@($p.records|Where-Object name -eq $name)
        $binary=Join-Path $install "$name.exe"
        if($items.Count -ne 1 -or !(Test-Path -LiteralPath $binary -PathType Leaf)){throw "Missing verified installed $name"}
        $hash=(Get-FileHash -LiteralPath $binary).Hash
        if($hash -ne $items[0].sha256){throw "Installed $name differs from the verified payload"}
        $evidence.payload+=@{name=$name;sha256=$hash}
    }
    $env:F4_PRODUCT_COMMIT=$Commit
    Remove-Item Env:GH_TOKEN -ErrorAction SilentlyContinue
    $ps=(Get-Process -Id $PID).Path
    & $ps -NoProfile -STA -File (Join-Path $PSScriptRoot 'f4-contact-uia.ps1') -Exe (Join-Path $install 'in-line.exe') -Output $output
    $evidence.guiExit=$LASTEXITCODE
}finally{
    if($evidence.installed -and $null -ne $evidence.guiExit){
        $uninstaller=Join-Path $install 'uninstall.exe'
        $names='in-line','in-line-cli','in-line-mcp'
        $evidence.remainingProductProcesses=@(Get-Process -Name $names -ErrorAction SilentlyContinue | Select-Object Id,ProcessName)
        if(!$evidence.remainingProductProcesses.Count -and (Test-Path -LiteralPath $uninstaller -PathType Leaf)){
            $privateTemp=Join-Path $lab 'uninstall-temp'
            [void][IO.Directory]::CreateDirectory($privateTemp)
            $un=Start-Process -FilePath $uninstaller -ArgumentList '/S' -Environment @{TEMP=$privateTemp;TMP=$privateTemp} -WindowStyle Hidden -PassThru
            if($un.WaitForExit(120000)){
                $evidence.uninstallStubExit=$un.ExitCode
                # The NSIS stub can finish before its temporary copy removes the installed files.
                $deadline=[datetime]::UtcNow.AddSeconds(45)
                $files=$p.records | ForEach-Object {"$($_.name).exe"}
                $arpKeys=@('HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\In Line','HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\In Line','HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\In Line')
                do {
                    $evidence.remainingPayload=@($files | Where-Object {Test-Path -LiteralPath (Join-Path $install $_)})
                    $evidence.remainingRegistration=@($arpKeys | Where-Object {
                        $entry=Get-ItemProperty -LiteralPath $_ -ErrorAction SilentlyContinue
                        $entry -and $entry.InstallLocation -and ([string]$entry.InstallLocation).TrimEnd('\') -eq $install
                    })
                    if(!$evidence.remainingPayload.Count -and !$evidence.remainingRegistration.Count){break}
                    Start-Sleep -Milliseconds 250
                } while([datetime]::UtcNow -lt $deadline)
                $evidence.uninstalled=$evidence.uninstallStubExit -eq 0 -and !$evidence.remainingPayload.Count -and !$evidence.remainingRegistration.Count
            }
        }
    }
    ConvertTo-Json -InputObject $evidence -Depth 8 | Set-Content -LiteralPath "$output/r2-package-install.json" -Encoding utf8
}
if($evidence.guiExit -ne 0 -or !$evidence.uninstalled){throw 'Native driver or isolated uninstall did not pass'}
