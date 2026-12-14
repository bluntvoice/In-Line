$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$OutputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$branch = 'diagnostics/v050-f5-r1-phase6-20261214'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -ne 'bluntvoice/In-Line' -or
    $env:GITHUB_REF -cne "refs/heads/$branch" -or (git rev-parse HEAD) -cne $env:GITHUB_SHA) {
    throw 'Unauthorized native Windows driver.'
}
$OutputDirectory = Join-Path $env:GITHUB_WORKSPACE 'final-evidence'
$proof = Get-Content -LiteralPath "$OutputDirectory/provenance.json" -Raw | ConvertFrom-Json
$candidate = '73bbc2c3eca0b6dc1b31fa2e06055226a8add361'
if ($proof.driver -cne $env:GITHUB_SHA -or $proof.candidate -cne $candidate -or $proof.scenario -cne $env:HISTORY -or
    $proof.runner -cne $env:RUNNER_ENVIRONMENT -or (Get-FileHash -LiteralPath $proof.installer).Hash -cne $proof.digest) {
    throw 'Native package proof mismatch.'
}
if ($proof.history -and (Get-FileHash -LiteralPath $proof.history.path).Hash -cne $proof.history.hash) {
    throw 'Native history proof mismatch.'
}

# Reuse only the trusted installation driver's native types and UIA functions.
$tokens = $null
$errors = $null
$original = Join-Path $PSScriptRoot 'test-f5-native-nsis.ps1'
$source = [Management.Automation.Language.Parser]::ParseFile($original, [ref]$tokens, [ref]$errors)
if ($errors) { throw 'The original native helper did not parse.' }
$helpers = @('Assert-Lab','Start-LabProgram','Wait-Lab','Window-List','Get-ProductWindow','Get-ReadyMainWindow',
    'Get-WebControl','Invoke-LabControl','Focus-VerifiedProduct','Click-InstalledGui','Describe-ProductControls',
    'Find-TrayControl','Find-ProductQuitMenu','Exit-FromTray','Save-WizardSnapshot','Read-Hash',
    'Seed-SyntheticAuthorization','Initialize-Mcp','Probe-Mcp','Invoke-McpTool','Close-Mcp')
$bootstrap = foreach ($statement in $source.EndBlock.Statements) {
    if ($statement -is [Management.Automation.Language.FunctionDefinitionAst] -and $statement.Name -cin $helpers) {
        if ($statement.Name -ceq 'Seed-SyntheticAuthorization') {
            $statement.Extent.Text.Replace('海运业务部','综合业务部').Replace('write=$true','write=$false')
        } else {
            $statement.Extent.Text
        }
    } elseif ($statement -is [Management.Automation.Language.PipelineAst] -and
        $statement.PipelineElements.Count -eq 1 -and
        $statement.PipelineElements[0] -is [Management.Automation.Language.CommandAst] -and
        $statement.PipelineElements[0].GetCommandName() -ceq 'Add-Type') {
        $statement.Extent.Text
    }
}
if (@($bootstrap).Count -ne $helpers.Count + 2) { throw 'Unexpected original UI helper shape.' }
. ([scriptblock]::Create($bootstrap -join [Environment]::NewLine))
Add-Type -Name Window -Namespace TimelineEvidence -MemberDefinition '
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr window, int show);
'

$lab = Join-Path $env:RUNNER_TEMP ('inline-phase2-uia-' + [guid]::NewGuid().ToString('N'))
$install = Join-Path $lab 'install'
$appPath = Join-Path $install 'in-line.exe'
$database = Join-Path $env:APPDATA 'in-line/inline.db'
$checks = [Collections.Generic.List[object]]::new()
$processes = [Collections.Generic.List[object]]::new()
$clients = [Collections.Generic.List[object]]::new()
$result = @{scenario=$env:HISTORY;driver=$env:GITHUB_SHA;candidate=$candidate;checks=$checks;processes=$processes;image=$env:ImageVersion;failure=$null}
$gui = $null
$title = '核对合同补正材料'
$otherTitle = '复核授权委托书'
$note = '收到补正材料，已安排复核'
$work = '已记录本轮处理，事项进入暂缓队列'
$exit = '退出 2026-12-01 队列：04（本轮已处理）'
$arrival = '重新加入 2026-12-01 队列：04'
$voidNumber = '2026-11-25-08 已作废，永久不回收（重新加入今日队列）'
$reminder = '事项时间线更新'

