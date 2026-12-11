$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
$OutputEncoding=[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$branch='diagnostics/v050-f5-r1-phase5-ime-20261211'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -ne 'bluntvoice/In-Line' -or
    $env:GITHUB_REF -cne "refs/heads/$branch" -or (git rev-parse HEAD) -cne $env:GITHUB_SHA) {
    throw 'Unauthorized Stage 5 native driver.'
}
$OutputDirectory=Join-Path $env:GITHUB_WORKSPACE 'phase5-evidence'
$proof=Get-Content -LiteralPath "$OutputDirectory/provenance.json" -Raw | ConvertFrom-Json
if($proof.driver -cne $env:GITHUB_SHA -or $proof.candidate -cne 'c88aeecd9d198f409de7a8ca4f77568e847aab62' -or
    $proof.runner -cne $env:RUNNER_ENVIRONMENT -or (Get-FileHash -LiteralPath $proof.installer).Hash -cne $proof.digest){
    throw 'Stage 5 installation proof mismatch.'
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

$lab=Join-Path $env:RUNNER_TEMP ('inline-phase5-'+[guid]::NewGuid().ToString('N'))
$install=Join-Path $lab 'install'
$app=Join-Path $install 'in-line.exe'
$activityDataRoot=Join-Path $env:APPDATA 'in-line'
$checks=[Collections.Generic.List[object]]::new()
$processes=[Collections.Generic.List[object]]::new()
$clients=[Collections.Generic.List[object]]::new()
$result=@{candidate=$proof.candidate;driver=$env:GITHUB_SHA;checks=$checks;processes=$processes;failure=$null;image=$env:ImageVersion}
$mode=$env:PHASE5_NATIVE_CASE
if($mode -cnotin @('ime')){throw 'Unknown Stage 5 native case.'}
$result.mode=$mode
$result.cliCalls=@()
$gui=$null
$primary='复核运输合同回执'
$other='催收测试附件'


function Start-Gui([string]$label){
    $program=Start-LabProgram $app @() $label $lab
    $script:gui=$program
    Wait-Lab {Get-ReadyMainWindow $program.Id} 45 'Actual installed GUI did not load'
    $window=Get-ProductWindow $program.Id
    $window.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState([Windows.Automation.WindowVisualState]::Maximized)
    return $program
}
function Read-Activity([string]$name){
    node "$PSScriptRoot/phase5-text-snapshot.mjs" $name | ConvertFrom-Json -Depth 30 -AsHashtable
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

function Edit-Field([string]$pattern){
    $control=Get-WebControl $gui.Id $pattern 'Edit'
    Focus-VerifiedProduct $gui.Id
    $control.SetFocus()
    Start-Sleep -Milliseconds 200
    if(!$control.Current.HasKeyboardFocus){
        $point=$control.GetClickablePoint()
        $frame=(Get-ProductWindow $gui.Id).Current.BoundingRectangle
        Assert-Lab ($frame.Contains($point)) 'The actual editable control exposes a physical point inside the verified product window.'
        [void][F5WizardNative]::SetPhysicalCursorPos([int]$point.X,[int]$point.Y)
        [F5WizardNative]::mouse_event(0x0002,0,0,0,[UIntPtr]::Zero)
        [F5WizardNative]::mouse_event(0x0004,0,0,0,[UIntPtr]::Zero)
    }
    Wait-Lab {$control.Current.HasKeyboardFocus} 6 ("The actual editable control did not acquire native keyboard focus: "+$pattern)
    $control
}
function Field-Text($node){
    $value=$node.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).Current.Value
    $value.Replace("`r`n","`n").Replace("`r","`n")
}
function Paste-Text([string]$text,[switch]$Replace){
    [Windows.Forms.Clipboard]::SetText($text)
    try {
        if($Replace){[Windows.Forms.SendKeys]::SendWait('^a')}
        [Windows.Forms.SendKeys]::SendWait('^v')
        Start-Sleep -Milliseconds 280
    }finally{[Windows.Forms.Clipboard]::Clear()}
}
function Close-Details {
    Click-InstalledGui $gui.Id '^关闭$'
    Wait-Lab {(Get-Texts) -notcontains '事项时间线'} 12 'The old details panel did not close.'
}
function Restart-LabGui([string]$label){
    $previous=$gui.Id
    Exit-FromTray $gui
    $script:gui=Start-Gui $label
    Assert-Lab ($gui.Id -ne $previous) 'The actual installed GUI restarted under a different process ID.'
    $result.restart=@{previous=$previous;current=$gui.Id}
}
function Open-QueueMatter([string]$title){
    Click-InstalledGui $gui.Id '^待办队列'
    Open-Matter $title
}

function Test-NativeText {
    Add-GuiMatter $primary
    Add-GuiMatter $other
    Open-Matter $primary
    $before=Read-Activity $primary
    Click-InstalledGui $gui.Id '^编辑$'
    $detailPattern='事件详情|事项详情|选填：补充背景'
    $editor=Edit-Field $detailPattern
    Paste-Text '已完成初审 A-02。' -Replace
    Wait-Lab {(Field-Text $editor) -ceq '已完成初审 A-02。'} 6 'The first keyboard paste did not reach the focused native details editor.'
    [Windows.Forms.SendKeys]::SendWait('{ENTER}')
    Wait-Lab {(Field-Text $editor) -ceq "已完成初审 A-02。`n"} 6 'Native Enter did not insert the initial details newline.'
    Paste-Text '待部门确认账期。'
    [Windows.Forms.SendKeys]::SendWait('+{ENTER}{ENTER}')
    Paste-Text '确认后安排签署。'
    $expected="已完成初审 A-02。`n待部门确认账期。`n`n确认后安排签署。"
    Assert-Lab ((Field-Text $editor) -ceq $expected -and (Read-Activity $primary).task.details -ceq $before.task.details) 'Real Enter and Shift+Enter insert newlines without a save.'
    [void](Save-WizardSnapshot (Get-ProductWindow $gui.Id) 'details-before-save')
    $pasted="`r`n$($expected.Replace("`n","`r`n"))`n<b>**样例**</b>`r`n"
    $editor=Edit-Field $detailPattern
    Paste-Text $pasted -Replace
    $detail=$pasted.Replace("`r`n","`n")
    Assert-Lab ((Field-Text $editor) -ceq $detail) 'Mixed clipboard line endings reached the real details textarea.'
    Click-InstalledGui $gui.Id '^保存修改$'
    Wait-Lab {(Read-Activity $primary).task.details -ceq $detail} 15 'Details explicit save did not retain exact multiline content.'
    Open-QueueMatter $primary
    Click-InstalledGui $gui.Id '^编辑$'
    $editor=Edit-Field $detailPattern
    Assert-Lab ((Field-Text $editor) -ceq $detail) 'Reopened editor retained the actual saved details and blank lines.'
    Paste-Text '补充附件编号。'
    $detail=(Field-Text $editor)
    Click-InstalledGui $gui.Id '^保存修改$'
    Wait-Lab {(Read-Activity $primary).task.details -ceq $detail} 15 'Edited details did not preserve the exact value.'
    Open-QueueMatter $primary

    $composePattern='^补充一条普通处理备注$'
    $noteField=Edit-Field $composePattern
    Paste-Text '已与业务部门沟通。' -Replace
    Wait-Lab {(Field-Text $noteField) -ceq '已与业务部门沟通。'} 6 'The first keyboard paste did not reach the focused native note editor.'
    [Windows.Forms.SendKeys]::SendWait('{ENTER}{ENTER}')
    Paste-Text '对方预计明日反馈。'
    [Windows.Forms.SendKeys]::SendWait('+{ENTER}')
    Paste-Text '届时继续跟进。'
    $draft="已与业务部门沟通。`n`n对方预计明日反馈。`n届时继续跟进。"
    Assert-Lab ((Field-Text $noteField) -ceq $draft -and (Read-Activity $primary).notes.Count -eq 0) 'Real Enter and Shift+Enter in new note compose preserve blank lines without adding records.'
    [void](Save-WizardSnapshot (Get-ProductWindow $gui.Id) 'note-before-add')
    Paste-Text "`r`n<b>**原文**</b>`r`n`r`nhttps://example.invalid/attachment`n"
    $note=(Field-Text $noteField)
    Assert-Lab ($note -ceq "$draft`n<b>**原文**</b>`n`nhttps://example.invalid/attachment`n") 'Mixed pasted note is literal and preserves the blank line.'
    Click-InstalledGui $gui.Id '^添加$'
    Wait-Lab {
        $data=Read-Activity $primary
        $data.notes.Count -eq 1 -and $data.notes[0].content -ceq $note
    } 15 'One Add did not produce exactly one note with the saved draft.'
    $empty=Get-WebControl $gui.Id $composePattern 'Edit'
    Assert-Lab ((Field-Text $empty) -ceq '') 'Add cleared the submitted note draft.'
    $original=(Read-Activity $primary).notes[0]
    Take-GuiEvidence 'notes-literal-lines'
    $anchor=Get-WebControl $gui.Id '^已与业务部门沟通。' 'Text'
    $walker=[Windows.Automation.TreeWalker]::ControlViewWalker
    $editButton=$null
    for($steps=0;$anchor -and $steps -lt 7 -and !$editButton;$steps++){
        $editButtons=@($anchor.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition) |
            Where-Object {$_.Current.Name -ceq '编辑' -and $_.Current.ControlType.ProgrammaticName -ceq 'ControlType.Button'})
        if($editButtons.Count -eq 1){$editButton=$editButtons[0]}else{$anchor=$walker.GetParent($anchor)}
    }
    Invoke-LabControl $editButton
    $edit=Edit-Field '^编辑普通处理备注$'
    Assert-Lab ((Field-Text $edit) -ceq $note) 'Existing note editor reopened the exact multiline value.'
    Paste-Text "$note`r`n复核 AB-7。" -Replace
    $updated=(Field-Text $edit)
    Click-InstalledGui $gui.Id '^保存$'
    Wait-Lab {
        $data=Read-Activity $primary
        $data.notes.Count -eq 1 -and $data.notes[0].id -eq $original.id -and $data.notes[0].created_at -ceq $original.created_at -and
            $data.notes[0].content -ceq $updated
    } 15 'Updating an existing note did not retain its original identity, time and line structure.'

    $nearLimit=('核'*1997)+"`n`n备"
    $composer=Edit-Field $composePattern
    Paste-Text ($nearLimit+'超') -Replace
    Assert-Lab ((Field-Text $composer) -ceq $nearLimit -and (Get-Texts) -contains '已达到 2000 个字符上限') 'Native composer retained the exact accepted 2000 characters and surfaced the limit.'
    $result.longEditorHeight=$composer.Current.BoundingRectangle.Height
    Assert-Lab ($result.longEditorHeight -le 170) 'The 2000-character native note editor stays bounded.'
    Click-InstalledGui $gui.Id '^添加$'
    Wait-Lab {(Read-Activity $primary).notes.Count -eq 2} 15 'A valid exact-limit note did not add once.'
    $result.afterEdit=Read-Activity $primary
    Assert-Lab ($result.afterEdit.notes[1].content -ceq $nearLimit -and $result.afterEdit.task.details -ceq $detail) 'The original details and exact-limit note survived the actual GUI save.'
    Open-QueueMatter $other
    Assert-Lab ((Read-Activity $other).notes.Count -eq 0) 'Switching matters did not copy or add notes.'
    Open-QueueMatter $primary
    Take-GuiEvidence 'native-notes-after-switch'
    Restart-LabGui 'text-restart'
    Open-QueueMatter $primary
    $result.afterRestart=Read-Activity $primary
    Assert-Lab ((ConvertTo-Json $result.afterRestart -Depth 14 -Compress) -ceq (ConvertTo-Json $result.afterEdit -Depth 14 -Compress)) 'Every synthetic text value and record ID survived normal exit and restart.'
    Take-GuiEvidence 'native-notes-after-restart'
}

