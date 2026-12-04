$ErrorActionPreference = 'Stop'
$branch = 'diagnostics/v050-f5-r1-phase2-20261204'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -ne 'bluntvoice/In-Line' -or
    $env:GITHUB_REF -cne "refs/heads/$branch" -or (git rev-parse HEAD) -cne $env:GITHUB_SHA -or
    (git rev-parse "origin/$branch") -cne $env:GITHUB_SHA) {
    throw 'Unauthorized MCP host probe location.'
}
$candidate = 'b5f22c509a18fb3abaf88c37ae844e5da61dba71'
$base = 'c7f8168c0e50c4874cf215ffd360cef56cb58f5a'
$product = switch ($env:PROBE_SOURCE) {
    'stage1' { $base }
    'stage2' { $candidate }
    default { throw 'Unexpected source.' }
}
git merge-base --is-ancestor $base $candidate
if ($LASTEXITCODE) { throw 'Product ancestry mismatch.' }
git merge-base --is-ancestor $candidate $env:GITHUB_SHA
if ($LASTEXITCODE) { throw 'Probe driver ancestry mismatch.' }
$output = Join-Path $env:GITHUB_WORKSPACE 'phase2-host-evidence'
[void][IO.Directory]::CreateDirectory($output)
$worktree = Join-Path $env:RUNNER_TEMP 'inline-host-probe'
git worktree add --detach $worktree $product
if ($LASTEXITCODE -or (git -C $worktree rev-parse HEAD) -cne $product -or (git -C $worktree status --porcelain)) {
    throw 'Unable to verify source worktree.'
}
$file = Join-Path $worktree 'src-tauri/tests/mcp_host.rs'
$text = [IO.File]::ReadAllText($file)
$original = '"get_capabilities must authorize the isolated client"'
$diagnostic = @'
"get_capabilities must authorize the isolated client; status={}; code={}",
        result.structured_content.as_ref().unwrap()["status"],
        result.structured_content.as_ref().unwrap()["error"]["code"]
'@
if ([regex]::Matches($text, [regex]::Escape($original)).Count -ne 1) { throw 'Original host assertion not found.' }
[IO.File]::WriteAllText($file, $text.Replace($original, $diagnostic), [Text.UTF8Encoding]::new($false))
$initial = @{driver=$env:GITHUB_SHA;product=$product;tree=(git -C $worktree rev-parse 'HEAD^{tree}');role=$env:PROBE_SOURCE;image=$env:ImageVersion}
$initial | ConvertTo-Json | Set-Content -LiteralPath "$output/provenance.json" -Encoding UTF8
git -C $worktree diff -- src-tauri/tests/mcp_host.rs | Set-Content -LiteralPath "$output/diagnostic-only.patch" -Encoding UTF8
Push-Location -LiteralPath $worktree
try {
    npm ci
    if ($LASTEXITCODE) { throw 'Frontend dependencies failed.' }
    npm run build
    if ($LASTEXITCODE) { throw 'Frontend build failed.' }
    $results = @()
    foreach ($trial in 1..2) {
        cargo test --locked --manifest-path src-tauri/Cargo.toml --test mcp_host -- --nocapture 2>&1 |
            Tee-Object -FilePath "$output/attempt-$trial.log"
        $results += @{trial=$trial;exit=$LASTEXITCODE}
    }
    $results | ConvertTo-Json | Set-Content -LiteralPath "$output/results.json" -Encoding UTF8
    if (@($results | Where-Object exit -ne 0).Count) { throw 'One or more original host assertions failed.' }
} finally {
    Pop-Location
}
