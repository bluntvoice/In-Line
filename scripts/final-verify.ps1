$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$branch = 'diagnostics/v050-f5-r1-phase6-20261214'
$candidate = '73bbc2c3eca0b6dc1b31fa2e06055226a8add361'
$tree = '178a76631bf55994c00cc87999279d7bdd836347'
$base = '3d77abb37cbf75e690d630a731da5707da23e4f0'
$repo = 'bluntvoice/In-Line'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -cne $repo -or
    $env:GITHUB_REF -cne "refs/heads/$branch" -or $env:PRODUCT_REF -cne $candidate -or $env:BUILD_RUN -ne '49197178968') {
    throw 'Unauthorized final native location or input.'
}
$driver = git rev-parse HEAD
if ($driver -cne $env:GITHUB_SHA -or (git rev-parse "origin/$branch") -cne $driver -or
    (git rev-parse "$candidate^{tree}") -cne $tree) {
    throw 'final driver or product tree mismatch.'
}
git merge-base --is-ancestor $base $candidate
git merge-base --is-ancestor $candidate $driver
$allowed = @('.github/workflows/native-nsis-acceptance.yml','scripts/final-verify.ps1','scripts/final-ime.ps1','scripts/final-nsis.ps1','scripts/phase2-native-history.mjs','scripts/phase2-native-uia.ps1','scripts/phase3-activity-fixture.mjs','scripts/phase3-native-activity.ps1','scripts/phase4-native-about.ps1','scripts/phase5-native-text.ps1','scripts/phase5-text-snapshot.mjs','scripts/phase5-ime-language.ps1','scripts/sidebar-native-view.ps1','scripts/sidebar-native-fixture.mjs')
$changed = @(git diff --name-only $candidate $driver)
if ($changed.Count -ne $allowed.Count -or @($changed | Where-Object { $_ -cnotin $allowed }).Count) {
    throw 'Only the isolated final driver may differ from the candidate.'
}
$output = Join-Path $env:GITHUB_WORKSPACE 'final-evidence'
$package = Join-Path $env:RUNNER_TEMP 'final-verified'
[void][IO.Directory]::CreateDirectory($output)
$run = gh api "repos/$repo/actions/runs/$env:BUILD_RUN" | ConvertFrom-Json
if ($run.path -ne '.github/workflows/dev-build.yml' -or $run.event -ne 'workflow_dispatch' -or
    $run.status -cne 'completed' -or $run.head_repository.full_name -cne $repo -or $run.conclusion -cne 'success' -or $run.head_sha -cne $candidate -or $run.head_branch -cne 'codex/v050-f1-f2-f3' -or (git rev-parse origin/codex/v050-f1-f2-f3) -cne $candidate) {
    throw 'final development workflow provenance mismatch.'
}
$artifact = @((gh api "repos/$repo/actions/runs/$env:BUILD_RUN/artifacts" | ConvertFrom-Json).artifacts |
    Where-Object { $_.name -ceq "In-Line-dev-windows-x64-$candidate" -and !$_.expired })
