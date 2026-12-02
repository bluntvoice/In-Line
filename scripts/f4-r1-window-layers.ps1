Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class F4WindowProbe {
 [StructLayout(LayoutKind.Sequential)]
 public struct Point {
   public int X,Y;
   public Point(int x,int y) {X=x;Y=y;}
 }
 [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point point);
 [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr window,uint flags);
 [DllImport("user32.dll",EntryPoint="GetWindowLongW")] static extern int GetWindowLong(IntPtr window,int index);
 public static IntPtr RootAt(int x,int y) {return GetAncestor(WindowFromPoint(new Point(x,y)),2);}
 public static bool Topmost(IntPtr window) {return (GetWindowLong(window,-20)&8)!=0;}
}
'@

function W-Frame([IntPtr]$handle) {
  if($handle -eq [IntPtr]::Zero){throw 'Expected an owned HWND'}
  $frame=[InlineUiWindow+Frame]::new()
  if([InlineUiWindow]::DwmGetWindowAttribute($handle,9,[ref]$frame,16) -ne 0){throw 'Cannot read product frame'}
  [ordered]@{ hwnd=$handle.ToInt64();left=$frame.Left;top=$frame.Top;right=$frame.Right;bottom=$frame.Bottom;
    width=$frame.Right-$frame.Left;height=$frame.Bottom-$frame.Top;dpi=[InlineUiWindow]::GetDpiForWindow($handle);
    topmost=[F4WindowProbe]::Topmost($handle);visible=[InlineUiWindow]::IsWindowVisible($handle) }
}
function W-SameFrame([IntPtr]$handle,$previous) {
  $current=W-Frame $handle
  foreach($key in 'left','top','right','bottom','dpi') {
    if($current[$key] -ne $previous[$key]){throw "Floating geometry changed: $key"}
  }
}
function W-Click([string]$pattern,[string]$kind='Button') {
  $node=Get-Control $pattern $kind
  [void][InlineUiWindow]::SetForegroundWindow($window)
  if($node.Current.IsOffscreen){
    $scroll=$null
    if($node.TryGetCurrentPattern([Windows.Automation.ScrollItemPattern]::Pattern,[ref]$scroll)){$scroll.ScrollIntoView()}
    else{Set-InputFocus $node}
    Start-Sleep -Milliseconds 180
  }
  $targets=@((Children)|Where-Object {try{
    $_.Current.Name -match $pattern -and !$_.Current.IsOffscreen -and $_.Current.IsEnabled -and
      $_.Current.ControlType.ProgrammaticName -eq "ControlType.$kind"
  }catch{$false}})
  $hit=[IntPtr]::Zero
  foreach($target in $targets){
    try{
      $point=$target.GetClickablePoint()
      $x=[int]$point.X
      $y=[int]$point.Y
    }catch{
      $rect=$target.Current.BoundingRectangle
      if($rect.IsEmpty -or $rect.Width -lt 1 -or $rect.Height -lt 1){continue}
      $x=[int]($rect.X+$rect.Width/2)
      $y=[int]($rect.Y+$rect.Height/2)
    }
    $hit=[F4WindowProbe]::RootAt($x,$y)
    if($hit -eq $window){break}
  }
  if($hit -ne $window){throw "Pointer target covered or not visible: $pattern hit=$hit expected=$window"}
  if(![InlineUiWindow]::SetPhysicalCursorPos($x,$y)){throw 'Cannot move mouse to exact control'}
  [InlineUiWindow]::mouse_event(2,0,0,0,[IntPtr]::Zero)
  [InlineUiWindow]::mouse_event(4,0,0,0,[IntPtr]::Zero)
  [void]$pointerEvidence.Add(@{ control=$pattern;actualHwnd=$hit.ToInt64();x=$x;y=$y;dpi=[InlineUiWindow]::GetDpiForWindow($hit) })
}
function W-WaitHidden([IntPtr]$hwnd) {
  $limit=[datetime]::UtcNow.AddSeconds(10)
  while([InlineUiWindow]::IsWindowVisible($hwnd) -and [datetime]::UtcNow -lt $limit){Start-Sleep -Milliseconds 150}
  if([InlineUiWindow]::IsWindowVisible($hwnd)){throw 'Quick window stayed visible'}
}
function W-Layers([IntPtr]$quick,[IntPtr]$floating) {
  if(![F4WindowProbe]::Topmost($quick) -or ($floating -ne [IntPtr]::Zero -and [F4WindowProbe]::Topmost($floating))){
    throw 'Quick and floating do not have the expected temporary Windows layer'
  }
}
function W-Restored([IntPtr]$quick,[IntPtr]$floating,[bool]$visible) {
  W-WaitHidden $quick
  $limit=[datetime]::UtcNow.AddSeconds(4)
  while([datetime]::UtcNow -lt $limit){
    if(![F4WindowProbe]::Topmost($quick) -and ($floating -eq [IntPtr]::Zero -or [F4WindowProbe]::Topmost($floating))){break}
    Start-Sleep -Milliseconds 100
  }
  if([F4WindowProbe]::Topmost($quick)){throw 'Hidden quick window is still topmost'}
  if($floating -ne [IntPtr]::Zero -and (![F4WindowProbe]::Topmost($floating) -or [InlineUiWindow]::IsWindowVisible($floating) -ne $visible)){
    throw 'Floating layer or explicit visibility was not preserved'
  }
}
function W-AltI {
  [Windows.Forms.SendKeys]::SendWait('%i')
  A-Window '新增取号｜In Line'
}
function W-VisibleContact {
  W-Click '^展开对接人选项$'
  W-Click '^张三$'
  A-WaitSuggestion
}