function Test-NativeRestore {
    Click-InstalledGui $gui.Id '^软件设置$'
    Click-InstalledGui $gui.Id '^立即备份$'
    $folder=Join-Path $activityDataRoot 'backups'
    Wait-Lab {
        $files=@(Get-ChildItem -LiteralPath $folder -File -Filter '*-manual.db' -ErrorAction SilentlyContinue)
        if($files.Count -ne 1){return $false}
        try{
            $file=[IO.File]::Open($files[0].FullName,'Open','Read','Read')
            try{$sha=(Get-FileHash -InputStream $file).Hash}finally{$file.Dispose()}
            if($sha -cmatch '^[0-9A-F]{64}$'){
                $script:sealedMultilineBackup=@{file=$files[0];hash=$sha}
                return $true
            }
        }catch [IO.IOException]{return $false}
        return $false
    } 16 'The manually created native text backup did not finish writing.'
    Exit-FromTray $gui
    $script:gui=$null
    $frozen=Join-Path $lab 'source-db'
    $originalRoot=[IO.Path]::GetFullPath($activityDataRoot)
    Assert-Lab ((Get-Item -LiteralPath $originalRoot).FullName -ieq $originalRoot -and
        !((Get-Item -LiteralPath $originalRoot).Attributes -band [IO.FileAttributes]::ReparsePoint) -and
        !(Test-Path -LiteralPath $frozen) -and
        !(Get-Process -Name 'in-line','in-line-cli','in-line-mcp' -ErrorAction SilentlyContinue)) 'Verified that only the stopped isolated synthetic database will be preserved.'
    [void][IO.Directory]::CreateDirectory($frozen)
    foreach($name in 'inline.db','inline.db-wal','inline.db-shm'){
        $from=Join-Path $originalRoot $name
        if(!(Test-Path -LiteralPath $from -PathType Leaf)){continue}
        $owned=Get-Item -LiteralPath $from
        Assert-Lab ($owned.FullName -ieq $from -and !($owned.Attributes -band [IO.FileAttributes]::ReparsePoint)) "Verified original synthetic component $name."
        $before=(Get-FileHash -LiteralPath $from).Hash
        $to=Join-Path $frozen $name
        Move-Item -LiteralPath $from -Destination $to
        Assert-Lab ((Get-FileHash -LiteralPath $to).Hash -ceq $before) "Preserved synthetic component $name byte-for-byte."
    }
    $script:gui=Start-Gui 'different-database'
    Assert-Lab ($null -eq (Read-Activity $primary).task) 'The restore target is an actual fresh synthetic database.'
    Click-InstalledGui $gui.Id '^软件设置$'
    Restore-GuiBackup $sealedMultilineBackup.file.Name
    $result.restored=Read-Activity $primary
    $result.backupDigest=$sealedMultilineBackup.hash
    Assert-Lab ((Get-FileHash -LiteralPath $sealedMultilineBackup.file.FullName).Hash -ceq $sealedMultilineBackup.hash) 'Source native backup digest remained identical.'
    Assert-Lab ($result.restored.task.details -ceq $result.afterEdit.task.details -and
        $result.restored.notes.Count -eq 2 -and
        $result.restored.notes[0].content -ceq $result.afterEdit.notes[0].content -and
        $result.restored.notes[1].content -ceq $result.afterEdit.notes[1].content) 'The actual restore preserved exact paragraphs and both note records.'
    Open-QueueMatter $primary
    Take-GuiEvidence 'native-notes-after-cross-database-restore'
}

