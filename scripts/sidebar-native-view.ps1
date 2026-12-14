$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
$OutputEncoding=[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$branch='diagnostics/v050-f5-r1-sidebar-20261211'
$candidate='3d77abb37cbf75e690d630a731da5707da23e4f0'
if($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -cne 'bluntvoice/In-Line' -or
    $env:GITHUB_REF -cne "refs/heads/$branch" -or (git rev-parse HEAD) -cne $env:GITHUB_SHA -or
    ![Environment]::UserInteractive -or (Get-Process -Id $PID).SessionId -lt 1){
    throw 'Sidebar acceptance requires the authorized hosted Windows interactive job.'
}
$OutputDirectory=Join-Path $env:GITHUB_WORKSPACE 'sidebar-evidence'
$proof=Get-Content -LiteralPath "$OutputDirectory/provenance.json" -Raw|ConvertFrom-Json
if($proof.candidate -cne $candidate -or $proof.driver -cne $env:GITHUB_SHA -or
    (Get-FileHash -LiteralPath $proof.installer).Hash -cne $proof.digest){
    throw 'Sidebar acceptance proof differs.'
}
$tokens=$null;$errors=$null
$source=[Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot 'test-f5-native-nsis.ps1'),[ref]$tokens,[ref]$errors)
if($errors){throw 'Existing native helper syntax differs.'}
$helpers=@('Assert-Lab','Start-LabProgram','Wait-Lab','Window-List','Get-ProductWindow','Get-ReadyMainWindow','Get-WebControl',
    'Invoke-LabControl','Focus-VerifiedProduct','Click-InstalledGui','Describe-ProductControls','Find-TrayControl','Find-ProductQuitMenu',
    'Exit-FromTray','Save-WizardSnapshot')
$bootstrap=foreach($statement in $source.EndBlock.Statements){
    if($statement -is [Management.Automation.Language.FunctionDefinitionAst] -and $statement.Name -cin $helpers){
        $statement.Extent.Text
    }elseif($statement -is [Management.Automation.Language.PipelineAst] -and $statement.PipelineElements.Count -eq 1 -and
        $statement.PipelineElements[0] -is [Management.Automation.Language.CommandAst] -and
        $statement.PipelineElements[0].GetCommandName() -ceq 'Add-Type'){
        $statement.Extent.Text
    }
}
if(@($bootstrap).Count -ne $helpers.Count+2){throw 'Existing native helper definitions differ.'}
. ([scriptblock]::Create($bootstrap -join [Environment]::NewLine))
$checks=[Collections.Generic.List[object]]::new()
$processes=[Collections.Generic.List[object]]::new()
$lab=Join-Path $env:RUNNER_TEMP ('inline-sidebar-'+[guid]::NewGuid().ToString('N'))
$install=Join-Path $lab 'install'
$app=Join-Path $install 'in-line.exe'
$result=@{candidate=$candidate;driver=$env:GITHUB_SHA;checks=$checks;processes=$processes;failure=$null;image=$env:ImageVersion}
$gui=$null