if ($artifact.Count -ne 1 -or $artifact[0].digest -cnotmatch '^sha256:[a-f0-9]{64}$') {
    throw 'Expected one digest-addressable final artifact.'
}
$archive="$package.zip"
$headers=@{Authorization="Bearer $env:GH_TOKEN";Accept='application/vnd.github+json'}
Invoke-WebRequest -Uri "https://api.github.com/repos/$repo/actions/artifacts/$($artifact[0].id)/zip" -Headers $headers -OutFile $archive
if ((Get-FileHash -LiteralPath $archive).Hash -ne $artifact[0].digest.Substring(7)) { throw 'final archive digest mismatch.' }
Expand-Archive -LiteralPath $archive -DestinationPath $package
$setup = @(Get-ChildItem -LiteralPath $package -Recurse -File -Filter '*-setup.exe')
if ($setup.Count -ne 1) { throw 'Expected one final installer.' }
$packageProof = Get-ChildItem -LiteralPath $package -Recurse -File -Filter 'installer-verification.json'
$verification = Get-Content -LiteralPath $packageProof.FullName -Raw | ConvertFrom-Json
$payloadProof = Get-ChildItem -LiteralPath $package -Recurse -File -Filter 'installer-payload.json'
$payload = Get-Content -LiteralPath $payloadProof.FullName -Raw | ConvertFrom-Json
$digest = (Get-FileHash -LiteralPath $setup[0].FullName).Hash
if ($verification.Sha256 -ne $digest -or $verification.ExpectedCommit -cne $candidate -or
    !$verification.PayloadMatched -or $payload.build.exactCommit -cne $candidate -or
    $payload.build.sourceDirty -or $payload.build.databaseSchemaVersion -ne 16 -or
    $payload.build.mcpVersion -ne 1 -or $payload.records.Count -ne 3) {
    throw 'Actual final payload or installer does not match.'
}
if ($digest -cne '53BB434B8B07D9AD9B7DC991E245E5DA903A6803B38D72BFCA6950DF9EE5AA5C' -or $artifact[0].id -ne '16710997526' -or $artifact[0].digest -ne 'sha256:c5027be0426c21a06528a9376e8984bd8bf39572aac8806aac111d38b24fe440'){throw 'Final formal package pin mismatch'}
$scenario=$env:CASE_NAME -replace '^history-', ''
$history=$null
if ($scenario -eq 'v8') {
    $history=@{sha='1baac96252af2665274f2a955b3adacfa80519fd';hash='F8E0BF5D1EC4EF1C4759579713AA8CA49BE05624ACD74C50AF49A62B30842F68';path="$package/baseline-v8.exe"}
    Invoke-WebRequest 'https://github.com/bluntvoice/In-Line/releases/download/v0.4.0/In.Line_0.4.0_x64-setup.exe' -OutFile $history.path
} elseif ($scenario -in @('v15','v16','f5-retry')) {
    $witnesses = '[
  {
    "preservationDriver": "b6525365a7595cbb3985eb593546835c4a664a5a",
    "original": "https://github.com/bluntvoice/In-Line/actions/runs/46341576057/artifacts/15343275997",
    "workflowHead": "42271c6f89cb00f6e5d043d2ba7ad5d3105bd2cc",
    "originalExpires": "2026-12-14T02:51:04Z",
    "producerJob": 141594245257,
    "originalRun": 46341576057,
    "archive": "original-v15.zip",
    "installer": "In Line_0.5.0_x64-setup.exe",
    "workflowConclusion": "success",
    "archiveSha256": "7B5FA98801991B5A6CDD29FF176DDF4820075AEC7D35CA0E001A1DC71912277C",
    "productCommit": "42271c6f89cb00f6e5d043d2ba7ad5d3105bd2cc",
    "version": "v15",
    "workflowPath": ".github/workflows/dev-build.yml",
    "originalArtifact": 15343275997,
    "installerSha256": "A1F2D73E00EA655C5798C22D03D6BFA7DA0143241958EB129BCB82BBA6B7FB01"
  },
  {
    "preservationDriver": "b6525365a7595cbb3985eb593546835c4a664a5a",
    "original": "https://github.com/bluntvoice/In-Line/actions/runs/46592054370/artifacts/15460368440",
    "workflowHead": "25f0d0911172233aff591afb8767238922ebf714",
    "originalExpires": "2026-12-15T06:50:26Z",
    "producerJob": 142452049470,
    "originalRun": 46592054370,
    "archive": "original-F4-v16.zip",
    "installer": "In Line_0.5.0_x64-setup.exe",
    "workflowConclusion": "failure",
    "archiveSha256": "B6BFF9FE44CD92E7BBF35E7BCD3909FA0168E5D6105B042A0CACF77774471A11",
    "productCommit": "786395b5352a2f76473198706583887a59bd3d7c",
    "version": "F4-v16",
    "workflowPath": ".github/workflows/v050-contact-association-native.yml",
    "originalArtifact": 15460368440,
    "installerSha256": "87EABD74F0FCFA3D8B636F3D0C73D7B240C57927043D35CC299F6F614AC95961"
  },
  {
    "preservationDriver": "b6525365a7595cbb3985eb593546835c4a664a5a",
    "original": "https://github.com/bluntvoice/In-Line/actions/runs/47069647540/artifacts/15702350589",
    "workflowHead": "1fce0801086753ba01a8c2fed2da79c42a0d9f45",
    "originalExpires": "2026-12-17T08:59:57Z",
    "producerJob": 144125481439,
    "originalRun": 47069647540,
    "archive": "original-F5.zip",
    "installer": "In Line_0.5.0_x64-setup.exe",
    "workflowConclusion": "success",
    "archiveSha256": "51003216AC8ED77BD154846FF477613B63C00C92FBA35CE36E5F817CAA996F66",
    "productCommit": "1fce0801086753ba01a8c2fed2da79c42a0d9f45",
    "version": "F5",
    "workflowPath": ".github/workflows/dev-build.yml",
    "originalArtifact": 15702350589,
    "installerSha256": "A56152690FB2309A74BCD57580B606041BF296EAB9B90DDFF8EB201E3C44B1E4"
  }
]
' | ConvertFrom-Json
    $key=@{'v15'='v15';'v16'='F4-v16';'f5-retry'='F5'}[$scenario]
    $record=$witnesses | Where-Object version -ceq $key
    $preserved = gh api "repos/$repo/actions/artifacts/16482563654" | ConvertFrom-Json
    $outerDigest='2A0029BA0F9A6224D2C2E9ED591920FF8101D4414715CD376237B524C986FB43'
    if ($preserved.expired -or $preserved.workflow_run.id -ne 48704332230 -or
        $preserved.workflow_run.head_sha -cne $record.preservationDriver -or $preserved.digest -ne "sha256:$outerDigest") {
        throw 'Historical preservation source mismatch'
    }
    $source="$env:RUNNER_TEMP/held"
    Invoke-WebRequest 'https://api.github.com/repos/bluntvoice/In-Line/actions/artifacts/16482563654/zip' -Headers $headers -OutFile "$source.zip"
    if ((Get-FileHash "$source.zip").Hash -ne $outerDigest) { throw 'Preservation archive mismatch' }
    Expand-Archive "$source.zip" $source
    $zip=Join-Path $source $record.archive
    if((Get-FileHash $zip).Hash -ne $record.archiveSha256){throw 'Original artifact digest mismatch'}
    Expand-Archive $zip "$source/original"
    $original=@(Get-ChildItem "$source/original" -Recurse -File -Filter '*-setup.exe')
    if($original.Count -ne 1){throw 'Ambiguous historical installer'}
    $history=@{sha=$record.productCommit;hash=$record.installerSha256;source=$record;path="$package/baseline-$scenario.exe"}
    Copy-Item -LiteralPath $original[0].FullName -Destination $history.path
    if($key -eq 'F5'){
        Copy-Item "$source/original/release/installer-payload.json" "$package/baseline-f5-payload.json"
    }
}
if ($history -and (Get-FileHash -LiteralPath $history.path).Hash -ne $history.hash) {throw 'Historical installer changed'}

@{scenario=$scenario;history=$history;candidate=$candidate;tree=$tree;driver=$driver;run=[long]$env:BUILD_RUN;artifact=$artifact[0].id;archive=$artifact[0].digest;digest=$digest;
    installer=$setup[0].FullName;payload=$payload;runner=$env:RUNNER_ENVIRONMENT} |
    ConvertTo-Json -Depth 20 | Set-Content -LiteralPath "$output/provenance.json" -Encoding utf8
