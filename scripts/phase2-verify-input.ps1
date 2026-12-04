$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$branch = 'diagnostics/v050-f5-r1-phase2-20261204'
$candidate = 'b5f22c509a18fb3abaf88c37ae844e5da61dba71'
$tree = 'ca39c5c6f4791eeca421b5567d76571b425b54c6'
$base = 'c7f8168c0e50c4874cf215ffd360cef56cb58f5a'
$repo = 'bluntvoice/In-Line'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -cne $repo -or
    $env:GITHUB_REF -cne "refs/heads/$branch" -or $env:PRODUCT_REF -cne $candidate -or $env:BUILD_RUN -ne '47287201683') {
    throw 'Unauthorized history acceptance location or input.'
}
$driver = git rev-parse HEAD
if ($driver -cne $env:GITHUB_SHA -or (git rev-parse "origin/$branch") -cne $driver -or
    (git rev-parse "$candidate^{tree}") -cne $tree) {
    throw 'History driver or product tree mismatch.'
}
git merge-base --is-ancestor $base $candidate
git merge-base --is-ancestor $candidate $driver
$harnessFiles = @('.github/workflows/native-nsis-acceptance.yml','scripts/phase2-native-history.mjs','scripts/phase2-verify-input.ps1','scripts/phase2-probe-host.ps1','scripts/phase2-native-uia.ps1')
$changed = @(git diff --name-only $candidate $driver)
if ($changed.Count -ne $harnessFiles.Count -or @($changed | Where-Object { $_ -cnotin $harnessFiles }).Count) {
    throw 'Only the isolated acceptance driver may differ from the verified candidate.'
}

$output = Join-Path $env:GITHUB_WORKSPACE 'phase2-evidence'
$package = Join-Path $env:RUNNER_TEMP 'phase2-verified'
[void][IO.Directory]::CreateDirectory($output)
[void][IO.Directory]::CreateDirectory($package)
$run = gh api "repos/$repo/actions/runs/$env:BUILD_RUN" | ConvertFrom-Json
if ($run.path -ne '.github/workflows/dev-build.yml' -or $run.event -ne 'workflow_dispatch' -or
    $run.conclusion -ne 'success' -or $run.head_sha -cne $candidate -or $run.head_branch -cne $branch) {
    throw 'Development workflow provenance mismatch.'
}
$artifact = @((gh api "repos/$repo/actions/runs/$env:BUILD_RUN/artifacts" | ConvertFrom-Json).artifacts |
    Where-Object { $_.name -ceq "In-Line-dev-windows-x64-$candidate" -and !$_.expired })
if ($artifact.Count -ne 1 -or $artifact[0].digest -cnotmatch '^sha256:[a-f0-9]{64}$') {
    throw 'Expected one digest-addressable development artifact.'
}
function Receive-Artifact([long]$Id, [string]$ArchiveDigest, [string]$Destination) {
    $zip = "$Destination.zip"
    $headers = @{Authorization="Bearer $env:GH_TOKEN";Accept='application/vnd.github+json'}
    Invoke-WebRequest -Uri "https://api.github.com/repos/$repo/actions/artifacts/$Id/zip" -Headers $headers -OutFile $zip
    if ((Get-FileHash -LiteralPath $zip).Hash -ne $ArchiveDigest) { throw 'Artifact archive digest mismatch.' }
    Expand-Archive -LiteralPath $zip -DestinationPath $Destination
    $setup = @(Get-ChildItem -LiteralPath $Destination -Recurse -File -Filter '*-setup.exe')
    if ($setup.Count -ne 1) { throw 'Ambiguous NSIS installer.' }
    return $setup[0].FullName
}
$installer = Receive-Artifact $artifact[0].id $artifact[0].digest.Substring(7) "$package/candidate"
$packageProof = Get-ChildItem -LiteralPath "$package/candidate" -Recurse -File -Filter 'installer-verification.json'
$verification = Get-Content -LiteralPath $packageProof.FullName -Raw | ConvertFrom-Json
$payloadProof = Get-ChildItem -LiteralPath "$package/candidate" -Recurse -File -Filter 'installer-payload.json'
$payload = Get-Content -LiteralPath $payloadProof.FullName -Raw | ConvertFrom-Json
$digest = (Get-FileHash -LiteralPath $installer).Hash
if ($verification.Sha256 -ne $digest -or $verification.ExpectedCommit -cne $candidate -or
    !$verification.PayloadMatched -or $payload.build.exactCommit -cne $candidate -or
    $payload.build.sourceDirty -or $payload.build.databaseSchemaVersion -ne 16 -or
    $payload.build.mcpVersion -ne 1 -or $payload.records.Count -ne 3) {
    throw 'Actual candidate installer or payload provenance mismatch.'
}

$history = switch ($env:HISTORY) {
    'v8' { @{sha='1baac96252af2665274f2a955b3adacfa80519fd';hash='F8E0BF5D1EC4EF1C4759579713AA8CA49BE05624ACD74C50AF49A62B30842F68'} }
    'v15' { @{run=46341576057;id=15343275997;sha='42271c6f89cb00f6e5d043d2ba7ad5d3105bd2cc';archive='7B5FA98801991B5A6CDD29FF176DDF4820075AEC7D35CA0E001A1DC71912277C';hash='A1F2D73E00EA655C5798C22D03D6BFA7DA0143241958EB129BCB82BBA6B7FB01'} }
    'v16' { @{run=46592054370;id=15460368440;sha='786395b5352a2f76473198706583887a59bd3d7c';archive='B6BFF9FE44CD92E7BBF35E7BCD3909FA0168E5D6105B042A0CACF77774471A11';hash='87EABD74F0FCFA3D8B636F3D0C73D7B240C57927043D35CC299F6F614AC95961'} }
    'fresh' { $null }
    default { throw 'Unrecognized history scenario.' }
}
if ($history) {
    if ($env:HISTORY -eq 'v8') {
        $history.path = Join-Path $package 'original-v8.exe'
        Invoke-WebRequest 'https://github.com/bluntvoice/In-Line/releases/download/v0.4.0/In.Line_0.4.0_x64-setup.exe' -OutFile $history.path
    } else {
        $original = gh api "repos/$repo/actions/artifacts/$($history.id)" | ConvertFrom-Json
        if ($original.workflow_run.id -ne $history.run -or $original.digest -ne "sha256:$($history.archive)") {
            throw 'Historical artifact source mismatch.'
        }
        $history.path = Receive-Artifact $history.id $history.archive "$package/original"
    }
    if ((Get-FileHash -LiteralPath $history.path).Hash -ne $history.hash) { throw 'Original installer digest mismatch.' }
}
@{candidate=$candidate;tree=$tree;driver=$driver;run=[long]$env:BUILD_RUN;artifact=$artifact[0].id;archive=$artifact[0].digest;digest=$digest;
    installer=$installer;payload=$payload;history=$history;scenario=$env:HISTORY;runner=$env:RUNNER_ENVIRONMENT} |
    ConvertTo-Json -Depth 20 | Set-Content -LiteralPath "$output/provenance.json" -Encoding utf8