function Test-ExistingKeyboard {
    Focus-VerifiedProduct $gui.Id
    [Windows.Forms.SendKeys]::SendWait('%i')
    Wait-Lab {
        $script:quickAddWindow=Window-List|Where-Object {$_.Current.ProcessId -eq $gui.Id -and
            $_.Current.Name -ceq '新增取号｜In Line' -and !$_.Current.IsOffscreen}|Select-Object -First 1
        $null -ne $quickAddWindow
    } 12 'The original Alt+I shortcut did not open the installed GUI quick-add window.'
    [void](Save-WizardSnapshot $quickAddWindow 'existing-alt-i-shortcut')
    $quickAddWindow.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()
    Wait-Lab {
        @(Window-List|Where-Object {$_.Current.ProcessId -eq $gui.Id -and $_.Current.Name -ceq '新增取号｜In Line' -and !$_.Current.IsOffscreen}).Count -eq 0
    } 10 'The original quick-add window did not close.'
    Click-InstalledGui $gui.Id '^新增取号'
    Set-GuiText '部门 / 团队' '海运业务部' -Choose
    Set-GuiText '输入或选择对接人|对接人' '陈同事' -Choose
    Set-GuiText '输入或选择事项类型|事项类型' '合同审查'
    $title='回归单行回车保存'
    Set-GuiText '一句话说明|事项标题' $title
    $deadline=Edit-Field '^要求完成时间'
    [Windows.Forms.SendKeys]::SendWait('{ENTER}')
    Start-Sleep -Milliseconds 500
    Assert-Lab ($null -eq (Read-Activity $title).task -and (Get-Texts) -contains '事件详情') 'Enter in the existing deadline control did not submit the task form.'
    [void](Edit-Field '^事项标题')
    [Windows.Forms.SendKeys]::SendWait('{ENTER}')
    Wait-Lab {$null -ne (Read-Activity $title).task} 15 'The existing single-line Enter-to-save behavior was lost.'
    $result.existingKeyboard=@{shortcut=$true;deadlineStayed=$true;titleSaved=$true}
}

