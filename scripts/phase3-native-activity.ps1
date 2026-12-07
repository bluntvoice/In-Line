$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
$OutputEncoding=[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$branch='diagnostics/v050-f5-r1-phase3-20261207-r2'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -ne 'bluntvoice/In-Line' -or
    $env:GITHUB_REF -cne "refs/heads/$branch" -or (git rev-parse HEAD) -cne $env:GITHUB_SHA) {
    throw 'Unauthorized Stage 3 native driver.'
}
$OutputDirectory=Join-Path $env:GITHUB_WORKSPACE 'phase3-evidence'
$proof=Get-Content -LiteralPath "$OutputDirectory/provenance.json" -Raw | ConvertFrom-Json
if($proof.driver -cne $env:GITHUB_SHA -or $proof.candidate -cne '1b644aff87675b50e39a5840851faf73a9b58d16' -or
    $proof.runner -cne $env:RUNNER_ENVIRONMENT -or (Get-FileHash -LiteralPath $proof.installer).Hash -cne $proof.digest){
    throw 'Stage 3 installation proof mismatch.'
}

$tokens=$null;$errors=$null
$source=[Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot 'test-f5-native-nsis.ps1'),[ref]$tokens,[ref]$errors)
if($errors){throw 'Existing native helper syntax could not be verified.'}
$helpers=@('Assert-Lab','Start-LabProgram','Wait-Lab','Window-List','Get-ProductWindow','Get-ReadyMainWindow','Get-WebControl',
    'Invoke-LabControl','Focus-VerifiedProduct','Click-InstalledGui','Describe-ProductControls','Find-TrayControl',
    'Find-ProductQuitMenu','Exit-FromTray','Save-WizardSnapshot','Read-Hash','Seed-SyntheticAuthorization',
    'Initialize-Mcp','Probe-Mcp','Invoke-McpTool','Close-Mcp')
$bootstrap=foreach($statement in $source.EndBlock.Statements){
    if($statement -is [Management.Automation.Language.FunctionDefinitionAst] -and $statement.Name -cin $helpers){
        $statement.Extent.Text
    } elseif($statement -is [Management.Automation.Language.PipelineAst] -and $statement.PipelineElements.Count -eq 1 -and
        $statement.PipelineElements[0] -is [Management.Automation.Language.CommandAst] -and
        $statement.PipelineElements[0].GetCommandName() -ceq 'Add-Type'){
        $statement.Extent.Text
    }
}
if(@($bootstrap).Count -ne $helpers.Count+2){throw 'Existing native helper shape changed.'}
. ([scriptblock]::Create($bootstrap -join [Environment]::NewLine))

$lab=Join-Path $env:RUNNER_TEMP ('inline-phase3-'+[guid]::NewGuid().ToString('N'))
$install=Join-Path $lab 'install'
$app=Join-Path $install 'in-line.exe'
$activityDataRoot=Join-Path $env:APPDATA 'in-line'
$checks=[Collections.Generic.List[object]]::new()
$processes=[Collections.Generic.List[object]]::new()
$clients=[Collections.Generic.List[object]]::new()
$result=@{candidate=$proof.candidate;driver=$env:GITHUB_SHA;checks=$checks;processes=$processes;failure=$null;image=$env:ImageVersion}
$gui=$null
$primary='复核履约回执'
$legacy='核对旧版办理留痕'
$audit='作废一条结构化处理活动'

