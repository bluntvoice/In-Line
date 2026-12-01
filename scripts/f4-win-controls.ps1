param([ValidateSet('open','save','clipboard','window','maximize','hotkey','snapshot')][string]$Mode,[string]$Path,[int]$ProductPid,[int]$Width=0,[int]$Height=0)
$ErrorActionPreference='Stop'
$proc=Get-Process -Id $ProductPid
if($proc.ProcessName -ne 'in-line' -or $proc.SessionId -ne (Get-Process -Id $PID).SessionId -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_REPOSITORY -ne 'bluntvoice/In-Line'){throw 'Unexpected native GUI identity'}
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms, System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class F4Win {
 [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr w,int command);
 [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr value);
 [StructLayout(LayoutKind.Sequential)] public struct Frame {public int Left,Top,Right,Bottom;}
 [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr window,uint attr,out Frame bounds,uint size);
 [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr w,out uint pid);
 [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
 [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr w,IntPtr insertAfter,int x,int y,int cx,int cy,uint flags);
 [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr w);
 [DllImport("user32.dll")] public static extern bool SetCursorPos(int x,int y);
 [DllImport("user32.dll")] public static extern void mouse_event(uint flags,uint x,uint y,uint data,IntPtr extra);
}
'@
if($Mode -eq 'clipboard'){
   $content=[Windows.Forms.Clipboard]::GetText()
   # The independent runner clipboard contains only synthetic report data.
   [Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
   [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($content))
   exit 0
}
if($Mode -in 'window','maximize','hotkey','snapshot'){
  $w=$proc.MainWindowHandle
  if($w -eq [IntPtr]::Zero -or ![F4Win]::IsWindowVisible($w)){throw 'Native GUI main HWND is not visible'}
  if($Mode -eq 'maximize'){[void][F4Win]::ShowWindow($w,3)}
  if($Width -gt 0){if(![F4Win]::SetWindowPos($w,[IntPtr]::Zero,0,0,$Width,$Height,0x16)){throw 'Native resize failed'}}
  [void][F4Win]::SetForegroundWindow($w)
  if($Mode -in 'hotkey','snapshot'){
    [uint32]$owner=0
    [void][F4Win]::GetWindowThreadProcessId([F4Win]::GetForegroundWindow(),[ref]$owner)
    if($owner -ne $ProductPid){throw 'Native event target must be the candidate PID'}
  }
  if($Mode -eq 'hotkey'){[Windows.Forms.SendKeys]::SendWait('%i');exit 0}
  if($Mode -eq 'snapshot'){
    $evidence=[IO.Path]::GetFullPath($env:F4_NATIVE_EVIDENCE)+[IO.Path]::DirectorySeparatorChar
    if(!([IO.Path]::GetFullPath($Path)).StartsWith($evidence,[StringComparison]::OrdinalIgnoreCase) -or (Test-Path -LiteralPath $Path)){throw 'Unexpected or occupied screenshot path'}
    $previous=[F4Win]::SetThreadDpiAwarenessContext([IntPtr](-4))
    if($previous -eq [IntPtr]::Zero){throw 'Cannot establish physical capture coordinates'}
    try {
      $frame=[F4Win+Frame]::new()
      if([F4Win]::DwmGetWindowAttribute($w,9,[ref]$frame,16) -ne 0){throw 'Cannot measure physical HWND'}
      $screen=[Windows.Forms.Screen]::FromHandle($w).Bounds
      if($frame.Left -lt $screen.Left -or $frame.Top -lt $screen.Top -or $frame.Right -gt $screen.Right -or $frame.Bottom -gt $screen.Bottom){throw 'Physical window extends outside the runner screen'}
      $image=[Drawing.Bitmap]::new(($frame.Right-$frame.Left),($frame.Bottom-$frame.Top))
      $graphics=[Drawing.Graphics]::FromImage($image)
      try{$graphics.CopyFromScreen($frame.Left,$frame.Top,0,0,$image.Size);$image.Save($Path,[Drawing.Imaging.ImageFormat]::Png)}
      finally{$graphics.Dispose();$image.Dispose()}
    } finally {[void][F4Win]::SetThreadDpiAwarenessContext($previous)}
    exit 0
  }
  $rect=[Windows.Automation.AutomationElement]::FromHandle($w).Current.BoundingRectangle
  @{pid=$ProductPid;dpi=[F4Win]::GetDpiForWindow($w);width=$rect.Width;height=$rect.Height;visible=$true}|ConvertTo-Json -Compress
  exit 0
}
$allowed=[IO.Path]::GetFullPath($env:F4_NATIVE_LAB)+[IO.Path]::DirectorySeparatorChar
if(![IO.Path]::GetFullPath($Path).StartsWith($allowed,[StringComparison]::OrdinalIgnoreCase)){throw 'Native picker path escapes test root'}
$deadline=[DateTime]::UtcNow.AddSeconds(14)
$dlg=$null
while([DateTime]::UtcNow -lt $deadline){
  $hwnd=[F4Win]::GetForegroundWindow();[uint32]$owner=0;[void][F4Win]::GetWindowThreadProcessId($hwnd,[ref]$owner)
  if($owner -eq $ProductPid -and $hwnd -ne $proc.MainWindowHandle){
    $candidate=[Windows.Automation.AutomationElement]::FromHandle($hwnd)
    if($candidate.Current.ClassName -eq '#32770'){$dlg=$candidate;break}
  }
  Start-Sleep -Milliseconds 120
}
if(!$dlg){throw "Native $Mode picker was not visible in foreground"}
$ready=[DateTime]::UtcNow.AddSeconds(4)
do {
  $all=$dlg.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
  if($all.Count -gt 0){break}
  Start-Sleep -Milliseconds 200
} while([DateTime]::UtcNow -lt $ready)
$field=$all|Where-Object {$_.Current.ControlType -eq [Windows.Automation.ControlType]::Edit -and ($_.Current.AutomationId -in @('1001','1148','FileNameControl') -or $_.Current.Name -match 'File name|文件名') }|Select-Object -First 1
$filenamePane=$all|Where-Object {$_.Current.AutomationId -eq '1001' -and $_.Current.ControlType -eq [Windows.Automation.ControlType]::Pane}|Select-Object -First 1
$ok=$all|Where-Object {$_.Current.ControlType -eq [Windows.Automation.ControlType]::Button -and ($_.Current.AutomationId -eq '1' -or $_.Current.Name -match '^(Open|Save|保存|打开)(\s.*)?$')}|Select-Object -First 1
if($field -and $ok){
  $field.GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern).SetValue($Path)
  $ok.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
} elseif($filenamePane) {
  $bounds=$filenamePane.Current.BoundingRectangle
  [uint32]$foregroundOwner=0
  [void][F4Win]::GetWindowThreadProcessId([F4Win]::GetForegroundWindow(),[ref]$foregroundOwner)
  if($bounds.IsEmpty -or $filenamePane.Current.IsOffscreen -or $foregroundOwner -ne $ProductPid -or [F4Win]::GetForegroundWindow() -ne $hwnd){throw 'Native filename pane is not foreground and owned'}
  if(![F4Win]::SetCursorPos([int]($bounds.X+$bounds.Width/2),[int]($bounds.Y+$bounds.Height/2))){throw 'Native filename pane pointer was rejected'}
  [F4Win]::mouse_event(2,0,0,0,[IntPtr]::Zero);[F4Win]::mouse_event(4,0,0,0,[IntPtr]::Zero)
  [Windows.Forms.Clipboard]::SetText($Path)
  [Windows.Forms.SendKeys]::SendWait('^a')
  [Windows.Forms.SendKeys]::SendWait('^v')
  Start-Sleep -Milliseconds 300
  if($ok){$ok.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()}
  else{[Windows.Forms.SendKeys]::SendWait('{ENTER}')}
} else {
  [Windows.Forms.SendKeys]::SendWait('%n')
  Start-Sleep -Milliseconds 200
  $target=[Windows.Automation.AutomationElement]::FocusedElement
  [uint32]$focusedOwner=0
  [void][F4Win]::GetWindowThreadProcessId([F4Win]::GetForegroundWindow(),[ref]$focusedOwner)
  if($focusedOwner -ne $ProductPid -or $target.Current.ControlType -notin @([Windows.Automation.ControlType]::Edit,[Windows.Automation.ControlType]::ComboBox)){
    $known=@($all|ForEach-Object {$c=$_.Current;"$($c.ControlType.ProgrammaticName) [$($c.AutomationId)] $($c.Name)"}|Select-Object -First 30)
    $caption=$dlg.Current.Name
    if($focusedOwner -eq $ProductPid){[Windows.Forms.SendKeys]::SendWait('{ESC}')}
    throw "Native $Mode picker did not focus an owned filename control. Dialog=$caption; controls=$($known -join ' / ')"
  }
  [Windows.Forms.Clipboard]::SetText($Path)
  [Windows.Forms.SendKeys]::SendWait('^a')
  [Windows.Forms.SendKeys]::SendWait('^v')
  [Windows.Forms.SendKeys]::SendWait('{ENTER}')
}
@{mode=$Mode;owner=$owner;class='#32770'}|ConvertTo-Json -Compress