function New-LabAuth($state,[string]$profileLabel,[string]$kind,[bool]$full,[bool]$write) {
    $token=[Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(32)).ToLowerInvariant()
    $id=[Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(32)).ToLowerInvariant()
    $digest=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($token))).ToLowerInvariant()
    $state.clients+=@(@{id=$id;name=$profileLabel;kind=$kind;tokenHash=$digest;revoked=$false;
        permissions=@{regularRead=$true;fullRead=$full;write=$write};scope=@{departments=@('海运业务部');taskTypes=$null}})
    @{clientId=$id;token=$token}
}
function Seal-LabJson($item,[string]$path){
    $bytes=[Text.Encoding]::UTF8.GetBytes(($item|ConvertTo-Json -Depth 28 -Compress))
    try{[IO.File]::WriteAllBytes($path,[Security.Cryptography.ProtectedData]::Protect($bytes,$null,[Security.Cryptography.DataProtectionScope]::CurrentUser))}
    finally{[Array]::Clear($bytes)}
}
function Seed-ProtocolFixtures {
    Add-Type -AssemblyName System.Security.Cryptography.ProtectedData
    $root=Join-Path $env:USERPROFILE '.in-line/mcp-security'
    $auth=Join-Path $root 'authorization.dpapi'
    Wait-Lab {Test-Path -LiteralPath $auth -PathType Leaf} 15 'Initial verified GUI did not create a synthetic authorization store.'
    $id=[Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $scope=[Security.Cryptography.DataProtectionScope]::CurrentUser
    $bytes=[Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($auth),$null,$scope)
    try{
        $state=[Text.Encoding]::UTF8.GetString($bytes)|ConvertFrom-Json -AsHashtable
        Assert-Lab ($state.clients.Count -eq 0 -and $state.sid -ceq $id -and
            !((Get-Item -LiteralPath $root).Attributes -band [IO.FileAttributes]::ReparsePoint)) 'The isolated protocol state is empty and owned by the ephemeral runner.'
        $state.groups=@{regularRead=$true;fullRead=$true;write=$true}
        $full=New-LabAuth $state '合成 MCP 完整读取' 'codex' $true $true
        $basic=New-LabAuth $state '合成 MCP 常规读取' 'codex' $false $false
        $state.revision++
        Seal-LabJson $state $auth
    }finally{[Array]::Clear($bytes)}
    @{full=$full;basic=$basic}
}
function Open-Mcp($grant,[int]$rpc) {
    $session=Probe-Mcp (Join-Path $install 'in-line-mcp.exe') $rpc $grant
    $session.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
    $session.StandardInput.Flush()
    $session
}
function Run-LabCli([string[]]$arguments,[hashtable]$body=$null){
    $path=Join-Path $install 'in-line-cli.exe'
    $cliArguments=@($arguments)+@('--profile',$cliProfile,'--format','json')
    if($body){
        $jsonPath=Join-Path $lab ("cli-input-"+[guid]::NewGuid().ToString('N')+".json")
        $body|ConvertTo-Json -Depth 16 -Compress|Set-Content -LiteralPath $jsonPath -Encoding UTF8
        $cliArguments+=@('--execute','--input',$jsonPath)
    }
    $PSNativeCommandUseErrorActionPreference=$false
    $raw=@(& $path @cliArguments)
    $code=$LASTEXITCODE
    $receipt=$raw|ConvertFrom-Json -Depth 25 -AsHashtable
    $result.cliCalls+=@(@{command=$arguments;exitCode=$code;status=$receipt.status;errorCode=$receipt.error.code;message=$receipt.error.message})
    Assert-Lab ($code -eq 0 -and $raw.Count -eq 1 -and $receipt.apiVersion -eq 1 -and $receipt.status -eq 'ok') 'Actual isolated CLI returned its successful versioned JSON envelope.'
    $receipt.data
}
function Select-NativeCheckbox([string]$name){
    $checkbox=Get-WebControl $gui.Id $name 'CheckBox'
    $toggle=$checkbox.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
    if($toggle.Current.ToggleState -ne [Windows.Automation.ToggleState]::On){$toggle.Toggle()}
    Wait-Lab {$toggle.Current.ToggleState -eq [Windows.Automation.ToggleState]::On} 8 'A required synthetic CLI scope control did not settle.'
}
function Import-ActualCli {
    Click-InstalledGui $gui.Id '^软件设置$'
    Click-InstalledGui $gui.Id '^连接 AI$'
    $chooser=Get-WebControl $gui.Id '^客户端$' 'ComboBox'
    Focus-VerifiedProduct $gui.Id
    $chooser.SetFocus()
    [Windows.Forms.SendKeys]::SendWait('{END}')
    Wait-Lab {
        $active=Get-WebControl $gui.Id '^客户端$' 'ComboBox'
        $value=$null
        if($active.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern,[ref]$value) -and
            $value.Current.Value -match '^PowerShell（CLI'){return $true}
        $selection=$null
        if(!$active.TryGetCurrentPattern([Windows.Automation.SelectionPattern]::Pattern,[ref]$selection)){return $false}
        @($selection.GetCurrentSelection()|Where-Object {$_.Current.Name -match '^PowerShell（CLI'}).Count -eq 1
    } 10 'PowerShell CLI was not selected in the actual native authorization control.'
    Select-NativeCheckbox '^完整读取$'
    Select-NativeCheckbox '^日常写入$'
    Select-NativeCheckbox '^我了解完整读取'
    Click-InstalledGui $gui.Id '^限制部门或事项类型（可选）$'
    Set-GuiText '^部门范围' '海运业务部'
    $result.sensitiveCliDialog=$true
    try{
        Click-InstalledGui $gui.Id '^授权并复制接入提示词$'
        $prompt=Get-WebControl $gui.Id '^接入提示词$' 'Edit'
        $text=Field-Text $prompt
        $cliPath=Join-Path $install 'in-line-cli.exe'
        $command=[regex]::Match($text,"(?m)^& '([^']+)' client import --package ([a-zA-Z0-9_-]+) --format json$")
        $issuedPath=$command.Groups[1].Value
        if($issuedPath.StartsWith('\\?\')){$issuedPath=$issuedPath.Substring(4)}
        Assert-Lab ($command.Success -and [IO.Path]::GetFullPath($issuedPath) -ieq $cliPath) 'The native GUI offered a single-use import using the verified installed CLI.'
        $package=$command.Groups[2].Value
    }finally{
        [Windows.Forms.Clipboard]::Clear()
        Click-InstalledGui $gui.Id '^关闭接入窗口$'
        $result.sensitiveCliDialog=$false
    }
    $PSNativeCommandUseErrorActionPreference=$false
    $raw=@(& $cliPath client import --package $package --format json)
    $exitCode=$LASTEXITCODE
    $import=$raw|ConvertFrom-Json -AsHashtable
    $result.cliImport=@{exit=$exitCode;verified=$import.data.cliConnectionVerified;client=$import.data.selectedClient;error=$import.error.code}
    Assert-Lab ($exitCode -eq 0 -and $raw.Count -eq 1 -and $import.data.cliConnectionVerified -eq $true -and
        $import.data.currentMcpSessionVerified -eq $false -and $import.data.profileName -cmatch '^[a-z][a-z0-9_-]{0,47}$') 'Actual installed CLI imported its explicitly scoped GUI-issued synthetic identity.'
    $script:cliProfile=$import.data.profileName
}
function Test-NativeProtocols {
    Exit-FromTray $gui
    $script:gui=$null
    $grants=Seed-ProtocolFixtures
    $script:gui=Start-Gui 'synthetic-protocol-host'
    Add-GuiMatter $primary
    Open-Matter $primary
    $edit=Edit-Field '^补充一条普通处理备注$'
    Paste-Text "GUI 私有备注`r`n`r`n第 2 段" -Replace
    Click-InstalledGui $gui.Id '^添加$'
    Wait-Lab {(Read-Activity $primary).notes.Count -eq 1} 12 'Protocol fixture note did not save.'
    $id=[long](Read-Activity $primary).task.id
    $full=Open-Mcp $grants.full 51
    $basic=Open-Mcp $grants.basic 61
    $intent=@{summary='隔离合成文本读写';explicitUserRequest=$true;confirmedRealWork=$true;replaceWholeText=$true}
    $fields=@('id','details','fieldVersions','taskVersion')
    $query=@{filters=@{ids=@($id)};projection=$fields;limit=5}
    $row=(Invoke-McpTool $full 52 'query_tasks' $query).items[0]
    $mcpDetail="`nMCP 合成核查。`n`n第二段 A-6。`n"
    $mcpWrite=Invoke-McpTool $full 53 'mutate_task' @{
        action='patch';target=@{taskId=$id};patch=@{details=$mcpDetail.Replace("`n","`r`n")};
        fieldBase=@{details=@{value=$row.details;version=$row.fieldVersions.details}};
        idempotencyKey='phase5-mcp-detail';reason='合成验收';intent=$intent
    }
    $recorded=(Invoke-McpTool $full 54 'query_tasks' $query).items[0]
    Assert-Lab ($mcpWrite.commitStatus -ceq 'committed' -and $recorded.details -ceq $mcpDetail) 'Actual MCP write and full projection retained exact multiline details.'
    $mcpWork="`nMCP 已核查。`n`n保留原段。`n"
    $work=Invoke-McpTool $full 55 'mutate_task' @{
        action='recordWorkEvent';target=@{taskId=$id};taskVersion=$recorded.taskVersion;resultStatus='processed';
        handledAt=[DateTimeOffset]::Now.ToString('o');note=$mcpWork;syncStatus=$false;idempotencyKey='phase5-mcp-work';
        reason='合成验收';intent=$intent
    }
    $rich=Invoke-McpTool $full 56 'query_task_history' @{taskId=$id;kinds=@('work','log');limit=15}
    $redacted=Invoke-McpTool $basic 62 'query_task_history' @{taskId=$id;limit=15}
    Assert-Lab ($work.commitStatus -ceq 'committed' -and $rich.items.text -ccontains $mcpWork -and
        $rich.items.text -ccontains "GUI 私有备注`n`n第 2 段" -and
        @($redacted.items|Where-Object {$null -ne $_.text -or $_.kind -ceq 'log'}).Count -eq 0) 'Actual MCP history kept authorized multiline text and preserved regular-read redaction.'
    $result.mcp=@{detail=$recorded.details;fullHistory=$rich.items;regularHistory=$redacted.items}
    foreach($process in @($full,$basic)){Close-Mcp $process}
    Import-ActualCli
    $current=(Run-LabCli @('task','get',"$id",'--projection','id,details,fieldVersions,taskVersion')).items[0]
    $cliDetail="`nCLI 已审阅 B-02。`n`n待发送确认。`n"
    [void](Run-LabCli @('task','update',"$id") @{
        patch=@{details=$cliDetail};fieldBase=@{details=@{value=$current.details;version=$current.fieldVersions.details}};
        idempotencyKey='phase5-cli-detail';reason='合成验收';intent=$intent
    })
    $cliRead=(Run-LabCli @('task','get',"$id",'--projection','id,details,taskVersion')).items[0]
    Assert-Lab ($cliRead.details -ceq $cliDetail) 'Actual CLI write and read retained exact multiline details.'
    $cliWork="`nCLI 已核对。`n`n保留原段。`n"
    [void](Run-LabCli @('work','record',"$id") @{
        taskVersion=$cliRead.taskVersion;resultStatus='processed';handledAt=[DateTimeOffset]::Now.ToString('o');
        note=$cliWork;syncStatus=$false;idempotencyKey='phase5-cli-work';reason='合成验收';intent=$intent
    })
    $cliHistory=Run-LabCli @('task','history',"$id",'--kinds','work,log')
    Assert-Lab ($cliHistory.items.text -ccontains $cliWork -and (Read-Activity $primary).work.note -ccontains $cliWork) 'Actual CLI write, history, and persisted activity preserved multiline notes.'
    $result.cli=@{detail=$cliRead.details;history=$cliHistory.items}
}

function Get-LabKeyboardLanguage{
    $handle=[IntPtr](Get-ProductWindow $gui.Id).Current.NativeWindowHandle
    [uint32]$owner=0
    $thread=[F5WizardNative]::GetWindowThreadProcessId($handle,[ref]$owner)
    if($owner -ne $gui.Id){throw 'The keyboard layout probe lost the original app owner.'}
    ([NativeTextInput]::GetKeyboardLayout($thread).ToInt64() -band 0xffff)
}
function Test-Composition($control,[string]$label){
    $control.SetFocus()
    Focus-VerifiedProduct $gui.Id
    Wait-Lab {$control.Current.HasKeyboardFocus} 6 'The native input target lost focus before composition.'
    $layoutBefore=Get-LabKeyboardLanguage
    $processWindow=[IntPtr](Get-ProductWindow $gui.Id).Current.NativeWindowHandle
    $activation=[NativeTextInput]::ActivatePinyin()
    if((Get-LabKeyboardLanguage) -ne 0x0804){
        $layout=[NativeTextInput]::LoadKeyboardLayout('00000804',0)
        if($layout -ne [IntPtr]::Zero){
            [void][F5WizardNative]::PostMessage($processWindow,0x0050,[IntPtr]::Zero,$layout)
            Start-Sleep -Milliseconds 600
            $activation=[NativeTextInput]::ActivatePinyin()
        }
    }
    $layoutAfter=Get-LabKeyboardLanguage
    [Windows.Forms.SendKeys]::SendWait('nihao')
    Start-Sleep -Milliseconds 600
    $candidate=Save-WizardSnapshot (Get-ProductWindow $gui.Id) "$label-ime-candidate"
    [Windows.Forms.SendKeys]::SendWait('{ENTER}')
    Start-Sleep -Milliseconds 330
    $committed=Field-Text $control
    $result[$label]=@{candidate=$candidate;layoutBefore=$layoutBefore;layoutAfter=$layoutAfter;
        activation=$activation;afterFirstEnter=$committed}
    Assert-Lab ($committed -and !$committed.Contains("`n")) 'The first Enter while using genuine Chinese IME did not insert a newline or submit.'
    [Windows.Forms.SendKeys]::SendWait('{ENTER}')
    Start-Sleep -Milliseconds 300
    $second=Field-Text $control
    Assert-Lab ($second -ceq "$committed`n") 'The next Enter after composition inserted the normal textarea newline.'
    [Windows.Forms.SendKeys]::SendWait('nihao')
    Start-Sleep -Milliseconds 400
    [Windows.Forms.SendKeys]::SendWait(' ')
    Start-Sleep -Milliseconds 360
    $chosen=Field-Text $control
    Assert-Lab ($chosen.StartsWith($second) -and $chosen.Substring($second.Length) -match '[\p{IsCJKUnifiedIdeographs}]') 'The actual Microsoft Pinyin candidate selection entered new Chinese text.'
    $result[$label].afterSecondEnter=$second
    $result[$label].afterCandidateSelection=$chosen
    $result[$label].language=Get-LabKeyboardLanguage
    [void](Save-WizardSnapshot (Get-ProductWindow $gui.Id) "$label-ime-committed")
}
function Test-NativeIME {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class NativeTextInput {
    [DllImport("user32.dll")] public static extern IntPtr GetKeyboardLayout(uint thread);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    public static extern IntPtr LoadKeyboardLayout(string id, uint flags);

    [ComImport, Guid("71c6e74c-0f28-11d8-a82a-00065b84435c"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface InputProfileManager {
        [PreserveSig] int ActivateProfile(uint type, ushort language, ref Guid service, ref Guid profile, IntPtr layout, uint flags);
    }
    public static int ActivatePinyin() {
        object manager = Activator.CreateInstance(Type.GetTypeFromCLSID(new Guid("33c53a50-f456-4884-b049-85fd643ecfed")));
        try {
            Guid service = new Guid("81d4e9c9-1d3b-41bc-9e6c-4b40bf79e35e");
            Guid profile = new Guid("fa550b04-5ad7-411f-a5ac-ca038ec515d7");
            return ((InputProfileManager)manager).ActivateProfile(1, 0x0804, ref service, ref profile, IntPtr.Zero, 0x20000004);
        } finally {
            Marshal.FinalReleaseComObject(manager);
        }
    }
}
'@
    Add-GuiMatter $primary
    Open-Matter $primary
    Click-InstalledGui $gui.Id '^编辑$'
    $detail=Edit-Field '事件详情|事项详情|选填：补充背景'
    Test-Composition $detail 'details'
    Assert-Lab ((Read-Activity $primary).task.details -ceq '') 'Native console and database still show no automatic details save after composition.'
    Click-InstalledGui $gui.Id '^保存修改$'
    Wait-Lab {(Read-Activity $primary).task.details -ceq $result.details.afterCandidateSelection} 15 'The existing save action did not persist the actually composed details.'
    Open-QueueMatter $primary
    $note=Edit-Field '^补充一条普通处理备注$'
    Test-Composition $note 'note'
    Assert-Lab ((Read-Activity $primary).notes.Count -eq 0) 'Native composition and newline did not add a note before its button.'
    Click-InstalledGui $gui.Id '^添加$'
    Wait-Lab {(Read-Activity $primary).notes.Count -eq 1 -and (Read-Activity $primary).notes[0].content -ceq $result.note.afterCandidateSelection} 15 'The actual Add action did not preserve the composed note.'
}

function Invoke-LabLanguageFixture([string]$operation){
    $winPs=Join-Path $env:WINDIR 'System32/WindowsPowerShell/v1.0/powershell.exe'
    & $winPs -NoProfile -NonInteractive -File (Join-Path $PSScriptRoot 'phase5-ime-language.ps1') -Operation $operation
}

try{
    Assert-Lab ([Environment]::UserInteractive -and (Get-Process -Id $PID).SessionId -gt 0 -and
        @(Get-Process -Name 'in-line','in-line-cli','in-line-mcp' -ErrorAction SilentlyContinue).Count -eq 0) 'Fresh interactive Windows runner with no existing In Line processes.'
    [void][IO.Directory]::CreateDirectory($lab)
    $wizard=Start-LabProgram $proof.installer @('/S',"/D=$install") 'install' $lab
    Assert-Lab ($wizard.WaitForExit(120000) -and $wizard.ExitCode -eq 0) 'Verified native candidate installer completed.'
    foreach($record in $proof.payload.records){
        Assert-Lab ((Get-FileHash -LiteralPath (Join-Path $install ($record.name+'.exe'))).Hash -eq $record.sha256) "Actual installed identity for $($record.name)."
    }
    if($mode -ceq 'ime'){
        Invoke-LabLanguageFixture 'Enable'
        if(!(Get-Process -Name ctfmon -ErrorAction SilentlyContinue|Where-Object SessionId -eq (Get-Process -Id $PID).SessionId)){
            Start-Process (Join-Path $env:WINDIR 'System32/ctfmon.exe') -WindowStyle Hidden
        }
        $result.inputLanguages=Get-Content -LiteralPath "$OutputDirectory/ime-active-languages.json" -Raw|ConvertFrom-Json
        Assert-Lab (@($result.inputLanguages.tips|Where-Object {$_ -match '^0804:\{81D4E9C9-'}).Count -gt 0) 'The runner default was set to real Microsoft Pinyin before first launch of the actual installed app.'
    }
    $gui=Start-Gui 'initial'
    switch($mode){
        'text' {Test-NativeText;Test-NativeRestore;Test-ExistingKeyboard}
        'ime' {Test-NativeIME}
        'protocol' {Test-NativeProtocols}
    }
    Exit-FromTray $gui
    $gui=$null
}catch{
    $result.failure=@{message=$_.Exception.Message;stack=$_.ScriptStackTrace}
    if($gui -and !$gui.HasExited -and !$result.sensitiveCliDialog){
        try{Describe-ProductControls (Get-ProductWindow $gui.Id) 'failure';$result.failureScreen=Save-WizardSnapshot (Get-ProductWindow $gui.Id) 'failure'}catch{}
    }
    throw
}finally{
    $result|ConvertTo-Json -Depth 32|Set-Content -LiteralPath "$OutputDirectory/results.json" -Encoding UTF8
    foreach($client in $clients){Close-Mcp $client}
    if($gui -and !$gui.HasExited -and $gui.Path -ceq $app){$gui.Kill();[void]$gui.WaitForExit(10000)}
    if($mode -ceq 'ime'){Invoke-LabLanguageFixture 'Restore'}
}
