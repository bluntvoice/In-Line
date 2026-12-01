
function A-Cli {
  foreach($i in 1..6){A-Manual "命令行备份学习样例 $i" '张三' @('海运业务部')}
  A-New;A-Pick '对接人' '张三';A-WaitSuggestion
  Click (A-Chip '部门 / 团队' '海运业务部')
  A-Pick '部门 / 团队' '空运业务部'
  A-Title '命令行备份暂停样例';A-Save
  Click '^软件设置$';A-Toggle $true $false
  A-Expect 'SELECT count(*) FROM f4_pauses' '[[1]]'
  A-Expect 'SELECT enabled FROM f4_settings' '[[0]]'
  $cli=Join-Path (Split-Path $Exe) 'in-line-cli.exe'
  Click '^连接 AI$'
  R1-Select '^客户端' '^PowerShell'
  Click '^日常写入$' 'CheckBox'
  if(A-Has '^同时开启全局权限'){Click '^同时开启全局权限' 'CheckBox'}
  if(A-Has '^我了解完整读取'){Click '^我了解完整读取' 'CheckBox'}
  [Windows.Forms.Clipboard]::Clear()
  try{
    Click '^授权并复制接入提示词$'
    [void](Get-Control '^接入提示词$' 'Edit' 16)
    $due=[datetime]::UtcNow.AddSeconds(12)
    do {
      $prompt=[Windows.Forms.Clipboard]::GetText()
      $ticket=[regex]::Match($prompt,'client import --package ([0-9a-fA-F]{64}) --format json')
      if($ticket.Success){break}
      Start-Sleep -Milliseconds 150
    }while([datetime]::UtcNow -lt $due)
    if(!$ticket.Success){throw 'Installed CLI onboarding did not issue a usable single-use handle'}
    $raw=& $cli client import --package $ticket.Groups[1].Value --format json
    $exit=$LASTEXITCODE
    $auth=$raw|ConvertFrom-Json
    if($exit -ne 0 -or $auth.status -ne 'ok' -or !$auth.data.profileName){throw "CLI import failed ($exit) $($auth.error.code)"}
    $profile=$auth.data.profileName
  }finally{[Windows.Forms.Clipboard]::Clear();$prompt=$null;$ticket=$null;$raw=$null}
  $capRaw=& $cli capabilities --profile $profile --format json
  $exit=$LASTEXITCODE
  $cap=$capRaw|ConvertFrom-Json
  $caps=$cap.data.capabilities
  if($exit -ne 0 -or $cap.status -ne 'ok' -or $caps.mcpVersion -ne 1 -or $caps.schemaVersion -ne 16 -or $caps.commit -ne $env:F4_PRODUCT_COMMIT -or !$cap.data.connectionVerified -or !$caps.permissions.write -or $caps.permissions.fullRead){throw "CLI capability mismatch ($exit) $($cap.error.code)"}
  $args=@{idempotencyKey='f4-installed-cli-privacy';reason='命令行合成备份验收';intent=@{summary='命令行合成备份验收';explicitUserRequest=$true;confirmedRealWork=$true}}|ConvertTo-Json -Depth 6 -Compress
  $OutputEncoding=[Text.UTF8Encoding]::new($false)
  $raw=$args | & $cli data backup --profile $profile --format json --execute --input -
  $exit=$LASTEXITCODE
  $receipt=$raw|ConvertFrom-Json
  if($exit -ne 0 -or $receipt.status -ne 'ok' -or $receipt.data.commitStatus -ne 'artifact_created' -or $receipt.data.replayed){throw "CLI backup failed ($exit) $($receipt.error.code)"}
  $name=$receipt.data.artifactName
  if($name -notmatch '^manual-mcp-[a-f0-9]+\.db$'){throw 'Unexpected CLI artifact name'}
  $directory=Join-Path (Split-Path $db) 'backups/mcp-created'
  $file=Join-Path $directory $name
  A-Expect 'SELECT version FROM schema_meta' '[[16]]' $file
  A-Expect 'SELECT count(*) FROM tasks' '[[7]]' $file
  A-Expect 'SELECT count(*) FROM f4_archive_marker' '[[1]]' $file
  A-Expect 'PRAGMA integrity_check' '[["ok"]]' $file
  A-Expect 'PRAGMA foreign_key_check' '[]' $file
  foreach($table in 'f4_task_samples','f4_task_origin','f4_name_resets','f4_seen_epochs','f4_pauses','f4_evidence','f4_settings','f4_import_identity'){
    A-Expect "SELECT count(*) FROM $table" '[[0]]' $file
  }
  A-Expect 'SELECT count(*) FROM f4_pauses' '[[1]]'

  $sourceHash=(Get-FileHash -LiteralPath $file).Hash
  $raw=$args | & $cli data backup --profile $profile --format json --execute --input -
  $replayExit=$LASTEXITCODE
  $replay=$raw|ConvertFrom-Json
  $sameReplay=$replay.status -eq 'ok' -and $replay.data.replayed -eq $true -and $replay.data.artifactName -eq $name -and $replay.data.auditId -eq $receipt.data.auditId
  if($replayExit -ne 0 -or !$sameReplay -or $replay.data.verificationStatus -ne 'verified_after_commit' -or $null -ne $replay.data.contentHash){
    throw "Verified installed CLI replay failed ($replayExit)"
  }
  $table=$args | & $cli data backup --profile $profile --format table --execute --input -
  if($LASTEXITCODE -ne 0 -or (($table -join [char]10) -notmatch 'verified_after_commit') -or (($table -join [char]10) -notmatch [regex]::Escape($name))){
    throw 'CLI table mode does not agree with JSON'
  }
  $conflict=$args|ConvertFrom-Json
  $conflict.reason='同一键的不同合成请求'
  $bad=($conflict|ConvertTo-Json -Depth 6 -Compress) | & $cli data backup --profile $profile --format json --execute --input -
  $badExit=$LASTEXITCODE
  if($badExit -ne 5 -or ($bad|ConvertFrom-Json).error.code -ne 'idempotency_conflict'){throw "CLI conflict was not rejected ($badExit)"}
  $held=Join-Path $directory 'synthetic-held-r1.db.hold'
  Move-Item -LiteralPath $file -Destination $held
  try{
    $missing=$args | & $cli data backup --profile $profile --format json --execute --input -
    $missingExit=$LASTEXITCODE
    if($missingExit -ne 9 -or ($missing|ConvertFrom-Json).error.code -ne 'result_unknown' -or (Test-Path -LiteralPath $file)){
      throw "CLI missing artifact was not left unknown ($missingExit)"
    }
  }finally{Move-Item -LiteralPath $held -Destination $file}
  $original=[IO.File]::ReadAllBytes($file)
  try{
    [IO.File]::WriteAllText($file,'synthetic malformed fixture',[Text.UTF8Encoding]::new($false))
    $corrupt=$args | & $cli data backup --profile $profile --format json --execute --input -
    $corruptExit=$LASTEXITCODE
    if($corruptExit -ne 9 -or ($corrupt|ConvertFrom-Json).error.code -ne 'result_unknown'){
      throw "CLI corrupt artifact was not left unknown ($corruptExit)"
    }
  }finally{[IO.File]::WriteAllBytes($file,$original)}
  A-Expect "SELECT count(*) FROM mcp_ai_audit WHERE action='backup'" '[[1]]'
  A-Expect 'SELECT count(*) FROM f4_pauses' '[[1]]'
  A-Expect 'SELECT enabled FROM f4_settings' '[[0]]'
  $readback=& $cli receipt get --kind artifact --idempotency-key 'f4-installed-cli-privacy' --profile $profile --format json
  $readbackExit=$LASTEXITCODE
  $ledger=$readback|ConvertFrom-Json
  if($readbackExit -ne 0 -or $ledger.status -ne 'ok' -or !$ledger.data.readOnly -or $ledger.data.artifactContentsReturned -ne $false -or $ledger.data.ledgerStatus -ne 'complete' -or $ledger.data.receipt.auditId -ne $receipt.data.auditId -or $ledger.data.receipt.artifactName -ne $name){throw 'CLI metadata-only original receipt did not resolve'}
  if(@(Get-ChildItem -LiteralPath $directory -File).Count -ne 1){throw 'Extra CLI artifacts or temporary residue'}
  if((Get-FileHash -LiteralPath $file).Hash -ne $sourceHash){throw 'CLI replay changed the original artifact'}
  $exportArgs=$args|ConvertFrom-Json -AsHashtable
  $exportArgs.idempotencyKey='f4-installed-export-r1'
  $exportArgs.reason='命令行合成导出验收'
  $exportArgs.format='json'
  $exportArgs.projection=@('id','title')
  $exportBody=$exportArgs|ConvertTo-Json -Depth 6 -Compress
  $exportRaw=$exportBody | & $cli data export --profile $profile --format json --execute --input -
  $exportExit=$LASTEXITCODE
  $export=$exportRaw|ConvertFrom-Json
  if($exportExit -ne 0 -or $export.status -ne 'ok' -or $export.data.artifactName -notmatch '^export-mcp-[a-f0-9]+\.json$'){
    throw "CLI export failed ($exportExit)"
  }
  $exportFile=Join-Path $directory $export.data.artifactName
  $exportHash=(Get-FileHash -LiteralPath $exportFile).Hash
  $exportRaw=$exportBody | & $cli data export --profile $profile --format json --execute --input -
  $exportExit=$LASTEXITCODE
  $exportReplay=$exportRaw|ConvertFrom-Json
  if($exportExit -ne 0 -or !$exportReplay.data.replayed -or $exportReplay.data.verificationStatus -ne 'verified_after_commit' -or
     $exportReplay.data.artifactName -ne $export.data.artifactName -or $exportReplay.data.auditId -ne $export.data.auditId -or
     (Get-FileHash -LiteralPath $exportFile).Hash -ne $exportHash){
    throw "CLI export replay failed ($exportExit)"
  }
  A-Expect "SELECT count(*) FROM mcp_ai_audit WHERE action='export'" '[[1]]'
  $status='PASS'
  [ordered]@{
    status=$status;initialBackup='PASS';protocol=1;schema=16;rows=7;privateRows=0;privateSourceVerified=$true;
    toolCount=$caps.tools.Count;buildCommit=$caps.commit;readWriteGranted=$true;
    integrity='ok';foreignKeyViolations=0;replaySameResult=$sameReplay;replayExitCode=$replayExit;
    replayStatus=$replay.status;replayVerification=$replay.data.verificationStatus;ledgerReadBack='PASS';
    artifactCount=1;tableReplay='PASS';conflictExit=$badExit;missingExit=$missingExit;corruptExit=$corruptExit;exportReplay='PASS';sha256=$sourceHash;bytes=(Get-Item -LiteralPath $file).Length
  }|ConvertTo-Json|Set-Content -LiteralPath "$Output/cli-backup-report.json" -Encoding utf8
}
function A-ReimportCli([string]$source,[string]$hash) {
  A-Step 'native-cli-artifact-pristine-import' {
    A-Expect 'SELECT count(*) FROM tasks' '[[0]]'
    Click '^软件设置$';Click '^导入并恢复$'
    Dialog 'open' $source
    Confirm-RestoreDialog
    [void](Get-Control '刚刚导入')
    A-Expect 'SELECT count(*) FROM tasks' '[[7]]'
    A-Expect 'SELECT count(*) FROM f4_task_samples' '[[0]]'
    A-Expect 'SELECT count(*) FROM f4_pauses' '[[0]]'
    if((Get-FileHash -LiteralPath $source).Hash -ne $hash){throw 'Import changed the CLI source file'}
    Click '^查看待办$'
    A-New;A-Pick '对接人' '张三';A-NoSuggestion;A-Cancel
    Screen 'portable-cli-reimport'
    @{tasks=7;learningRows=0;sourceSha256=$hash}
  }
}
