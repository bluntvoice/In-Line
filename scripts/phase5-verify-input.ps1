$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$branch = 'diagnostics/v050-f5-r1-phase5-protocol-20261211'
$candidate = 'c88aeecd9d198f409de7a8ca4f77568e847aab62'
$tree = 'b5f1205d2bf053ee6b095143839493702f82d19b'
$base = 'a9d477ca8996c7c5dab9e16f2104b9822fe5d871'
$repo = 'bluntvoice/In-Line'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -cne $repo -or
    $env:GITHUB_REF -cne "refs/heads/$branch" -or $env:PRODUCT_REF -cne $candidate -or $env:BUILD_RUN -ne '48687846588') {
    throw 'Unauthorized Stage 5 native location or input.'
}
$driver = git rev-parse HEAD
if ($driver -cne $env:GITHUB_SHA -or (git rev-parse "origin/$branch") -cne $driver -or
    (git rev-parse "$candidate^{tree}") -cne $tree) {
    throw 'Stage 5 driver or product tree mismatch.'
}
git merge-base --is-ancestor $base $candidate
git merge-base --is-ancestor $candidate $driver
$allowed = @('.github/workflows/native-nsis-acceptance.yml','scripts/phase5-verify-input.ps1',
    'scripts/phase5-native-text.ps1','scripts/phase5-text-snapshot.mjs','scripts/phase5-ime-language.ps1')
$changed = @(git diff --name-only $candidate $driver)
if ($changed.Count -ne $allowed.Count -or @($changed | Where-Object { $_ -cnotin $allowed }).Count) {
    throw 'Only the isolated Stage 5 driver may differ from the candidate.'
}
$output = Join-Path $env:GITHUB_WORKSPACE 'phase5-evidence'
$package = Join-Path $env:RUNNER_TEMP 'phase5-verified'
[void][IO.Directory]::CreateDirectory($output)
$run = gh api "repos/$repo/actions/runs/$env:BUILD_RUN" | ConvertFrom-Json
if ($run.path -ne '.github/workflows/dev-build.yml' -or $run.event -ne 'workflow_dispatch' -or
    $run.status -cne 'completed' -or $run.head_repository.full_name -cne $repo -or $run.conclusion -cne 'success' -or $run.head_sha -cne $candidate -or $run.head_branch -cne 'diagnostics/v050-f5-r1-phase5-20261210') {
    throw 'Stage 5 development workflow provenance mismatch.'
}
$artifact = @((gh api "repos/$repo/actions/runs/$env:BUILD_RUN/artifacts" | ConvertFrom-Json).artifacts |
    Where-Object { $_.name -ceq "In-Line-dev-windows-x64-$candidate" -and !$_.expired })
if ($artifact.Count -ne 1 -or $artifact[0].digest -cnotmatch '^sha256:[a-f0-9]{64}$') {
    throw 'Expected one digest-addressable Stage 5 artifact.'
}
$archive="$package.zip"
$headers=@{Authorization="Bearer $env:GH_TOKEN";Accept='application/vnd.github+json'}
Invoke-WebRequest -Uri "https://api.github.com/repos/$repo/actions/artifacts/$($artifact[0].id)/zip" -Headers $headers -OutFile $archive
if ((Get-FileHash -LiteralPath $archive).Hash -ne $artifact[0].digest.Substring(7)) { throw 'Stage 5 archive digest mismatch.' }
Expand-Archive -LiteralPath $archive -DestinationPath $package
$setup = @(Get-ChildItem -LiteralPath $package -Recurse -File -Filter '*-setup.exe')
if ($setup.Count -ne 1) { throw 'Expected one Stage 5 installer.' }
$packageProof = Get-ChildItem -LiteralPath $package -Recurse -File -Filter 'installer-verification.json'
$verification = Get-Content -LiteralPath $packageProof.FullName -Raw | ConvertFrom-Json
$payloadProof = Get-ChildItem -LiteralPath $package -Recurse -File -Filter 'installer-payload.json'
$payload = Get-Content -LiteralPath $payloadProof.FullName -Raw | ConvertFrom-Json
$digest = (Get-FileHash -LiteralPath $setup[0].FullName).Hash
if ($verification.Sha256 -ne $digest -or $verification.ExpectedCommit -cne $candidate -or
    !$verification.PayloadMatched -or $payload.build.exactCommit -cne $candidate -or
    $payload.build.sourceDirty -or $payload.build.databaseSchemaVersion -ne 16 -or
    $payload.build.mcpVersion -ne 1 -or $payload.records.Count -ne 3) {
    throw 'Actual Stage 5 payload or installer does not match.'
}
@{candidate=$candidate;tree=$tree;driver=$driver;run=[long]$env:BUILD_RUN;artifact=$artifact[0].id;archive=$artifact[0].digest;digest=$digest;
    installer=$setup[0].FullName;payload=$payload;runner=$env:RUNNER_ENVIRONMENT} |
    ConvertTo-Json -Depth 20 | Set-Content -LiteralPath "$output/provenance.json" -Encoding utf8
