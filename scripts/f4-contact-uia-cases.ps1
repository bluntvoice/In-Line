function A-Read([string]$sql,[string]$path=$db){
  $code="import sqlite3,sys,pathlib,json; c=sqlite3.connect(pathlib.Path(sys.argv[1]).resolve().as_uri()+'?mode=ro',uri=True); print(json.dumps(c.execute(sys.argv[2]).fetchall(),separators=(',',':')))"
  $value=python -c $code $path $sql
  if($LASTEXITCODE){throw 'SQLite readback failed'}
  [string]$value
}
function A-Expect([string]$sql,[string]$expected,[string]$path=$db){
  $observed=A-Read $sql $path
  if($observed -ne $expected){throw "Unexpected SQLite readback: $observed; expected $expected"}
}
function A-Chip([string]$field,[string]$name){'^'+[regex]::Escape(('移除'+$field+[char]0x201c+$name+[char]0x201d))+'$'}
function A-Has([string]$pattern){
  @((Children)|Where-Object {try{$_.Current.Name -match $pattern -and !$_.Current.IsOffscreen}catch{$false}}).Count -gt 0
}
function A-Pick([string]$field,[string]$value){
  $kind=[regex]::Escape($field)
$label=$kind+'\s*\*'
  $node=$null
  $inField=$false
  foreach($item in (Children)){
    $current=$item.Current
    if($current.ControlType -eq [Windows.Automation.ControlType]::Text -and $current.Name -match ('^'+$label+'$')){
      $inField=$true
      continue
    }
    if($inField -and $current.IsEnabled -and $current.ControlType -eq [Windows.Automation.ControlType]::ComboBox){
      $node=$item
      break
    }
  }
  if(!$node){throw "No input after the label: $field"}
  Set-InputFocus $node
  [Windows.Forms.Clipboard]::SetText($value)
  [Windows.Forms.SendKeys]::SendWait('^a')
  [Windows.Forms.SendKeys]::SendWait('^v')
  Start-Sleep -Milliseconds 140
  if(!$node.Current.HasKeyboardFocus){Set-InputFocus $node}
  [Windows.Forms.SendKeys]::SendWait('{TAB}')
  [void](Get-Control (A-Chip $field $value) 'Button')
}
function A-New {Click '^新增取号';[void](Get-Control '^(一句话说明|事项标题)' 'Edit')}
function A-Title([string]$title){Fill '^(一句话说明要处理的事项|事项标题)' $title}
function A-Save {Click '^保存并取号$';A-FormClosed}
function A-FormClosed{
  $until=[DateTime]::UtcNow.AddSeconds(10)
  while([DateTime]::UtcNow -lt $until){
    if(!(A-Has '^保存并取号$')){return}
    Start-Sleep -Milliseconds 150
  }
  throw 'Saved task form did not close'
}
function A-Cancel {Click '^取消$';A-FormClosed}
function A-Manual([string]$title,[string]$contact,[string[]]$departments){
  A-New
  foreach($name in $departments){A-Pick '部门 / 团队' $name}
  A-Pick '对接人' $contact
  A-Title $title
  A-Save
}
function A-WaitSuggestion([string]$dep='海运业务部'){
  [void](Get-Control (A-Chip '部门 / 团队' $dep) 'Button')
  [void](Get-Control '已根据历史使用习惯自动填入')
}
function A-NoSuggestion([string]$dep='海运业务部'){
  Start-Sleep -Milliseconds 400
  if(A-Has (A-Chip '部门 / 团队' $dep)){throw "Unexpected automatic department: $dep"}
}
function A-Toggle([bool]$expected,[bool]$new){
  $node=Get-Control '^对接人智能关联$' 'CheckBox|Button'
  $toggle=$node.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
  $before=$toggle.Current.ToggleState -eq [Windows.Automation.ToggleState]::On
  if($before -ne $expected){throw 'Unexpected initial switch state'}
  if($before -ne $new){$toggle.Toggle()}
  $until=[datetime]::UtcNow.AddSeconds(10)
  do {
    try{
      $value=$node.GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Current.ToggleState -eq [Windows.Automation.ToggleState]::On
      if($value -eq $new){return}
    }catch{}
    Start-Sleep -Milliseconds 120
  }while([datetime]::UtcNow -lt $until)
  throw 'Association setting did not settle'
}
function A-Step([string]$name,[scriptblock]$action){
  Step $name $action
  if($records[-1].status -ne 'PASS'){throw "Native association: $name"}
}
function A-Before {
  A-Step 'initial-history-threshold-and-sources' {
    A-Expect 'SELECT version FROM schema_meta' '[[16]]'
    for($i=1;$i -le 6;$i++){
      if($i -eq 5){
        A-New;A-Pick '对接人' '张三';A-NoSuggestion
        A-Pick '部门 / 团队' '海运业务部';A-Title "海运历史合同 $i";A-Save
      }else{A-Manual "海运历史合同 $i" '张三' @('海运业务部')}
    }
    for($i=1;$i -le 5;$i++){A-Manual "资质审批组合 $i" '李四' @('海运业务部','风控部')}
    A-New
    A-Pick '部门 / 团队' '空运业务部'
    A-Pick '对接人' '张三';A-WaitSuggestion
    A-Pick '对接人' '李四';A-WaitSuggestion '风控部'
    A-Pick '对接人' '王五'
    Click (A-Chip '对接人' '张三')
    [void](Get-Control (A-Chip '部门 / 团队' '海运业务部') 'Button')
    Click (A-Chip '对接人' '李四')
    A-NoSuggestion
    A-NoSuggestion '风控部'
    [void](Get-Control (A-Chip '部门 / 团队' '空运业务部') 'Button')
    A-Cancel
    A-Expect 'SELECT count(*) FROM f4_pauses' '[[0]]'
    @{samples=11;dpi=[InlineUiWindow]::GetDpiForWindow($window)}
  }
  A-Step 'save-failure-cancel-and-pause' {
    A-New;A-Pick '对接人' '张三';A-WaitSuggestion
    Screen 'native-association-form'
    Click (A-Chip '部门 / 团队' '海运业务部')
    A-Title '合成资料保存失败'
    Click '^保存并取号$'
    [void](Get-Control '请填写|部门.*不能为空|至少.*部门')
    A-Expect 'SELECT count(*) FROM tasks' '[[11]]'
    A-Expect 'SELECT count(*) FROM f4_pauses' '[[0]]'
    A-Cancel
    A-New;A-Pick '对接人' '张三';A-WaitSuggestion
    Click (A-Chip '部门 / 团队' '海运业务部')
    A-Pick '部门 / 团队' '空运业务部'
    A-Title '资质补充材料核查';A-Save
    A-Expect "SELECT count(*) FROM f4_pauses WHERE contact='张三' AND department='海运业务部'" '[[1]]'
    A-Expect 'SELECT count(*) FROM f4_evidence WHERE matched=1' '[[0]]'
    A-New;A-Pick '对接人' '张三';A-NoSuggestion;A-Cancel
  }
  A-Step 'native-setting-off' {
    Click '^软件设置$'
    A-Toggle $true $false
    A-Expect 'SELECT enabled FROM f4_settings' '[[0]]'
    Screen 'native-association-settings'
  }
}
function A-After {
  A-Step 'restart-and-automatic-backup' {
    A-Expect 'SELECT count(*) FROM f4_pauses' '[[1]]'
    A-Expect 'SELECT enabled FROM f4_settings' '[[0]]'
    $bak=@(Get-ChildItem -LiteralPath (Join-Path (Split-Path $db) 'backups') -Filter '*-auto.db' -File)
    if($bak.Count -ne 1){throw 'Candidate did not create a new automatic backup'}
    A-Expect 'SELECT count(*) FROM f4_pauses' '[[1]]' $bak[0].FullName
    A-New;A-Pick '对接人' '李四';A-NoSuggestion;A-Cancel
    Click '^软件设置$';A-Toggle $false $true
    Click '^待办队列(?:\s+\d+)?$'
  }
  A-Step 'three-native-saves-and-manual-backup' {
    for($i=1;$i -le 3;$i++){
      A-New;A-Pick '对接人' '张三';A-NoSuggestion
      A-Pick '部门 / 团队' '海运业务部'
      A-Title "海运业务恢复样例 $i";A-Save
      A-Expect 'SELECT count(*) FROM f4_evidence WHERE matched=1' "[[$i]]"
      if($i -eq 2){
        Click '^软件设置$';Click '^立即备份$'
        $p=Join-Path (Split-Path $db) 'backups'
        $end=[datetime]::UtcNow.AddSeconds(10)
        do { $b=Get-ChildItem -LiteralPath $p -Filter '*-manual.db' -File|Select-Object -First 1; if(!$b){Start-Sleep -Milliseconds 200} } while(!$b -and [datetime]::UtcNow -lt $end)
        if(!$b){throw 'Application manual backup did not appear'}
        A-Expect 'SELECT count(*) FROM f4_evidence WHERE matched=1' '[[2]]' $b.FullName
        Click '^待办队列(?:\s+\d+)?$'
      }
    }
    A-New;A-Pick '对接人' '张三';A-WaitSuggestion;A-Cancel
    @{positive=3}
  }

  A-Step 'native-nonempty-three-replays' {
    $p=Join-Path (Split-Path $db) 'backups'
    $manual=Get-ChildItem -LiteralPath $p -Filter '*-manual.db' -File | Select-Object -First 1
    $source=Join-Path $lab 'preserved-manual.db'
    Copy-Item -LiteralPath $manual.FullName -Destination $source
    $sourceHash=(Get-FileHash -LiteralPath $source).Hash
    $counts='SELECT (SELECT count(*) FROM tasks),(SELECT count(*) FROM f4_task_samples),(SELECT count(*) FROM f4_evidence WHERE matched=1)'
    $before=A-Read $counts
    Click '^软件设置$'
    for($pass=1;$pass -le 3;$pass++){
      Click '^导入并恢复$'
      Dialog 'open' $source
      Confirm-RestoreDialog
      [void](Get-Control '刚刚导入')
      A-Expect $counts $before
      if((Get-FileHash -LiteralPath $source).Hash -ne $sourceHash){throw 'Source digest changed'}
      Screen "native-association-replay-$pass"
      Click '^关闭通知$'
    }
    Click '^待办队列(?:\s+\d+)?$'
    A-New;A-Pick '对接人' '张三';A-WaitSuggestion;A-Cancel
    @{replays=3;sourceSha256=$sourceHash;retained=$before}
  }
  A-Step 'future-and-existing-task-edit' {
    A-New
    R1-Date '加入日期' ([datetime]::Today.AddDays(2))
    A-Pick '对接人' '张三';A-WaitSuggestion
    A-Title '未来运输条件复核';A-Save
    A-Expect "SELECT is_scheduled FROM tasks WHERE title='未来运输条件复核'" '[[1]]'
    R1-Open '待办队列' '海运历史合同 1'
    Click '^编辑$'
    [void](Get-Control (A-Chip '部门 / 团队' '海运业务部') 'Button')
    if(A-Has '已根据历史使用习惯自动填入'){throw 'Opening an existing item filled a department'}
    A-Pick '对接人' '李四';A-WaitSuggestion '风控部'
    Click (A-Chip '对接人' '李四');A-NoSuggestion '风控部'
    [void](Get-Control (A-Chip '部门 / 团队' '海运业务部') 'Button')
    Click '^取消$'
  }
}