function Install-Exact([string]$file, [string]$label) {
    $process = Start-LabProgram $file @('/S', "/D=$install") $label $lab
    Assert-Lab ($process.WaitForExit(120000) -and $process.ExitCode -eq 0 -and
        (Test-Path -LiteralPath $appPath -PathType Leaf)) "$label actual NSIS installation"
}
function Start-Application([string]$label) {
    $process = Start-LabProgram $appPath @() $label $lab
    $script:gui = $process
    Wait-Lab { (Get-ReadyMainWindow $process.Id) -or ((Get-Names) -contains $reminder) } 45 "$label main WebView UI did not expose the new-task button or upgrade notice"
    $window = Get-ProductWindow $process.Id
    [void][TimelineEvidence.Window]::ShowWindowAsync([IntPtr]$window.Current.NativeWindowHandle,3)
    Start-Sleep -Milliseconds 400
    Describe-ProductControls $window $label
    return $process
}
function Get-Names([switch]$All) {
    $window = Get-ProductWindow $gui.Id
    if (!$window) { return }
    foreach ($element in $window.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)) {
        try {
            $item = $element.Current
            if ($item.Name -and ($All -or !$item.IsOffscreen) -and
                $item.ControlType -eq [Windows.Automation.ControlType]::Text) { $item.Name }
        } catch [Windows.Automation.ElementNotAvailableException] {}
    }
}
function Confirm-Notice([bool]$expected,[string]$label) {
    if ($expected) {
        Wait-Lab { (Get-Names) -contains $reminder } 14 "$label missing upgrade heading"
        Assert-Lab (@(Get-Names | Where-Object { $_ -match '部分历史记录因采用旧版记录规则' }).Count -gt 0) 'actual Chinese upgrade notice is visible'
        Describe-ProductControls (Get-ProductWindow $gui.Id) $label
        $result["capture-$label"] = Save-WizardSnapshot (Get-ProductWindow $gui.Id) $label
        Click-InstalledGui $gui.Id '^知道了$'
        Wait-Lab { (Get-Names) -notcontains $reminder } 8 'upgrade notice closed after confirmation'
    } else {
        Start-Sleep -Seconds 3
        Assert-Lab ((Get-Names) -notcontains $reminder) "$label correctly had no upgrade notice"
        $result["capture-$label"] = Save-WizardSnapshot (Get-ProductWindow $gui.Id) $label
    }
}
function Select-Task([string]$name, [string]$expected) {
    Click-InstalledGui $gui.Id ('^'+[regex]::Escape($name)+'$') 'DataItem'
    Wait-Lab { (Get-Names -All) -contains $expected } 12 "history did not render expected text for $name"
}
function Scroll-Detail {
    $window = Get-ProductWindow $gui.Id
    $rect = $window.Current.BoundingRectangle
    [void][F5WizardNative]::SetPhysicalCursorPos([int]($rect.X+$rect.Width*0.88),[int]($rect.Y+$rect.Height*0.65))
    [F5WizardNative]::mouse_event(0x0800,0,0,[uint32]4294966216,[UIntPtr]::Zero)
    Start-Sleep -Milliseconds 350
}
function Invoke-Fixture([string]$action) {
    $raw = node "$PSScriptRoot/phase2-native-history.mjs" $action
    return ($raw | ConvertFrom-Json -Depth 40 -AsHashtable)
}
function Set-GuiText([string]$name, [string]$text, [switch]$Choose, [string]$CurrentValue) {
    $root = Get-ProductWindow $gui.Id
    $field = $root.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition) |
        Where-Object {
            if (!$_.Current.IsEnabled -or $_.Current.Name -notmatch $name -or
                $_.Current.ControlType.ProgrammaticName -notin @('ControlType.Edit','ControlType.ComboBox')) { return $false }
            if (!$CurrentValue) { return $true }
            $pattern = $null
            $_.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern,[ref]$pattern) -and
                $pattern.Current.Value -ceq $CurrentValue
        } |
        Select-Object -First 1
    Assert-Lab ($null -ne $field) "found installed GUI field $name"
    Focus-VerifiedProduct $gui.Id
    $field.SetFocus()
    [Windows.Forms.Clipboard]::SetText($text)
    try {
        [Windows.Forms.SendKeys]::SendWait('^a')
        [Windows.Forms.SendKeys]::SendWait('^v')
        Start-Sleep -Milliseconds 350
        if ($Choose) { [Windows.Forms.SendKeys]::SendWait('{ENTER}'); Start-Sleep -Milliseconds 250 }
    } finally {
        [Windows.Forms.Clipboard]::Clear()
    }
}
function Test-CurrentRounds {
    $inputNote = '补正材料已核实，拟提交复核'
    $revised = '补正材料已核实，复核通过'
    Scroll-Detail
    Set-GuiText '补充一条普通处理备注' $inputNote
    Click-InstalledGui $gui.Id '^添加$'
    Wait-Lab { (Get-Names -All) -contains $inputNote } 10 'actual GUI note was not saved'
    $first = (Invoke-Fixture 'snapshot').rows | Where-Object content -ceq $inputNote | Select-Object -First 1
    Assert-Lab ($first -and !$first.operation_id) 'ordinary GUI note persisted as an independent row'
    $edit = Get-WebControl $gui.Id '^编辑$' 'Button'
    $walker = [Windows.Automation.TreeWalker]::ControlViewWalker
    $textElement = Get-WebControl $gui.Id ('^'+[regex]::Escape($inputNote)+'$') 'Text'
    $current = $textElement
    for ($level=0; $level -lt 4 -and $current; $level++) {
        $button = $current.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition) |
            Where-Object { $_.Current.Name -ceq '编辑' -and $_.Current.ControlType.ProgrammaticName -ceq 'ControlType.Button' } |
            Select-Object -First 1
        if ($button) { $edit=$button; break }
        $current=$walker.GetParent($current)
    }
    Invoke-LabControl $edit
    Set-GuiText '.*' $revised -CurrentValue $inputNote
    Click-InstalledGui $gui.Id '^保存$'
    Wait-Lab { (Get-Names -All) -contains $revised } 10 'actual GUI note edit was not saved'
    $edited = (Invoke-Fixture 'snapshot').rows | Where-Object id -eq $first.id | Select-Object -First 1
    Assert-Lab ($edited.content -ceq $revised -and $edited.created_at -ceq $first.created_at -and !$edited.operation_id) 'GUI note edit retained note identity and time'
    Click-InstalledGui $gui.Id '^本轮已处理$'
    Click-InstalledGui $gui.Id '^暂缓事项'
    Select-Task $title $revised
    Click-InstalledGui $gui.Id '^加入今日队列$'
    Click-InstalledGui $gui.Id '^确认加入$'
    Click-InstalledGui $gui.Id '^待办队列'
    Select-Task $title $revised
    Click-InstalledGui $gui.Id '^本轮已处理$'
    Click-InstalledGui $gui.Id '^暂缓事项'
    Select-Task $title $revised
    $newState=Invoke-Fixture 'snapshot'
    $newWork=@($newState.rows | Where-Object { $_.log_type -ceq 'work' -and $_.id -gt $edited.id -and $_.task_id -eq $edited.task_id })
    Assert-Lab ($newWork.Count -eq 2 -and $newWork[0].operation_id -cne $newWork[1].operation_id) 'actual GUI generated two independent processing rounds'
    $result.linkEvidence=@{rawWork=$newWork;events=$newState.work;queue=@($newState.rows|Where-Object log_type -ceq 'queue')}
    $operations=@()
    $events=@()
    foreach($row in $newWork){
        $link=[regex]::Match($row.operation_id,'^(timeline:v2:[a-f0-9]{32}:([1-9][0-9]*))\|work-event:v1:([a-f0-9]{32}):([1-9][0-9]*)$')
        Assert-Lab ($link.Success -and $link.Groups[2].Value -ceq [string]$row.task_id) 'An actual GUI work entry retains the complete v2 task identity and structured activity reference'
        $operation=$link.Groups[1].Value
        $eventId=[long]$link.Groups[4].Value
        $operations+=$operation
        $events+=$eventId
        $exits=@($newState.rows | Where-Object { $_.operation_id -ceq $operation -and $_.log_type -ceq 'queue' })
        Assert-Lab ($exits.Count -eq 1 -and $exits[0].task_id -eq $row.task_id -and $exits[0].id -gt $edited.id) 'actual v2 processing round and related queue exit are linked'
        $matched=@($newState.work|Where-Object { $_.id -eq $eventId -and $_.task_id -eq $row.task_id -and !$_.voided_at })
        Assert-Lab ($matched.Count -eq 1 -and $matched[0].source -ceq 'quick_action') 'Each new reference resolves to its actual non-void quick action on this task'
    }
    Assert-Lab ($operations[0] -cne $operations[1] -and $events[0] -ne $events[1]) 'Both underlying v2 operation identities and both activity IDs are distinct'
    $result.newWork=$newWork
    $result.editedNote=$edited
    Scroll-Detail
    $result.workScreenshot = Save-WizardSnapshot (Get-ProductWindow $gui.Id) '02-current-rounds'
}
function Read-GuiStatistics([string]$label) {
    Click-InstalledGui $gui.Id '^统计中心$'
    Click-InstalledGui $gui.Id '^本月$'
    Wait-Lab { (Get-Names -All) -contains '处理事项总数' } 10 'Statistics did not populate'
    $texts = @(Get-Names -All)
    $position = [Array]::IndexOf($texts, '处理事项总数')
    $summary = @($texts[$position..([Math]::Min($position + 17,$texts.Count - 1))])
    Assert-Lab ($summary.Count -gt 1 -and $summary[1] -ceq '1') 'actual monthly statistics include the valid matter and exclude the voided matter'
    $result[$label] = @{summary=$summary; screenshot=(Save-WizardSnapshot (Get-ProductWindow $gui.Id) $label)}
    Click-InstalledGui $gui.Id '^待办队列'
    return $summary
}
function Restore-FromCard([string]$filename) {
    $entry=Get-WebControl $gui.Id ('^'+[regex]::Escape($filename)+'$') 'Text'
    $walker=[Windows.Automation.TreeWalker]::ControlViewWalker
    $restore=$null
    for($level=0; $level -lt 5 -and $entry -and !$restore; $level++){
        $buttons=@($entry.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition) |
            Where-Object { $_.Current.Name -ceq '恢复数据' -and $_.Current.ControlType.ProgrammaticName -ceq 'ControlType.Button' })
        if($buttons.Count -eq 1){$restore=$buttons[0]} else {$entry=$walker.GetParent($entry)}
    }
    Assert-Lab ($null -ne $restore) 'located the exact manual backup restore card'
    Invoke-LabControl $restore
    $script:backupConfirmation=$null
    Wait-Lab {
        if ((Get-Names -All) -contains '备份数据已成功导入') { return $true }
        foreach($window in (Window-List)){
            if($window.Current.ProcessId -ne $gui.Id -or $window.Current.IsOffscreen){continue}
            $controls=$window.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
            if(!@($controls | Where-Object { $_.Current.Name -match '将所选备份与当前数据合并' -and !$_.Current.IsOffscreen }).Count){continue}
            $script:backupConfirmation=$controls | Where-Object {
                $_.Current.ControlType.ProgrammaticName -ceq 'ControlType.Button' -and
                $_.Current.Name -match '^(OK|确定|确认)$' -and !$_.Current.IsOffscreen
            } | Select-Object -First 1
            if($script:backupConfirmation){return $true}
        }
        return $false
    } 18 'the backup action exposed neither confirmation nor a real merge receipt'
    if ($script:backupConfirmation) { Invoke-LabControl $script:backupConfirmation }
    Wait-Lab { (Get-Names -All) -contains '备份数据已成功导入' } 22 'backup merge did not report success'
}
function Test-RepeatedRestore {
    Click-InstalledGui $gui.Id '^软件设置$'
    Click-InstalledGui $gui.Id '^立即备份$'
    $folder=Join-Path (Split-Path -Parent $database) 'backups'
    Wait-Lab { @(Get-ChildItem -LiteralPath $folder -File -Filter '*-manual.db').Count -eq 1 } 15 'manual app backup was not created'
    $source=Get-ChildItem -LiteralPath $folder -File -Filter '*-manual.db'
    $sourceHash=(Get-FileHash -LiteralPath $source.FullName).Hash
    $databaseHash=(Invoke-Fixture 'snapshot').logHash
    foreach($trial in 1..2){
        $previous = @(Get-ChildItem -LiteralPath $folder -File -Filter '*-before-restore.db' | ForEach-Object Name)
        if ((Get-Names -All) -contains '备份数据已成功导入') {
            Click-InstalledGui $gui.Id '^关闭通知$'
            Wait-Lab { (Get-Names -All) -notcontains '备份数据已成功导入' } 8 'prior merge receipt did not close'
            Start-Sleep -Milliseconds 1100
        }
        Restore-FromCard $source.Name
        $new = @(Get-ChildItem -LiteralPath $folder -File -Filter '*-before-restore.db' | Where-Object Name -cnotin $previous)
        Assert-Lab ($new.Count -eq 1 -and (Invoke-Fixture 'snapshot').logHash -ceq $databaseHash -and
            (Get-FileHash -LiteralPath $source.FullName).Hash -ceq $sourceHash) "native restore $trial preserved source and exact tagged log history"
        $result["restore-$trial"] = Save-WizardSnapshot (Get-ProductWindow $gui.Id) "backup-restore-$trial"
    }
}
function Test-InstalledHistoryScope {
    Exit-FromTray $gui
    $script:gui = $null
    $grant = Seed-SyntheticAuthorization
    $script:gui = Start-Application 'restricted-mcp-host'
    $client = Probe-Mcp (Join-Path $install 'in-line-mcp.exe') 81 $grant
    try {
        $client.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
        $client.StandardInput.Flush()
        $capabilities=Invoke-McpTool $client 82 'get_capabilities' @{}
        Assert-Lab ($capabilities.permissions.regularRead -and !$capabilities.permissions.write -and
            !$capabilities.permissions.fullRead -and $capabilities.scope.departments -contains '综合业务部' -and
            $capabilities.mcpVersion -eq 1 -and $capabilities.schemaVersion -eq 16 -and
            @($capabilities.tools).Count -eq 16) 'installed MCP negotiated the real restricted v1 contract'
        $history=Invoke-McpTool $client 83 'query_task_history' @{taskId=87101;limit=60}
        $items=@($history.items)
        Assert-Lab ($items.Count -gt 0 -and @($items | Where-Object kind -in @('work','queue')).Count -gt 0 -and
            @($items | Where-Object { $_.PSObject.Properties.Name -contains 'operationId' }).Count -eq 0 -and
            (ConvertTo-Json $history -Compress -Depth 15) -notmatch '收到补正材料|拟提交复核|复核通过') 'installed MCP returns original structured history with projected text protected'
        $outside=@{jsonrpc='2.0';id=84;method='tools/call';params=@{name='query_task_history';arguments=@{taskId=87102}}}
        $client.StandardInput.WriteLine(($outside | ConvertTo-Json -Compress -Depth 10))
        $client.StandardInput.Flush()
        $pending=$client.StandardOutput.ReadLineAsync()
        Assert-Lab ($pending.Wait(25000)) 'installed MCP completed the foreign-scope request'
        $reply=$pending.Result | ConvertFrom-Json
        Assert-Lab ($reply.id -eq 84 -and $reply.result.structuredContent.error.code -eq 'not_found') 'installed MCP scope did not reveal the other synthetic matter'
        $result.scope=@{count=$items.Count;kinds=@($items.kind | Sort-Object -Unique);denied=$reply.result.structuredContent.error.code}
    } finally {
        Close-Mcp $client
    }
}
function Test-FreshCreation {
    Click-InstalledGui $gui.Id '^新增取号'
    Start-Sleep -Milliseconds 350
    Set-GuiText '部门 / 团队' '综合业务部' -Choose
    Set-GuiText '输入或选择对接人|对接人' '陈同事' -Choose
    Set-GuiText '输入或选择事项类型|事项类型' '合同审查'
    Set-GuiText '一句话说明|事项标题' '核对履约通知'
    Click-InstalledGui $gui.Id '^保存并取号$'
    Wait-Lab { @( (Invoke-Fixture 'snapshot').tasks | Where-Object title -ceq '核对履约通知' ).Count -eq 1 } 10 'new database did not save the first GUI item'
    Assert-Lab ((Get-Names) -notcontains $reminder) 'creating the first matter did not show the upgrade notice'
}

