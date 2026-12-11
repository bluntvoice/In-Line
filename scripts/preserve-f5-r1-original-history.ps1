$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
$repo='bluntvoice/In-Line'
$branch='diagnostics/v050-f5-r1-history-20261211'
$base='a9d477ca8996c7c5dab9e16f2104b9822fe5d871'
if($env:GITHUB_ACTIONS -ne 'true' -or $env:GITHUB_REPOSITORY -cne $repo -or
    $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows' -or
    $env:GITHUB_REF -cne "refs/heads/$branch" -or $env:PRODUCT_REF -cne $base -or $env:INPUT_SOURCE_RUN -ne '46341576057' -or
    (git rev-parse HEAD) -cne $env:GITHUB_SHA -or (git rev-parse "origin/$branch") -cne $env:GITHUB_SHA){
    throw 'Unauthorized original artifact preservation context.'
}
git merge-base --is-ancestor $base HEAD
$sources=Get-Content -LiteralPath "$PSScriptRoot/f5-r1-history-originals.json" -Raw|ConvertFrom-Json
if(@($sources).Count -ne 3 -or
    (($sources.run|Sort-Object)-join ',') -cne '46341576057,46592054370,47069647540'){
    throw 'Historical source manifest has the wrong scope.'
}
$headers=@{Authorization="Bearer $env:GH_TOKEN";Accept='application/vnd.github+json'}
$output=Join-Path $env:GITHUB_WORKSPACE 'historical-source-retention'
[void][IO.Directory]::CreateDirectory($output)
$records=foreach($item in $sources){
    $run=gh api "repos/$repo/actions/runs/$($item.run)"|ConvertFrom-Json
    $artifact=gh api "repos/$repo/actions/artifacts/$($item.artifactId)"|ConvertFrom-Json
    $jobs=gh api "repos/$repo/actions/runs/$($item.run)/jobs"|ConvertFrom-Json
    $producer=@($jobs.jobs|Where-Object {$_.id -eq $item.producerJob -and $_.conclusion -ceq 'success'})
    if($run.head_sha -cne $item.workflowHead -or $run.conclusion -cne $item.workflowConclusion -or $producer.Count -ne 1 -or
        $run.head_repository.full_name -cne $repo -or $artifact.expired -or $artifact.workflow_run.id -ne $item.run -or
        $artifact.digest -ine "sha256:$($item.artifactSha256)"){
        throw "Original GitHub source proof differs for $($item.version)."
    }
    $archive=Join-Path $output ("original-"+$item.version+".zip")
    Invoke-WebRequest -Uri "https://api.github.com/repos/$repo/actions/artifacts/$($item.artifactId)/zip" -Headers $headers -OutFile $archive
    if((Get-FileHash -LiteralPath $archive).Hash -cne $item.artifactSha256){throw "Downloaded original ZIP hash differs for $($item.version)."}
    $expanded=Join-Path $env:RUNNER_TEMP ("history-source-"+$item.version)
    Expand-Archive -LiteralPath $archive -DestinationPath $expanded
    $setupMatches=@(Get-ChildItem -LiteralPath $expanded -Recurse -File -Filter '*-setup.exe' |
        Where-Object {(Get-FileHash -LiteralPath $_.FullName).Hash -ceq $item.installerSha256})
    if($setupMatches.Count -ne 1){throw "Original installer identity differs for $($item.version)."}
    @{
        version=$item.version;original=$item.source;originalRun=$item.run;originalArtifact=$item.artifactId;
        workflowPath=$run.path;workflowHead=$run.head_sha;workflowConclusion=$run.conclusion;
        producerJob=$producer[0].id;productCommit=$item.productCommit;
        originalExpires=$item.expires;archive=[IO.Path]::GetFileName($archive);archiveSha256=$item.artifactSha256;
        installer=$setupMatches[0].Name;installerSha256=$item.installerSha256;preservationDriver=$env:GITHUB_SHA
    }
}
ConvertTo-Json -InputObject @($records) -Depth 8|Set-Content -LiteralPath "$output/manifest.json" -Encoding UTF8