function W-Capture([string]$label) {
  $bounds=W-Frame $window
  if($bounds.width -le 0 -or $bounds.height -le 0){throw 'Invalid native frame'}
  $screen=[Windows.Forms.Screen]::FromHandle($window).Bounds
  $inside=$bounds.left -ge $screen.Left -and $bounds.top -ge $screen.Top -and
     $bounds.right -le $screen.Right -and $bounds.bottom -le $screen.Bottom
  if($inside){
    $left=$bounds.left
    $top=$bounds.top
    $width=$bounds.width
    $height=$bounds.height
    $file="$label.png"
  }else{
    # Keep the entire visible display and the actual DWM frame as independent evidence.
    $left=$screen.Left
    $top=$screen.Top
    $width=$screen.Width
    $height=$screen.Height
    $file="$label-desktop.png"
  }
  $bitmap=[Drawing.Bitmap]::new([int]$width,[int]$height)
  $graphics=[Drawing.Graphics]::FromImage($bitmap)
  try{
    $graphics.CopyFromScreen($left,$top,0,0,$bitmap.Size)
    $bitmap.Save((Join-Path $Output $file),[Drawing.Imaging.ImageFormat]::Png)
    $bounds | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $Output "$label-window-frame.json") -Encoding utf8
  }finally{$graphics.Dispose();$bitmap.Dispose()}
}