function Start-Gui([string]$label){
    $program=Start-LabProgram $app @() $label $lab
    $script:gui=$program
    Wait-Lab {Get-ReadyMainWindow $program.Id} 45 'Actual installed GUI did not load'
    $window=Get-ProductWindow $program.Id
    $window.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState([Windows.Automation.WindowVisualState]::Maximized)
    return $program
}
function Read-Activity([string]$name,[string]$action='snapshot'){
    node "$PSScriptRoot/phase3-activity-fixture.mjs" $action $name | ConvertFrom-Json -Depth 30 -AsHashtable
}
function Set-GuiText([string]$name,[string]$text,[switch]$Choose){
    $root=Get-ProductWindow $gui.Id
    $control=$root.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition) |
        Where-Object {$_.Current.IsEnabled -and $_.Current.Name -match $name -and $_.Current.ControlType.ProgrammaticName -in @('ControlType.Edit','ControlType.ComboBox')} |
        Select-Object -First 1
    Assert-Lab ($null -ne $control) "actual input $name"
    Focus-VerifiedProduct $gui.Id
    $control.SetFocus()
    [Windows.Forms.Clipboard]::SetText($text)
    try {
        [Windows.Forms.SendKeys]::SendWait('^a')
        [Windows.Forms.SendKeys]::SendWait('^v')
        Start-Sleep -Milliseconds 300
        if($Choose){[Windows.Forms.SendKeys]::SendWait('{ENTER}');Start-Sleep -Milliseconds 220}
    } finally {[Windows.Forms.Clipboard]::Clear()}
}
function Add-GuiMatter([string]$title){
    Click-InstalledGui $gui.Id '^新增取号'
    Start-Sleep -Milliseconds 350
    Set-GuiText '部门 / 团队' '海运业务部' -Choose
    Set-GuiText '输入或选择对接人|对接人' '陈同事' -Choose
    Set-GuiText '输入或选择事项类型|事项类型' '合同审查'
    Set-GuiText '一句话说明|事项标题' $title
    Click-InstalledGui $gui.Id '^保存并取号$'
    [void](Get-WebControl $gui.Id ('^'+[regex]::Escape($title)+'$') 'DataItem')
}
function Open-Matter([string]$title){
    Click-InstalledGui $gui.Id ('^'+[regex]::Escape($title)+'$') 'DataItem'
    [void](Get-WebControl $gui.Id '^事项时间线$' 'Text')
}
function Get-Texts{
    $window=Get-ProductWindow $gui.Id
    if(!$window){return}
    foreach($node in $window.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)){
        try{
            if($node.Current.Name -and $node.Current.ControlType.ProgrammaticName -ceq 'ControlType.Text'){$node.Current.Name}
        } catch [Windows.Automation.ElementNotAvailableException] {}
    }
}
function Take-GuiEvidence([string]$name){
    Focus-VerifiedProduct $gui.Id
    $window=Get-ProductWindow $gui.Id
    $rect=$window.Current.BoundingRectangle
    [void][F5WizardNative]::SetPhysicalCursorPos([int]($rect.X+$rect.Width*0.87),[int]($rect.Y+$rect.Height*0.68))
    [F5WizardNative]::mouse_event(0x0800,0,0,[uint32]4294966216,[UIntPtr]::Zero)
    Start-Sleep -Milliseconds 350
    Describe-ProductControls $window $name
    $result[$name]=@{screen=(Save-WizardSnapshot $window $name);text=@(Get-Texts)}
}
function Read-TaskVersion($client,[long]$id,[int]$rpc){
    $query=Invoke-McpTool $client $rpc 'query_tasks' @{filters=@{ids=@($id)};limit=10}
    $entry=@($query.items | Where-Object id -eq $id)
    Assert-Lab ($entry.Count -eq 1 -and $null -ne $entry[0].taskVersion) 'actual installed MCP task base was read'
    $entry[0].taskVersion
}
function Delete-GuiWork([string]$anchor,[long]$id,[string]$source){
    $node=Get-WebControl $gui.Id $anchor 'Text'
    $walker=[Windows.Automation.TreeWalker]::ControlViewWalker
    $button=$null
    for($n=0;$n -lt 6 -and $node -and !$button;$n++){
        $deleteButtons=@($node.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition) |
            Where-Object {$_.Current.Name -ceq '删除办理记录' -and $_.Current.ControlType.ProgrammaticName -ceq 'ControlType.Button'})
        if($deleteButtons.Count -eq 1){$button=$deleteButtons[0]}else{$node=$walker.GetParent($node)}
    }
    Assert-Lab ($null -ne $button) "found the native delete control belonging to $source"
    Invoke-LabControl $button
    $limit=[DateTime]::UtcNow.AddSeconds(18)
    do {
        $current=Read-Activity $primary
        if(@($current.events | Where-Object {$_.id -eq $id -and $_.voided_at}).Count -eq 1){return}
        foreach($top in (Window-List)){
            if($top.Current.ProcessId -ne $gui.Id){continue}
            $controls=$top.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
            if(@($controls | Where-Object {$_.Current.Name -match '删除这条办理记录' -and !$_.Current.IsOffscreen}).Count){
                $ok=$controls | Where-Object {$_.Current.ControlType.ProgrammaticName -ceq 'ControlType.Button' -and $_.Current.Name -match '^(OK|确定|确认)$' -and !$_.Current.IsOffscreen} | Select-Object -First 1
                if($ok){Invoke-LabControl $ok}
            }
        }
        Start-Sleep -Milliseconds 300
    } while([DateTime]::UtcNow -lt $limit)
    throw "The real GUI did not void its selected $source event"
}
function Reopen-AfterVoid([int]$count){
    Wait-Lab {(Get-Texts) -notcontains '事项时间线'} 10 'the original detail refresh did not finish'
    Open-Matter $primary
    Wait-Lab {@(Get-Texts | Where-Object {$_ -match '（已作废）'}).Count -eq $count} 12 'native timeline did not show the exact void markers'
}
function Restore-GuiBackup([string]$filename){
    $node=Get-WebControl $gui.Id ('^'+[regex]::Escape($filename)+'$') 'Text'
    $walker=[Windows.Automation.TreeWalker]::ControlViewWalker
    $button=$null
    for($i=0;$i -lt 6 -and $node -and !$button;$i++){
        $buttons=@($node.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition) |
            Where-Object {$_.Current.Name -ceq '恢复数据' -and $_.Current.ControlType.ProgrammaticName -ceq 'ControlType.Button'})
        if($buttons.Count -eq 1){$button=$buttons[0]}else{$node=$walker.GetParent($node)}
    }
    Assert-Lab ($null -ne $button) 'actual restore control is scoped to the created backup'
    Invoke-LabControl $button
    Wait-Lab {
        if((Get-Texts) -contains '备份数据已成功导入'){return $true}
        foreach($top in (Window-List)){
            if($top.Current.ProcessId -ne $gui.Id){continue}
            $controls=$top.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
            if(@($controls | Where-Object {$_.Current.Name -match '将所选备份与当前数据合并' -and !$_.Current.IsOffscreen}).Count){
                $ok=$controls | Where-Object {$_.Current.ControlType.ProgrammaticName -ceq 'ControlType.Button' -and $_.Current.Name -match '^(OK|确定|确认)$' -and !$_.Current.IsOffscreen} | Select-Object -First 1
                if($ok){Invoke-LabControl $ok}
            }
        }
        $false
    } 25 'actual database restore did not complete'
}
function Test-CrossDatabaseRestore {
    Click-InstalledGui $gui.Id '^软件设置$'
    Click-InstalledGui $gui.Id '^立即备份$'
    $folder=Join-Path $activityDataRoot 'backups'
    $script:sealedBackup=$null
    Wait-Lab {
        $files=@(Get-ChildItem -LiteralPath $folder -File -Filter '*-manual.db')
        if($files.Count -ne 1){return $false}
        try {
            $stream=[IO.File]::Open($files[0].FullName,'Open','Read','Read')
            try{$sha=(Get-FileHash -InputStream $stream).Hash}finally{$stream.Dispose()}
            if($sha -cmatch '^[0-9A-F]{64}$'){
                $script:sealedBackup=@{file=$files[0];digest=$sha}
                return $true
            }
        } catch [System.IO.IOException] {}
        $false
    } 18 'actual backup file was not ready to read'
    $snapshot=$script:sealedBackup.file
    $digest=$script:sealedBackup.digest
    Exit-FromTray $gui
    $script:gui=$null
    $originalRoot=(Resolve-Path -LiteralPath $activityDataRoot).Path
    $expectedRoot=Join-Path (Resolve-Path -LiteralPath $env:APPDATA).Path 'in-line'
    $frozen=Join-Path $lab 'original-synthetic-database'
    Assert-Lab ($originalRoot -ieq $expectedRoot -and
        !((Get-Item -LiteralPath $originalRoot).Attributes -band [IO.FileAttributes]::ReparsePoint) -and
        !(Test-Path -LiteralPath $frozen) -and
        !(Get-Process -Name 'in-line','in-line-cli','in-line-mcp' -ErrorAction SilentlyContinue)) 'verified synthetic root and stopped installed processes'
    [void][IO.Directory]::CreateDirectory($frozen)
    $result.sourcePreservation=@()
    foreach($filename in @('inline.db','inline.db-wal','inline.db-shm')){
        $live=Join-Path $originalRoot $filename
        if (!(Test-Path -LiteralPath $live -PathType Leaf)){continue}
        $file=Get-Item -LiteralPath $live
        Assert-Lab ($file.FullName -ieq $live -and !($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) "verified synthetic component $filename"
        $originalDigest=(Get-FileHash -LiteralPath $live).Hash
        $preserved=Join-Path $frozen $filename
        Move-Item -LiteralPath $live -Destination $preserved
        Assert-Lab (!(Test-Path -LiteralPath $live) -and (Get-FileHash -LiteralPath $preserved).Hash -ceq $originalDigest) "preserved synthetic component $filename"
        $result.sourcePreservation+=@{file=$filename;sha256=$originalDigest}
    }
    Assert-Lab ($result.sourcePreservation.file -contains 'inline.db') 'the source database and any SQLite companion files are isolated together'
    $script:gui=Start-Gui 'distinct-restore-target'
    $existing='审核原始台账'
    Add-GuiMatter $existing
    $maxSourceId=($result.after.events.id | Measure-Object -Maximum).Maximum
    for ($round=1; $round -le $maxSourceId; $round++){
        Open-Matter $existing
        Click-InstalledGui $gui.Id '^本轮已处理$'
        Wait-Lab {(Get-Texts) -notcontains '事项时间线'} 10 'the target detail refresh did not finish'
        if($round -eq 1){Click-InstalledGui $gui.Id '^暂缓事项'}
    }
    $result.restoreTargetBefore=Read-Activity $existing
    Assert-Lab ($result.restoreTargetBefore.events.Count -eq $maxSourceId -and
        ($result.restoreTargetBefore.events.id | Measure-Object -Maximum).Maximum -ge $maxSourceId) 'the destination has actual work events occupying the source ID range'
    Click-InstalledGui $gui.Id '^软件设置$'
    Restore-GuiBackup $snapshot.Name
    Assert-Lab ((Get-FileHash -LiteralPath $snapshot.FullName).Hash -ceq $digest) 'native restore preserved the exact source backup'
    $result.restored=Read-Activity $primary
    $result.restoreReceiptText=@(Get-Texts | Where-Object {$_ -match '^新增 .*项，合并 .*项'})
    Assert-Lab ($result.restored.events.Count -eq 3 -and
        ($result.restored.events.id | Measure-Object -Minimum).Minimum -gt $maxSourceId) 'different target remapped all source activity IDs'
    foreach($original in $result.after.events){
        $matches=@($result.restored.events | Where-Object {$_.source -ceq $original.source -and
            $_.handled_at -ceq $original.handled_at -and $_.voided_at -ceq $original.voided_at -and $_.note -ceq $original.note})
        Assert-Lab ($matches.Count -eq 1) "restore retained the correct state, content and time for source $($original.source)"
    }
    Click-InstalledGui $gui.Id '^暂缓事项'
    Open-Matter $primary
    Wait-Lab {@(Get-Texts | Where-Object {$_ -match '（已作废）'}).Count -eq 2} 12 'restored native timeline did not reconnect its voided originals'
    Assert-Lab ((Get-Texts) -notcontains $audit) 'the restored GUI hid only its linked duplicate audit labels'
    Take-GuiEvidence 'restored-linked'
    Click-InstalledGui $gui.Id '^统计中心$'
    Click-InstalledGui $gui.Id '^本月$'
    Wait-Lab {(Get-Texts) -contains '处理事项总数'} 12 'native statistics did not finish after the restore'
    $texts=@(Get-Texts)
    $index=[Array]::IndexOf($texts,'处理事项总数')
    Assert-Lab ($texts[$index+1] -ceq '2') 'monthly statistics counted the two matters with live processing and excluded the voided legacy matter'
    $result.statistics=@{summary=@($texts[$index..($index+10)]);screen=(Save-WizardSnapshot (Get-ProductWindow $gui.Id) 'restored-statistics')}
}

try{
    Assert-Lab ([Environment]::UserInteractive -and (Get-Process -Id $PID).SessionId -gt 0 -and
        !(Get-Process -Name 'in-line','in-line-mcp','in-line-cli' -ErrorAction SilentlyContinue) -and
        !(Test-Path -LiteralPath $activityDataRoot) -and !(Test-Path -LiteralPath (Join-Path $env:USERPROFILE '.in-line'))) 'fresh isolated Windows desktop'
    [void][IO.Directory]::CreateDirectory($lab)
    $wizard=Start-LabProgram $proof.installer @('/S',"/D=$install") 'install' $lab
    Assert-Lab ($wizard.WaitForExit(120000) -and $wizard.ExitCode -eq 0) 'actual candidate NSIS installed'
    foreach($record in $proof.payload.records){
        Assert-Lab ((Get-FileHash -LiteralPath (Join-Path $install ($record.name+'.exe'))).Hash -eq $record.sha256) "installed $($record.name) identity"
    }
    $gui=Start-Gui 'initial-main'
    Exit-FromTray $gui
    $gui=$null
    $grant=Seed-SyntheticAuthorization
    $gui=Start-Gui 'synthetic-authorized-main'
    Add-GuiMatter $primary
    Add-GuiMatter $legacy
    [void](Read-Activity $legacy 'add-legacy')
    Open-Matter $primary
    Click-InstalledGui $gui.Id '^本轮已处理$'
    Click-InstalledGui $gui.Id '^暂缓事项'
    Open-Matter $primary
    $initial=Read-Activity $primary
    $id=[long]$initial.matter.id
    $client=Probe-Mcp (Join-Path $install 'in-line-mcp.exe') 51 $grant
    try{
        $client.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
        $client.StandardInput.Flush()
        $manual=Invoke-McpTool $client 53 'mutate_task' @{
            action='recordWorkEvent';target=@{taskId=$id};taskVersion=(Read-TaskVersion $client $id 52);resultStatus='processed'
            handledAt=[DateTimeOffset]::Now.ToString('o');note='复核合成回执，待签发';syncStatus=$false
            idempotencyKey='phase3-native-manual';reason='隔离环境合成办理'
            intent=@{summary='记录本轮合成办理';explicitUserRequest=$true;confirmedRealWork=$true}
        }
        $status=Invoke-McpTool $client 55 'mutate_task' @{
            action='setStatus';target=@{taskId=$id};taskVersion=(Read-TaskVersion $client $id 54);status='waiting_confirmation'
            idempotencyKey='phase3-native-status';reason='隔离环境合成状态操作'
            intent=@{summary='合成材料进入内部确认';explicitUserRequest=$true;confirmedRealWork=$true}
        }
        Assert-Lab ($manual.commitStatus -eq 'committed' -and $status.commitStatus -eq 'committed') 'actual installed MCP created the other two work sources'
    } finally {Close-Mcp $client}
    Click-InstalledGui $gui.Id '^待办队列'
    Click-InstalledGui $gui.Id '^暂缓事项'
    Open-Matter $primary
    $result.before=Read-Activity $primary
    Assert-Lab ((@($result.before.events.source | Sort-Object) -join ',') -ceq 'manual,quick_action,status_change') 'three real sources created independent activities'
    Take-GuiEvidence 'before-void'
    $manualId=($result.before.events | Where-Object source -eq 'manual').id
    $quickId=($result.before.events | Where-Object source -eq 'quick_action').id
    Delete-GuiWork '^复核合成回执，待签发$' $manualId 'manual'
    Reopen-AfterVoid 1
    Take-GuiEvidence 'after-first-void'
    Delete-GuiWork '^快捷处理' $quickId 'quick action'
    Reopen-AfterVoid 2
    $result.after=Read-Activity $primary
    $actualVoids=@($result.after.events | Where-Object voided_at | ForEach-Object id | Sort-Object)
    $expectedVoids=@(@($manualId,$quickId) | Sort-Object)
    Assert-Lab (($actualVoids -join ',') -ceq ($expectedVoids -join ',')) 'the GUI voided exactly the chosen activities'
    Assert-Lab ((Get-Texts) -notcontains $audit) 'paired audit rows were not duplicated in the actual timeline'
    Assert-Lab (@($result.after.logs | Where-Object {$_.log_type -eq 'audit' -and $_.content -ceq $audit}).Count -eq 2) 'both raw audit rows remain in SQLite'
    $retained=@($result.after.logs | Where-Object log_type -ne 'audit')
    Assert-Lab ((ConvertTo-Json -InputObject $retained -Compress -Depth 25) -ceq
        (ConvertTo-Json -InputObject $result.before.logs -Compress -Depth 25)) 'original log IDs, times, text and order were retained'
    Assert-Lab ((ConvertTo-Json -InputObject $result.before.matter -Compress) -ceq (ConvertTo-Json -InputObject $result.after.matter -Compress) -and
        (ConvertTo-Json -InputObject $result.before.queue -Compress) -ceq (ConvertTo-Json -InputObject $result.after.queue -Compress)) 'voiding preserved current task status and queue'
    Take-GuiEvidence 'after-void'
    Click-InstalledGui $gui.Id '^待办队列'
    Open-Matter $legacy
    Wait-Lab {(Get-Texts) -contains $audit} 10 'legacy audit was incorrectly hidden'
    Assert-Lab ((Get-Texts) -contains '旧版办理记录应该保持原样' -and
        @((Get-Texts) | Where-Object {$_ -match '（已作废）'}).Count -eq 0) 'unlinked old history retained its own unchanged lines'
    Take-GuiEvidence 'unlinked-history'
    Test-CrossDatabaseRestore
    Exit-FromTray $gui
    $gui=$null
}catch{
    $result.failure=@{message=$_.Exception.Message;stack=$_.ScriptStackTrace}
    if($gui -and !$gui.HasExited){
        try{Describe-ProductControls (Get-ProductWindow $gui.Id) 'failure';$result.failureScreen=Save-WizardSnapshot (Get-ProductWindow $gui.Id) 'failure'}catch{}
    }
    throw
}finally{
    $result|ConvertTo-Json -Depth 40|Set-Content -LiteralPath "$OutputDirectory/results.json" -Encoding UTF8
    foreach($client in $clients){Close-Mcp $client}
    if($gui -and !$gui.HasExited -and $gui.Path -ceq $app){$gui.Kill();[void]$gui.WaitForExit(10000)}
}