function Start-SidebarGui([string]$label){
    $program=Start-LabProgram $app @() $label $lab
    $script:gui=$program
    Wait-Lab {Get-ReadyMainWindow $program.Id} 45 'Installed app did not display the native sidebar.'
    $window=Get-ProductWindow $program.Id
    $window.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState([Windows.Automation.WindowVisualState]::Maximized)
    Start-Sleep -Milliseconds 350
    $program
}
function Fill-SyntheticEditor([string]$name,[string]$value,[switch]$Choose){
    $root=Get-ProductWindow $gui.Id
    $field=$root.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition) |
        Where-Object {$_.Current.IsEnabled -and $_.Current.Name -match $name -and $_.Current.ControlType.ProgrammaticName -in 'ControlType.Edit','ControlType.ComboBox'} |
        Select-Object -First 1
    Assert-Lab ($null -ne $field) "Found synthetic fixture field $name."
    Focus-VerifiedProduct $gui.Id
    $field.SetFocus()
    [Windows.Forms.Clipboard]::SetText($value)
    try{
        [Windows.Forms.SendKeys]::SendWait('^a')
        [Windows.Forms.SendKeys]::SendWait('^v')
        Start-Sleep -Milliseconds 350
        if($Choose){[Windows.Forms.SendKeys]::SendWait('{ENTER}');Start-Sleep -Milliseconds 200}
    }finally{[Windows.Forms.Clipboard]::Clear()}
}
function Create-Anchor {
    Click-InstalledGui $gui.Id '^新增取号'
    Fill-SyntheticEditor '部门 / 团队' '海运业务部' -Choose
    Fill-SyntheticEditor '输入或选择对接人|对接人' '陈同事' -Choose
    Fill-SyntheticEditor '输入或选择事项类型|事项类型' '合同审查'
    Fill-SyntheticEditor '一句话说明|事项标题' '核对合成侧栏样本'
    Click-InstalledGui $gui.Id '^保存并取号$'
    [void](Get-WebControl $gui.Id '^核对合成侧栏样本$' 'DataItem')
}
function Read-Label([string]$label){
    $button=Get-WebControl $gui.Id ('^'+[regex]::Escape($label)) 'Button'
    $descendants=@($button.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition) |
        Where-Object {!$_.Current.IsOffscreen -and $_.Current.ControlType.ProgrammaticName -ceq 'ControlType.Text'} |
        ForEach-Object {@{name=$_.Current.Name;x=$_.Current.BoundingRectangle.X;y=$_.Current.BoundingRectangle.Y;
            width=$_.Current.BoundingRectangle.Width;height=$_.Current.BoundingRectangle.Height}})
    $rect=$button.Current.BoundingRectangle
    @{name=$button.Current.Name;width=$rect.Width;height=$rect.Height;left=$rect.Left;right=$rect.Right;items=$descendants}
}
function Record-View([string]$name){
    Focus-VerifiedProduct $gui.Id
    $window=Get-ProductWindow $gui.Id
    Describe-ProductControls $window $name
    $screen=Save-WizardSnapshot $window $name
    @{screen=$screen;queue=(Read-Label '待办队列');deferred=(Read-Label '暂缓事项');archive=(Read-Label '历史归档')}
}
function Set-SyntheticVolume([string]$mode){
    Assert-Lab (!(Get-Process -Name 'in-line','in-line-cli','in-line-mcp' -ErrorAction SilentlyContinue)) 'Only a stopped synthetic Windows fixture will be seeded.'
    $dataPath=Join-Path $env:APPDATA 'in-line'
    $database=Get-Item -LiteralPath (Join-Path $dataPath 'inline.db')
    Assert-Lab (!$database.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -and
        !(Get-Item -LiteralPath $dataPath).Attributes.HasFlag([IO.FileAttributes]::ReparsePoint)) 'The verified fixture database is inside the runner profile and is not redirected.'
    node "$PSScriptRoot/sidebar-native-fixture.mjs" $mode | ConvertFrom-Json -AsHashtable
}
try{
    [void][IO.Directory]::CreateDirectory($lab)
    $wizard=Start-LabProgram $proof.installer @('/S',"/D=$install") 'install' $lab
    Assert-Lab ($wizard.WaitForExit(120000) -and $wizard.ExitCode -eq 0) 'Candidate performed a real NSIS installation.'
    foreach($record in $proof.payload.records){
        Assert-Lab ((Get-FileHash -LiteralPath (Join-Path $install ($record.name+'.exe'))).Hash -eq $record.sha256) "Actual installed image $($record.name)."
    }
    $gui=Start-SidebarGui 'initial'
    Create-Anchor
    Exit-FromTray $gui
    $gui=$null
    $result.scale=Set-SyntheticVolume 'scale'
    Assert-Lab ($result.scale.scale -ceq '150') 'The isolated real application uses its existing 150 percent UI scale.'
    $gui=Start-SidebarGui 'small-volume'
    $result.small=Record-View 'sidebar-150-low-count'
    Exit-FromTray $gui
    $gui=$null
    $result.syntheticCounts=Set-SyntheticVolume 'populate'
    $gui=Start-SidebarGui 'screenshot-volume'
    $result.large=Record-View 'sidebar-150-screenshot-counts'
    Assert-Lab ($result.large.queue.name -match '待办队列\s*8' -and $result.large.deferred.name -match '暂缓事项\s*163\s*2' -and
        $result.large.archive.name -match '历史归档\s*301') 'Actual native navigation shows all expected real product counts.'
    $deferred=@($result.large.deferred.items|Where-Object name -ceq '暂缓事项')
    $archive=@($result.large.archive.items|Where-Object name -ceq '历史归档')
    Assert-Lab ($deferred.Count -eq 1 -and $archive.Count -eq 1 -and $deferred[0].height -le $archive[0].height+2) 'The actual deferred title occupies the same single line as the existing archive label.'
    Assert-Lab ($result.large.deferred.width -gt $result.small.deferred.width+4 -and
        $result.large.deferred.height -le $result.large.archive.height+2) 'The navigation widens for the real count badges while retaining the same row height.'
    Exit-FromTray $gui
    $gui=$null
}catch{
    $result.failure=@{message=$_.Exception.Message;stack=$_.ScriptStackTrace}
    if($gui -and !$gui.HasExited){
        try{Describe-ProductControls (Get-ProductWindow $gui.Id) 'failure';$result.failureScreen=Save-WizardSnapshot (Get-ProductWindow $gui.Id) 'failure'}catch{}
    }
    throw
}finally{
    $result|ConvertTo-Json -Depth 26|Set-Content -LiteralPath "$OutputDirectory/results.json" -Encoding UTF8
    if($gui -and !$gui.HasExited -and $gui.Path -ceq $app){$gui.Kill();[void]$gui.WaitForExit(10000)}
}