function A-Window([string]$title){
  $end=[datetime]::UtcNow.AddSeconds(10)
  do {
    $hwnd=[InlineUiWindow]::ProductWindow([uint32]$process.Id,$title)
    if($hwnd -ne [IntPtr]::Zero){return $hwnd}
    Start-Sleep -Milliseconds 120
  }while([datetime]::UtcNow -lt $end)
  throw "Installed product window did not appear: $title"
}
function A-Entries {
  A-Step 'seed-native-entry-history-and-off-learning' {
    for($i=1;$i -le 5;$i++){A-Manual "海运合同核验 $i" '张三' @('海运业务部')}
    Click '^软件设置$';A-Toggle $true $false
    Click '^待办队列(?:\s+\d+)?$'
    for($i=1;$i -le 5;$i++){A-Manual "资质审批组合 $i" '李四' @('海运业务部','风控部')}
    for($i=1;$i -le 5;$i++){A-Manual "回款核验历史 $i" '王五' @('财务部')}
    A-Expect "SELECT count(*) FROM f4_task_samples WHERE contact='李四'" '[[5]]'
    Click '^软件设置$';A-Toggle $false $true
    Click '^待办队列(?:\s+\d+)?$'
    A-New; A-Pick '对接人' '李四'; A-WaitSuggestion '风控部'; A-Cancel
  }
  A-Step 'installed-child-inherits-and-suggests-on-explicit-add' {
    R1-Open '待办队列' '海运合同核验 1'
    Click '^把当前事项作为父任务'
    Click '^更多设置'
    [void](Get-Control (A-Chip '对接人' '张三') 'Button')
    [void](Get-Control (A-Chip '部门 / 团队' '海运业务部') 'Button')
    if(A-Has '已根据历史使用习惯自动填入'){throw 'Inherited value appeared as a new automatic addition'}
    A-Pick '对接人' '李四';A-WaitSuggestion '风控部'
    Click (A-Chip '对接人' '李四');A-NoSuggestion '风控部'
    [void](Get-Control (A-Chip '部门 / 团队' '海运业务部') 'Button')
    Fill '^(一句话说明要处理的子任务|子任务名称)' '核验子任务'
    Screen 'installed-child'
    Click '^(创建并取号|仅创建)$'
    $until=[datetime]::UtcNow.AddSeconds(8)
    $sql="SELECT count(*) FROM tasks child JOIN tasks parent ON parent.id=child.parent_task_id WHERE child.title='核验子任务' AND parent.title='海运合同核验 1'"
    while((A-Read $sql) -ne '[[1]]' -and [datetime]::UtcNow -lt $until){Start-Sleep -Milliseconds 150}
    A-Expect $sql '[[1]]'
    Click '^待办队列(?:\s+\d+)?$'
  }

  A-Step 'installed-global-shortcut' {
    $main=$window
    [void][InlineUiWindow]::SetForegroundWindow($main)
    [Windows.Forms.SendKeys]::SendWait('%i')
    $window=A-Window '新增取号｜In Line'
    [void](Get-Control '^(一句话说明|事项标题)' 'Edit')
    A-Pick '对接人' '李四';A-WaitSuggestion '风控部'
    Screen 'installed-quick-default-bounds'
    A-Title '全局快捷取号合成事项'
    Click '^保存并取号$'
    $end=[datetime]::UtcNow.AddSeconds(10)
    while([InlineUiWindow]::IsWindowVisible($window) -and [datetime]::UtcNow -lt $end){Start-Sleep -Milliseconds 120}
    if([InlineUiWindow]::IsWindowVisible($window)){throw 'Shortcut form did not close after save'}
    A-Expect "SELECT count(*) FROM tasks WHERE title='全局快捷取号合成事项'" '[[1]]'
  }
  A-Step 'installed-floating-new-task-routing' {
    $main=$window
    $floating=[InlineUiWindow]::ProductWindow([uint32]$process.Id,'In Line 悬浮窗')
    if($floating -eq [IntPtr]::Zero){
      Click '^软件设置$'
      Click '^显示桌面悬浮窗$' 'CheckBox|Button'
      $floating=A-Window 'In Line 悬浮窗'
    }
    $window=$floating
    Click '^新增取号$'
    $window=A-Window '新增取号｜In Line'
    [void](Get-Control '^(一句话说明|事项标题)' 'Edit')
    A-Pick '对接人' '李四'; A-WaitSuggestion '风控部'
    Screen 'installed-floating-to-quick'
    A-Title '悬浮入口合成事项'
    Click '^保存并取号$'
    $end=[datetime]::UtcNow.AddSeconds(10)
    while([InlineUiWindow]::IsWindowVisible($window) -and [datetime]::UtcNow -lt $end){Start-Sleep -Milliseconds 120}
    if([InlineUiWindow]::IsWindowVisible($window)){throw 'Floating-route form did not close after save'}
    A-Expect "SELECT count(*) FROM tasks WHERE title='悬浮入口合成事项'" '[[1]]'
    $window=$main
    @{route='floating to quick-add';dpi=[InlineUiWindow]::GetDpiForWindow($main)}
  }

  A-Step 'installed-live-setting-propagation' {
    $main=$window
    [void][InlineUiWindow]::SetForegroundWindow($main)
    if(A-Has '^保存并取号$'){Click '^取消$';A-FormClosed}
    Click '^软件设置$'
    A-Toggle $true $true
    [Windows.Forms.SendKeys]::SendWait('%i')
    $quick=A-Window '新增取号｜In Line'
    $window=$quick
    [void](Get-Control '^(一句话说明|事项标题)' 'Edit')
    A-Pick '对接人' '李四';A-WaitSuggestion '风控部'
    $window=$main
    [void][InlineUiWindow]::SetForegroundWindow($main)
    if(A-Has '^保存并取号$'){Click '^取消$';A-FormClosed}
    A-Toggle $true $false
    A-Expect 'SELECT enabled FROM f4_settings' '[[0]]'
    $window=$quick
    [void][InlineUiWindow]::SetForegroundWindow($quick)
    Start-Sleep -Milliseconds 400
    Click (A-Chip '对接人' '李四')
    [void](Get-Control (A-Chip '部门 / 团队' '风控部') 'Button')
    [void](Get-Control (A-Chip '部门 / 团队' '海运业务部') 'Button')
    Write-Host 'Disabled quick form retained its automatic departments after contact removal'
    Click '^取消$'
    $end=[datetime]::UtcNow.AddSeconds(10)
    while([InlineUiWindow]::IsWindowVisible($quick) -and [datetime]::UtcNow -lt $end){Start-Sleep -Milliseconds 120}
    if([InlineUiWindow]::IsWindowVisible($quick)){throw 'Quick form did not reset between setting checks'}
    $window=$main
    [void][InlineUiWindow]::SetForegroundWindow($main)
    [Windows.Forms.SendKeys]::SendWait('%i')
    $quick=A-Window '新增取号｜In Line'
    $window=$quick
    [void](Get-Control '^(一句话说明|事项标题)' 'Edit')
    A-Pick '对接人' '王五';A-NoSuggestion '财务部'
    Write-Host 'Disabled quick form accepted displayed contact without its learned department'
    $window=$main
    [void][InlineUiWindow]::SetForegroundWindow($main)
    if(A-Has '^保存并取号$'){Click '^取消$';A-FormClosed}
    A-Toggle $false $true
    A-Expect 'SELECT enabled FROM f4_settings' '[[1]]'
    $window=$quick
    [void][InlineUiWindow]::SetForegroundWindow($quick)
    A-NoSuggestion '财务部'
    A-NoSuggestion '风控部'
    A-Pick '对接人' '李四';A-WaitSuggestion '风控部'
    A-NoSuggestion '财务部'
    Screen 'installed-quick-setting-restored'
    Click '^取消$'
    @{offRetains=$true;offSkips=$true;onFutureOnly=$true}
  }

}