function W-Coordinates {
  $pointerEvidence=[Collections.Generic.List[object]]::new()
  $main=$window
  $desktopContext=[InlineUiWindow]::SetThreadDpiAwarenessContext([IntPtr](-4))
  if($desktopContext -eq [IntPtr]::Zero){throw 'Cannot use physical pointer coordinates'}
  try{
    A-Step 'full-floating-mouse-save-and-geometry' {
      for($i=1;$i -le 5;$i++){A-Manual "海运核验样例 $i" '张三' @('海运业务部')}
      A-Manual '空运承运复核' '李四' @('空运业务部')
      Click '^软件设置$';Click '^显示桌面悬浮窗$' 'CheckBox|Button'
      $floating=A-Window 'In Line 悬浮窗'
      $window=$floating
      $before=W-Frame $floating
      if(!$before.topmost){throw 'Original floating is not topmost'}
      [void][InlineUiWindow]::SetForegroundWindow($floating)
      $priorFocus=[InlineUiWindow]::GetForegroundWindow()
      if($priorFocus -ne $floating){throw 'Floating launch did not have the expected original focus'}
      W-Click '^新增取号$'
      $quick=A-Window '新增取号｜In Line'
      $window=$quick
      $quickFrame=W-Frame $quick
      $expectedDpi=if($env:F4_R2_SCALE -eq '125'){120}else{96}
      if($quickFrame.dpi -ne $expectedDpi -or $before.dpi -ne $expectedDpi){throw 'Actual window DPI differs from matrix'}
      W-Layers $quick $floating
      if($quickFrame.dpi -eq 120 -and ($quickFrame.width -ne 979 -or $quickFrame.height -ne 708)){
        throw "125% replay dimensions differ from reference: $($quickFrame.width)x$($quickFrame.height)"
      }
      if($quickFrame.left -ge $before.right -or $before.left -ge $quickFrame.right -or
         $quickFrame.top -ge $before.bottom -or $before.top -ge $quickFrame.bottom){
        throw 'Expected overlapping rectangles to reproduce the original cover condition'
      }
      W-VisibleContact
      W-Click '^展开部门 / 团队选项$'
      W-Click '^空运业务部$'
      [void](Get-Control (A-Chip '部门 / 团队' '空运业务部') 'Button')
      W-Click '^(事项标题|一句话说明)' 'Edit'
      Fill '^(事项标题|一句话说明)' '原生鼠标保存核验'
      $same=W-AltI
      if($same -ne $quick){throw 'Repeated shortcut changed the native window'}
      $editor=Get-Control '^(事项标题|一句话说明)' 'Edit'
      if($editor.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).Current.Value -ne '原生鼠标保存核验'){
        throw 'Repeated shortcut reset the draft'
      }
      W-Capture 'r1-uncovered-quick-form'
      W-Click '^保存并取号$'
      W-Restored $quick $floating $true
      W-SameFrame $floating $before
      $restoredFocus=[InlineUiWindow]::GetForegroundWindow()
      if($restoredFocus -ne $priorFocus){throw 'Floating focus was not restored after save'}
      $window=$floating
      W-Capture 'r1-floating-restored-after-save'
      A-Expect "SELECT count(*) FROM tasks WHERE title='原生鼠标保存核验'" '[[1]]'
      @{before=$before;quick=$quickFrame;after=W-Frame $floating;originalFocus=$priorFocus.ToInt64();focusRestored=$restoredFocus.ToInt64()}
    }
    A-Step 'hidden-floating-failed-save-and-cancel' {
      $floating=A-Window 'In Line 悬浮窗'
      $window=$floating
      W-Click '^隐藏$'
      W-WaitHidden $floating
      $window=$main
      [void][InlineUiWindow]::SetForegroundWindow($main)
      $quick=W-AltI
      $window=$quick
      W-Layers $quick $floating
      W-Click '^张三$'
      A-WaitSuggestion
      W-Click (A-Chip '部门 / 团队' '海运业务部')
      Fill '^(事项标题|一句话说明)' '验证失败后继续录入'
      W-Click '^保存并取号$'
      [void](Get-Control '请填写|部门.*不能为空|至少.*部门')
      W-Layers $quick $floating
      Fill '^(事项标题|一句话说明)' '保存失败后保持可编辑'
      W-Click '^取消$'
      W-Restored $quick $floating $false
      A-Expect "SELECT count(*) FROM tasks WHERE title LIKE '%继续录入%' OR title LIKE '%保持可编辑%'" '[[0]]'
    }
    A-Step 'mini-escape-and-native-close' {
      $window=$main
      if(!(A-Has '^显示桌面悬浮窗$')){Click '^软件设置$'}
      Click '^显示桌面悬浮窗$' 'CheckBox|Button'
      $floating=A-Window 'In Line 悬浮窗'
      $window=$floating
      $full=W-Frame $floating
      W-Click '^迷你模式$'
      Start-Sleep -Milliseconds 450
      $mini=W-Frame $floating
      if($mini.height -ge $full.height){throw 'Mini mode did not reduce floating height'}
      $quick=W-AltI
      $window=$quick
      W-Layers $quick $floating
      W-Click '^张三$'
      A-WaitSuggestion
      [Windows.Forms.SendKeys]::SendWait('{ESC}')
      W-Restored $quick $floating $true
      W-SameFrame $floating $mini
      $window=$floating
      W-Capture 'r1-mini-restored-after-escape'
      $quick=W-AltI
      $window=$quick
      W-Layers $quick $floating
      [void][InlineUiWindow]::SetForegroundWindow($quick)
      [Windows.Forms.SendKeys]::SendWait('%{F4}')
      W-Restored $quick $floating $true
      W-SameFrame $floating $mini
      @{full=$full;mini=$mini;after=W-Frame $floating}
    }
    A-Step 'active-visibility-change-and-show-main' {
      $floating=A-Window 'In Line 悬浮窗'
      $window=$main
      [void][InlineUiWindow]::SetForegroundWindow($main)
      $quick=W-AltI
      W-Layers $quick $floating
      # Main settings may lie behind the presented editor. Invoke that setting
      # directly and use native hit testing for all quick-form pointer actions.
      $window=$main
      if(!(A-Has '^显示桌面悬浮窗$')){Click '^软件设置$'}
      Click '^显示桌面悬浮窗$' 'CheckBox|Button'
      W-WaitHidden $floating
      $window=$quick
      W-Click '^关闭$'
      W-Restored $quick $floating $false

      $window=$main
      Click '^显示桌面悬浮窗$' 'CheckBox|Button'
      $floating=A-Window 'In Line 悬浮窗'
      $quick=W-AltI
      $window=$floating
      Click '^打开主界面$'
      W-Restored $quick $floating $false
      if(![InlineUiWindow]::IsWindowVisible($main)){throw 'Main window was not shown'}
      @{main=W-Frame $main;quick=W-Frame $quick;floating=W-Frame $floating}
    }
  }finally{
    ConvertTo-Json -InputObject @($pointerEvidence.ToArray()) -Depth 6 | Set-Content -LiteralPath "$Output/r1-pointer-hits.json" -Encoding utf8
    [void][InlineUiWindow]::SetThreadDpiAwarenessContext($desktopContext)
  }
}
