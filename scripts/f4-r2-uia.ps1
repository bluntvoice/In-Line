function R2-DateState([string]$name){
  $rows=@(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'")
  $related=@($process.Id)
  for($i=0;$i -lt 8;$i++){
    $added=@($rows|Where-Object {$_.ParentProcessId -in $related -and $_.ProcessId -notin $related}|ForEach-Object {[int]$_.ProcessId})
    if(!$added){break}
    $related+=$added
  }
  $info=@(Get-Process -Id $related -ErrorAction SilentlyContinue|ForEach-Object {
    @{pid=$_.Id;exe=$_.ProcessName;privateMiB=[math]::Round($_.PrivateMemorySize64/1MB,1);cpuSeconds=$_.CPU;handles=$_.HandleCount}
  })
  $snapshot=@{stage=$name;hwnd=$window.ToInt64();windowDpi=[InlineUiWindow]::GetDpiForWindow($window);appExited=$process.HasExited;processes=$info}
  try{
    $f=[Windows.Automation.AutomationElement]::FocusedElement
    $snapshot.focus=$f.Current.Name
    $snapshot.visibleNames=@(Children|ForEach-Object {$_.Current.Name}|Where-Object {$_ -match '日期|截止|待办|统计|报告|[0-9]{4}-[0-9]{2}-[0-9]{2}'}|Select-Object -First 35)
  }catch{$snapshot.accessibilityError=$_.Exception.Message}
  ConvertTo-Json -InputObject $snapshot -Depth 7 -Compress | Add-Content -LiteralPath "$Output/r2-stats-native-trace.jsonl" -Encoding utf8
  Write-Host "F4_R2_STATS $name focus=$($snapshot.focus) renderers=$(@($info|Where-Object exe -eq 'msedgewebview2').Count)"
}
function R2-ApplicationErrors {
  $records=@(Get-WinEvent -FilterHashtable @{LogName='Application';StartTime=$process.StartTime;Id=@(1000,1001,1002)} -ErrorAction SilentlyContinue | Where-Object {$_.Message -match '(?i)in-line.exe|msedgewebview2.exe'}|Select-Object -First 12 TimeCreated,Id,ProviderName,Message)
  ConvertTo-Json -InputObject $records -Depth 4 | Set-Content -LiteralPath "$Output/r2-application-errors.json" -Encoding utf8
}
function R2-Pointer([string]$name,[string]$type){
  $node=Get-Control $name $type
  if($node.Current.IsOffscreen){throw "Native pointer target is not visible: $name"}
  $b=$node.Current.BoundingRectangle
  [uint32]$owner=0
  [void][InlineUiWindow]::GetWindowThreadProcessId([InlineUiWindow]::GetForegroundWindow(),[ref]$owner)
  if($owner -ne $process.Id -or $b.IsEmpty){throw 'Physical input target is not the admitted app'}
  if(![InlineUiWindow]::SetPhysicalCursorPos([int]($b.X+$b.Width/2),[int]($b.Y+$b.Height/2))){throw 'Could not move the native pointer'}
  [InlineUiWindow]::mouse_event(2,0,0,0,[IntPtr]::Zero)
  [InlineUiWindow]::mouse_event(4,0,0,0,[IntPtr]::Zero)
}
function R2-StatsNative {
  $edit=$env:F4_R1_MODE -eq 'r2-date-input'
  Step 'r2-statistics-launch-and-fixture' {
    R1-NewTask 'F4 R2 statistics fixture'
    Click '^统计中心$';Click '^自定义$'
    [void](Get-Control '^开始日期$' 'Edit')
    R2-DateState 'custom-default'
  }
  Step 'r2-statistics-native-navigation' {
    try{
      $today=[datetime]::Today
      if($edit){
        $from=$today.AddDays(-2)
        R1-Date '开始日期' $from
        R2-DateState 'after-start-edit'
        R1-Date '结束日期' $today
        [void](R1-Range '自定义' $from $today $from.AddDays(-3) $from.AddDays(-1) '前一等长周期')
        R2-DateState 'after-end-edit'
        Screen 'r2-before-blur'
        R2-Pointer '^统计中心$' 'Text'
        [void](R1-Range '自定义' $from $today $from.AddDays(-3) $from.AddDays(-1) '前一等长周期')
        R2-DateState 'after-pointer-blur'
      }
      R2-Pointer '^待办队列(?:\s+\d+)?$' 'Button'
      [void](Get-Control '^待办队列$' 'Text')
      R2-DateState 'queue-return'
      R2-Pointer '^F4 R2 statistics fixture$' 'DataItem'
      [void](Get-Control '^复制事项标题：F4 R2 statistics fixture$' 'Button')
      Click '^关闭$'
      R2-Pointer '^统计中心$' 'Button'
      [void](Get-Control '^开始日期$' 'Edit')
      if($edit){[void](R1-Range '自定义' $from $today $from.AddDays(-3) $from.AddDays(-1) '前一等长周期')}
      R2-DateState 'statistics-return'
      Screen 'r2-statistics-return'
      @{edit=$edit;navigation='pointer';details=$true;periodRestored=$true}
    }finally{
      R2-DateState 'end'
      R2-ApplicationErrors
      if($env:F4_R2_TRACE -eq '1' -and !$process.HasExited){
        [void][InlineUiWindow]::SetForegroundWindow($window)
        [uint32]$owner=0
        [void][InlineUiWindow]::GetWindowThreadProcessId([InlineUiWindow]::GetForegroundWindow(),[ref]$owner)
        if($owner -eq $process.Id){[Windows.Forms.SendKeys]::SendWait('{F9}')}
        R1-WriteTree 'r2-renderer-console'
        try{Screen 'r2-renderer-console'}catch{Write-Host "Trace capture: $($_.Exception.Message)"}
      }
    }
  }
  if($env:F4_R2_EXTENDED -eq '1'){
    Step 'r2-statistics-boundaries-and-rapid-switch' {
      $today=[datetime]::Today
      $start=$today.AddDays(-2)
      $day=Get-Control '^Day 开始日期$' 'Spinner'
      Set-InputFocus $day
      [Windows.Forms.SendKeys]::SendWait('{DELETE}')
      [void](Get-Control '^请输入有效的开始日期和结束日期$' 'Text')
      R1-Date '开始日期' $today.AddDays(1)
      [void](Get-Control '^开始日期不能晚于结束日期$' 'Text')
      R1-Date '开始日期' $start
      [void](R1-Range '自定义' $start $today $start.AddDays(-3) $start.AddDays(-1) '前一等长周期')
      foreach($label in '上周','本月','上月','本季度','上季度','本周','自定义'){
        Click ('^'+$label+'$')
      }
      [void](R1-Range '自定义' $start $today $start.AddDays(-3) $start.AddDays(-1) '前一等长周期')
      [void](Get-Control '^工作量趋势$' 'Text')
      R2-DateState 'after-rapid-switch'
      Screen 'r2-boundaries-restored'
      @{emptyAndReverseValidation=$true;presets=7;customRestored=$true}
    }
    Step 'r2-statistics-native-report-and-png' {
      $today=[datetime]::Today
      $p=(R1-DateText $today.AddDays(-2) $today)
      Click '^生成报告$'
      Click '原生工作报告'
      Click '^预览报告$'
      [void](Get-Control '^自定义周期工作报告$')
      Click '^复制报告$'
      $end=[datetime]::UtcNow.AddSeconds(5)
      do{
        $note=[Windows.Forms.Clipboard]::GetText()
        if($note -match '本统计周期共处理 0 项'){break}
        Start-Sleep -Milliseconds 120
      }while([datetime]::UtcNow -lt $end)
      if(!$note.Contains("统计期间为 $p。") -or !$note.Contains('本统计周期共处理 0 项')){throw 'Report differs from the known empty work-history fixture'}
      $note|Set-Content -LiteralPath "$Output/r2-custom-report.txt" -Encoding utf8
      Click '^关闭$'
      Click '^导出图表$'
      Click '^导出 300 DPI PNG$'
      $path=Join-Path $lab 'r2-custom.png'
      Dialog 'save' $path
      $end=[datetime]::UtcNow.AddSeconds(10)
      while(!(Test-Path -LiteralPath $path) -and [datetime]::UtcNow -lt $end){Start-Sleep -Milliseconds 160}
      $image=[Drawing.Image]::FromFile($path)
      try{if([math]::Abs($image.HorizontalResolution-300) -gt 0.5){throw 'Incorrect native PNG DPI'}}
      finally{$image.Dispose()}
      Copy-Item -LiteralPath $path -Destination "$Output/r2-custom.png"
      R2-DateState 'after-report-and-png'
      @{reportRange=$p;emptyEventCount=0;pngSha256=(Get-FileHash -LiteralPath $path).Hash}
    }
  }
}
function R2-RelationRead([string]$phase){
  $value=& python -X utf8 (Join-Path $PSScriptRoot 'f4-r2-relation.py') $db $phase
  if($LASTEXITCODE){throw 'Parent relation SQLite verification failed'}
  $body=$value -join [Environment]::NewLine
  $body|Set-Content -LiteralPath "$Output/r2-parent-$phase.json" -Encoding utf8
  $body
}
function R2-ParentRestart {
  if(($records|Where-Object name -eq 'r1-business-relationship').status -ne 'PASS'){
    throw 'Parent business sequence failed before the restart check'
  }
  $before=R2-RelationRead 'after'
  $owned=Get-Process -Id $process.Id
  if($owned.StartTime.ToUniversalTime().Ticks -ne $ticks -or $owned.Path -ne $Exe){throw 'Cannot identify the exact test child for restart'}
  $process.Kill($true)
  if(!$process.WaitForExit(10000)){throw 'Verified test child did not exit'}
  $script:process=[Diagnostics.Process]::Start($info)
  $script:ticks=$process.StartTime.ToUniversalTime().Ticks
  $script:stdout=$process.StandardOutput.ReadToEndAsync()
  $script:stderr=$process.StandardError.ReadToEndAsync()
  $end=[datetime]::UtcNow.AddSeconds(25)
  do{
    $script:window=[InlineUiWindow]::ProductWindow([uint32]$process.Id,'In Line｜排着呢')
    if($window -ne [IntPtr]::Zero){break}
    Start-Sleep -Milliseconds 180
  }while([datetime]::UtcNow -lt $end -and !$process.HasExited)
  if($window -eq [IntPtr]::Zero -or $process.SessionId -ne $pidSession){throw 'Reopened window was not admitted'}
  if($env:F4_R2_SCALE -eq '125'){
    $originalFrame=[InlineUiWindow+Frame]::new()
    if([InlineUiWindow]::DwmGetWindowAttribute($window,9,[ref]$originalFrame,16) -ne 0){throw 'Cannot measure the restarted native window'}
    $originalFrame | ConvertTo-Json | Set-Content -LiteralPath "$Output/r2-parent-restart-original-frame.json" -Encoding utf8
    [void][InlineUiWindow]::ShowWindow($window,3)
    $root=[Windows.Automation.AutomationElement]::FromHandle($window)
    $until=[datetime]::UtcNow.AddSeconds(6)
    do {
      $pattern=$null
      if($root.TryGetCurrentPattern([Windows.Automation.WindowPattern]::Pattern,[ref]$pattern) -and
         $pattern.Current.WindowVisualState -eq [Windows.Automation.WindowVisualState]::Maximized){break}
      Start-Sleep -Milliseconds 120
    }while([datetime]::UtcNow -lt $until)
  }
  R1-Open '待办队列' 'F4 R1 child'
  [void](Get-Control '^设置所属任务$' 'ComboBox')
  [void](Get-Control '^child attribute$' 'Text')
  $after=R2-RelationRead 'reopen'
  if($after -cne $before){throw 'Relationship attributes or history changed after restart'}
  Screen 'r2-parent-after-restart'
  R1-WriteTree 'r2-parent-after-restart'
  @{relationships=3;persistent=$true;actualAppRestart=$true;hwndDpi=[InlineUiWindow]::GetDpiForWindow($window)}
}
function R2-TimelineScope {
  $scale=$env:F4_R2_EXTENDED -eq '1'
  try{
    if($scale){
      $dpi=Set-HostedDisplayScale 125
      [void][InlineUiWindow]::ShowWindow($window,3)
      if($dpi -ne 120){throw '125 percent did not reach the product HWND'}
    }
    R1-Timeline
    if($scale){Screen 'r2-timeline-window-after'}
  }finally{
    if($scale -and [InlineUiWindow]::GetDpiForWindow($window) -ne 96){[void](Set-HostedDisplayScale 100)}
  }
}
function R2-VerifyTimelineSummary {
  foreach($s in '已记录本轮处理，事项进入暂缓队列','R1 v1 主动作','R1 v2 主动作','R1 独立业务审计','F4 R1 memo'){
    [void](R1-One $s 'Text')
    if(@(R1-Visible $s 'Button' -IncludeScrolled).Count){throw "Summary stays keyboard-expandable: $s"}
  }
  if(@(R1-Visible '原始记录' '' -IncludeScrolled).Count){throw 'Hidden raw list remains in the accessibility tree'}
  foreach($hidden in 'R1 v1 队列原文','R1 v2 队列原文'){
    if(@(R1-Visible $hidden '' -IncludeScrolled).Count){throw "Raw automatic log unexpectedly shown: $hidden"}
  }
  R1-WriteTree 'r2-timeline-summary'
  Screen 'r2-timeline-summary'
  @{summaryOnly=$true;noDisclosure=$true;v1AndV2=$true;auditIndependent=$true;hwndDpi=[InlineUiWindow]::GetDpiForWindow($window)}
}
