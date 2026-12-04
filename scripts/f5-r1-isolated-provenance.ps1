[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$ProductCommit,
    [Parameter(Mandatory)][string]$ProductTree,
    [Parameter(Mandatory)][string]$InstallerSha256,
    [Parameter(Mandatory)][string]$BuildRun,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = 'Stop'
$repository = 'bluntvoice/In-Line'
$branch = 'diagnostics/v050-f5-r1-phase1-20261204'
$base = '2e315d015b75309071ec0add872d3c8eb585286a'
$baseTree = '5110026581863c7cec3745a5139c634343cb5b1e'
$initialCandidate = '8b3fce4ab4a0ba1d0270f8d25656572500c3f3a8'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -cne $repository -or
    $env:GITHUB_REF -cne "refs/heads/$branch" -or $env:GITHUB_EVENT_NAME -ne 'workflow_dispatch') {
    throw 'The isolated acceptance is restricted to its authorized GitHub-hosted Windows branch.'
}
if ($ProductCommit -cnotmatch '^[a-f0-9]{40}$' -or $ProductTree -cnotmatch '^[a-f0-9]{40}$' -or
    $InstallerSha256 -notmatch '^[a-f0-9]{64}$' -or $BuildRun -cnotmatch '^[0-9]+$') {
    throw 'A full candidate commit, tree, installer digest and build run are required.'
}
$driver = git rev-parse HEAD
if ($env:GITHUB_SHA -cne $driver -or
    (git rev-parse "$ProductCommit^{tree}") -cne $ProductTree -or (git rev-parse "$base^{tree}") -cne $baseTree -or
    (git rev-parse "$initialCandidate^") -cne $base -or (git status --porcelain)) {
    throw 'The checked-out candidate, driver or base identity differs from the requested source.'
}
git merge-base --is-ancestor $initialCandidate $ProductCommit
if ($LASTEXITCODE) { throw 'The candidate does not descend from the frozen stage 1 change.' }
$ref = gh api "repos/$repository/git/ref/heads/$branch" --jq '.object.sha'
if ($LASTEXITCODE -or $ref -cne $driver) { throw 'The authorized branch no longer points to this driver.' }
$driverChanges = @()
if ($driver -cne $ProductCommit) {
    if ($ProductCommit -cne '50260773141406afe5506ab856acc1fea8875168' -or
        $ProductTree -cne '0359ae2c15175115421347a4059cdaa68557d1c3') {
        throw 'Only the frozen stage 1 repair can be verified with a later driver.'
    }
    git merge-base --is-ancestor $ProductCommit $driver
    if ($LASTEXITCODE) { throw 'The driver must descend from the built candidate.' }
    $driverChanges = @(git diff --name-only --no-renames $ProductCommit $driver)
    if ($LASTEXITCODE -or @($driverChanges | Where-Object { $_ -cnotin @(
        '.github/workflows/native-nsis-acceptance.yml','scripts/test-f5-native-nsis.ps1',
        'scripts/f5-r1-isolated-provenance.ps1','scripts/f5-r1-gui-write.mjs','scripts/f5-r1-webview-probe.mjs') }).Count -ne 0) {
        throw 'The driver includes changes beyond the isolated verification scripts.'
    }
}
$run = gh api "repos/$repository/actions/runs/$BuildRun" | ConvertFrom-Json
if ($LASTEXITCODE -or $run.repository.full_name -cne $repository -or $run.head_repository.full_name -cne $repository -or
    $run.path -cne '.github/workflows/dev-build.yml' -or $run.event -ne 'workflow_dispatch' -or
    $run.head_branch -cne $branch -or $run.head_sha -cne $ProductCommit -or $run.conclusion -ne 'success') {
    throw 'The candidate must come from the successful developer build of the exact isolation commit.'
}
$artifacts = gh api "repos/$repository/actions/runs/$BuildRun/artifacts" | ConvertFrom-Json
$artifact = @($artifacts.artifacts | Where-Object name -ceq "In-Line-dev-windows-x64-$ProductCommit")
if ($LASTEXITCODE -or $artifact.Count -ne 1 -or $artifact[0].expired -or $artifact[0].digest -cnotmatch '^sha256:[a-f0-9]{64}$') {
    throw 'The unique candidate artifact and its digest are required.'
}
$archive = Join-Path $env:RUNNER_TEMP 'candidate.zip'
$headers = @{Authorization = "Bearer $env:GH_TOKEN";Accept = 'application/vnd.github+json'}
Invoke-WebRequest -Headers $headers -Uri "https://api.github.com/repos/$repository/actions/artifacts/$($artifact[0].id)/zip" -OutFile $archive -TimeoutSec 90
$archiveHash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
if ("sha256:$archiveHash" -ine $artifact[0].digest) { throw 'Downloaded artifact archive failed SHA-256 verification.' }
Expand-Archive -LiteralPath $archive -DestinationPath $Destination
$installers = @(Get-ChildItem -LiteralPath $Destination -Recurse -File -Filter '*-setup.exe')
$manifestFiles = @(Get-ChildItem -LiteralPath $Destination -Recurse -File -Filter 'installer-payload.json')
if ($installers.Count -ne 1 -or $manifestFiles.Count -ne 1 -or
    (Get-FileHash -LiteralPath $installers[0].FullName -Algorithm SHA256).Hash -ine $InstallerSha256) {
    throw 'The actual NSIS candidate differs from the frozen installer.'
}
$manifest = Get-Content -Raw -Encoding UTF8 -LiteralPath $manifestFiles[0].FullName | ConvertFrom-Json
if (!$manifest.nsisPayloadMatched -or $manifest.records.Count -ne 3 -or $manifest.build.exactCommit -cne $ProductCommit) {
    throw 'Build-side actual payload verification is missing.'
}
$payload = Join-Path $env:RUNNER_TEMP 'isolated-payload'
New-Item -ItemType Directory -Path $payload | Out-Null
$entries = @('in-line.exe','in-line-mcp.exe','in-line-cli.exe') | ForEach-Object { '$PLUGINSDIR\inline-payload\' + $_ }
& 7z.exe e -y "-o$payload" -- $installers[0].FullName @entries | Out-Null
if ($LASTEXITCODE) { throw 'The NSIS payload cannot be independently extracted.' }
$actualPath = Join-Path $env:RUNNER_TEMP 'isolated-binary-identity.json'
node (Join-Path $PSScriptRoot 'verify-cli-package.mjs') $payload --expected-commit $ProductCommit --target x86_64-pc-windows-msvc --output $actualPath
if ($LASTEXITCODE) { throw 'The actual NSIS programs failed offline identity verification.' }
$actual = Get-Content -Raw -Encoding UTF8 -LiteralPath $actualPath | ConvertFrom-Json
foreach ($record in $actual.records) {
    $built = @($manifest.records | Where-Object name -ceq $record.name)
    if ($built.Count -ne 1 -or $built[0].sha256 -cne $record.sha256) { throw "Payload digest mismatch: $($record.name)" }
}
New-Item -ItemType Directory -Path release/f5-native -Force | Out-Null
[pscustomobject]@{
    branch=$branch; base=$base; baseTree=$baseTree; candidate=$ProductCommit; tree=$ProductTree;
    driver=$driver; driverOnlyChangedPaths=$driverChanges; buildBranch=$run.head_branch; buildRun=$BuildRun; artifact=$artifact[0].id;
    artifactSha256=$archiveHash; installerSha256=$InstallerSha256; programs=$actual.records
} | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath release/f5-native/provenance.json -Encoding utf8

# The previous development candidate is a historical witness, not a candidate for this run.
$witness = Join-Path $env:RUNNER_TEMP 'original-f5'
gh run download 47069647540 --repo $repository --name 'In-Line-dev-windows-x64-1fce0801086753ba01a8c2fed2da79c42a0d9f45' --dir $witness
if ($LASTEXITCODE) { throw 'Original F5 installation witness unavailable.' }
$original = @(Get-ChildItem -LiteralPath $witness -Recurse -File -Filter '*-setup.exe')
if ($original.Count -ne 1 -or (Get-FileHash -LiteralPath $original[0].FullName).Hash -ne 'A56152690FB2309A74BCD57580B606041BF296EAB9B90DDFF8EB201E3C44B1E4') {
    throw 'Original F5 installation witness digest mismatch.'
}
Copy-Item -LiteralPath $original[0].FullName -Destination (Join-Path $Destination 'baseline-f5.exe')

$originalManifests = @(Get-ChildItem -LiteralPath $witness -Recurse -File -Filter 'installer-payload.json')
if ($originalManifests.Count -ne 1) { throw 'Original F5 payload manifest missing.' }
$f5 = Get-Content -Raw -Encoding utf8 -LiteralPath $originalManifests[0].FullName | ConvertFrom-Json
if (!$f5.nsisPayloadMatched -or $f5.build.exactCommit -cne '1fce0801086753ba01a8c2fed2da79c42a0d9f45' -or $f5.records.Count -ne 3) {
    throw 'Original F5 payload manifest is inconsistent.'
}
Copy-Item -LiteralPath $originalManifests[0].FullName -Destination (Join-Path $Destination 'baseline-f5-payload.json')