try {
    Assert-Lab ([Environment]::UserInteractive -and (Get-Process -Id $PID).SessionId -gt 0 -and
        !(Get-Process -Name 'in-line','in-line-cli','in-line-mcp' -ErrorAction SilentlyContinue) -and
        !(Test-Path -LiteralPath (Split-Path -Parent $database)) -and
        !(Test-Path -LiteralPath (Join-Path $env:USERPROFILE '.in-line'))) 'fresh interactive Windows runner'
    [void][IO.Directory]::CreateDirectory($lab)
    if ($proof.history) {
        Install-Exact $proof.history.path 'original'
        $gui = Start-Application 'original-main'
        Exit-FromTray $gui
        $gui = $null
        $result.before = Invoke-Fixture 'seed-history'
        Assert-Lab ($result.before.schema -eq [int]($env:HISTORY.Substring(1))) 'original executable created the historical schema'
    }
    Install-Exact $proof.installer 'candidate'
    foreach ($record in $proof.payload.records) {
        Assert-Lab ((Get-FileHash -LiteralPath (Join-Path $install ($record.name + '.exe'))).Hash -eq $record.sha256) "installed $($record.name) identity"
    }
    $gui = Start-Application 'candidate-main'
    Confirm-Notice ($env:HISTORY -in @('v8','v15')) '01-first-start'
    if ($proof.history) {
        Select-Task $title $note
        $names = @(Get-Names -All)
        $observed = foreach ($label in @($work,$exit,$arrival,$voidNumber,$note,'旧标识残缺，保留退出记录')) {
            [ordered]@{text=$label;count=@($names | Where-Object { $_ -ceq $label }).Count}
        }
        $expected = switch ($env:HISTORY) {
            'v8' { '1,1,1,1,1,0' }
            'v15' { '3,1,2,2,1,1' }
            'v16' { '2,0,1,1,1,0' }
        }
        $result.rendered = @($observed)
        Assert-Lab ((@($observed | ForEach-Object count) -join ',') -ceq $expected) 'native history rendered separate outcomes, exact queue numbers and applicable operation grouping'
        Scroll-Detail
        Describe-ProductControls (Get-ProductWindow $gui.Id) '02-history'
        $result.historyScreenshot = Save-WizardSnapshot (Get-ProductWindow $gui.Id) '02-history'
        Select-Task $otherTitle '委托书已归档'
        Assert-Lab ((Get-Names -All) -notcontains $note) 'switching matters did not show stale history'
        Select-Task $title $note
        Assert-Lab ((Get-Names) -notcontains $reminder) 'switching and reopening matters did not repeat the notice'
        $result.after = Invoke-Fixture 'snapshot'
        Assert-Lab ($result.after.schema -eq 16 -and $result.after.logHash -ceq $result.before.logHash) 'migration and GUI read preserved all original timeline rows'
        foreach ($key in @('tasks','queue','work')) {
            $before = ConvertTo-Json -InputObject $result.before[$key] -Depth 25 -Compress
            $after = ConvertTo-Json -InputObject $result.after[$key] -Depth 25 -Compress
            Assert-Lab ($before -ceq $after) "migration and GUI read preserved $key"
        }
    } else {
        Test-FreshCreation
    }
    Exit-FromTray $gui
    $gui = Start-Application 'candidate-restarted'
    Confirm-Notice $false '03-after-restart'
    Exit-FromTray $gui
    $gui = $null
    Install-Exact $proof.installer 'same-package-cover'
    $gui = Start-Application 'candidate-after-cover'
    Confirm-Notice $false '04-after-cover'
    if ($proof.history) {
        if ($env:HISTORY -eq 'v16') {
            $statisticsBefore = @(Read-GuiStatistics 'statistics-before')
            Select-Task $title $note
            Select-Task $otherTitle '委托书已归档'
            $statisticsAfter = @(Read-GuiStatistics 'statistics-after')
            Assert-Lab (($statisticsBefore -join '|') -ceq ($statisticsAfter -join '|')) 'loading and switching timelines preserved the visible monthly statistics'
        }
        Select-Task $title $note
        Test-CurrentRounds
        if ($env:HISTORY -eq 'v15') { Test-RepeatedRestore }
        if ($env:HISTORY -eq 'v16') { Test-InstalledHistoryScope }
    }
    Exit-FromTray $gui
    $gui = $null
} catch {
    $result.failure = @{message=$_.Exception.Message;stack=$_.ScriptStackTrace}
    if ($gui -and !$gui.HasExited) {
        $window = Get-ProductWindow $gui.Id
        if ($window) {
            try {
                Describe-ProductControls $window 'failure'
                $result.failureScreenshot = Save-WizardSnapshot $window 'failure'
            } catch { $result.captureError = $_.Exception.Message }
        }
    }
    throw
} finally {
    $result | ConvertTo-Json -Depth 40 | Set-Content -LiteralPath "$OutputDirectory/results.json" -Encoding UTF8
    foreach($client in $clients){ Close-Mcp $client }
    if ($gui -and !$gui.HasExited -and $gui.Path -ceq $appPath) {
        $gui.Kill()
        [void]$gui.WaitForExit(10000)
    }
}
