# Temporary Windows UIA driver, restricted to the process launched by backup-native.mjs.
param([int]$Product, [ValidateSet('auto','mixed','failure','cleanup','maximize','settings','tray','exit')][string]$Action,
      [ValidateSet('取消','继续备份','')][string]$Choice)
$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [Console]::OutputEncoding = $OutputEncoding = [Text.UTF8Encoding]::new($false)
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_ACTIONS -ne 'true' -or
    $env:GITHUB_REPOSITORY -ne 'bluntvoice/In-Line' -or $env:GITHUB_EVENT_NAME -ne 'push' -or
    $env:GITHUB_REF -ne 'refs/heads/codex/mcp-readonly-20261215' -or
    (Get-Process -Id $Product).Path -ne (Resolve-Path 'src-tauri/target/debug/in-line.exe').Path) { throw 'scope' }
Add-Type -AssemblyName UIAutomationClient,UIAutomationTypes,System.Drawing
# Same Shell_NotifyIconGetRect identity as test-f5-native-nsis.ps1 (tray-icon 0.24.1).
Add-Type -TypeDefinition @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class BackupUi {
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int mode);
    [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
    [DllImport("user32.dll")] public static extern bool SetPhysicalCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags,uint x,uint y,uint data,UIntPtr extra);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left,Top,Right,Bottom; }
    [StructLayout(LayoutKind.Sequential)] struct Icon { public uint Size; public IntPtr Window; public uint Id; public Guid Guid; }
    delegate bool Callback(IntPtr h, IntPtr state);
    [DllImport("user32.dll")] static extern bool EnumWindows(Callback handler, IntPtr state);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h,StringBuilder name,int count);
    [DllImport("shell32.dll")] static extern int Shell_NotifyIconGetRect(ref Icon icon,out Rect rect);
    public static Rect Tray(uint pid) {
        var icon = new Icon { Size=(uint)Marshal.SizeOf(typeof(Icon)), Id=2 };
        int matches=0;
        EnumWindows((h,s)=>{
            uint owner;
            GetWindowThreadProcessId(h,out owner);
            var name=new StringBuilder(128);
            if(owner==pid && GetClassName(h,name,128)>0 && name.ToString()=="tray_icon_app"){
                icon.Window=h;
                matches++;
            }
            return true;
        },IntPtr.Zero);
        Rect r;
        if(matches!=1 || Shell_NotifyIconGetRect(ref icon,out r)!=0 || r.Right<=r.Left || r.Bottom<=r.Top)
            throw new Exception("no unique Shell icon");
        return r;
    }
}
'@
function Get-TopWindows {
    [Windows.Automation.AutomationElement]::RootElement.FindAll(
        [Windows.Automation.TreeScope]::Children,[Windows.Automation.Condition]::TrueCondition)
}
function Get-ChildrenOfType($Window,$Type) {
    $filter = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ControlTypeProperty,$Type)
    $Window.FindAll([Windows.Automation.TreeScope]::Descendants,$filter) |
        Where-Object { !$_.Current.IsOffscreen -and $_.Current.IsEnabled }
}
function Wait-ProductWindow([string]$Class,[string]$Name) {
    $deadline = [DateTime]::UtcNow.AddSeconds(10)
    do {
        $found = @(Get-TopWindows | Where-Object { $_.Current.ProcessId -eq $Product -and
            !$_.Current.IsOffscreen -and $_.Current.ClassName -match $Class -and $_.Current.Name -match $Name })
        if ($found.Count -eq 1) { return $found[0] }
        Start-Sleep -Milliseconds 150
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "missing product window $Class $Name"
}
function Invoke-VisibleControl($Control) {
    $r = $Control.Current.BoundingRectangle
    if ($r.IsEmpty -or $Control.Current.IsOffscreen -or !$Control.Current.IsEnabled -or
        ![BackupUi]::SetPhysicalCursorPos(($r.X+$r.Width/2),($r.Y+$r.Height/2))) { throw 'control off screen' }
    [BackupUi]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
    [BackupUi]::mouse_event(4,0,0,0,[UIntPtr]::Zero)
}
$result = [ordered]@{pid=$Product; action=$Action; pwsh=$PSVersionTable.PSVersion.ToString(); shell=(Get-Process -Id $PID).Name}
if ($Action -eq 'maximize') {
    $main = Wait-ProductWindow '.' '^In Line.*排着呢'
    $handle = [IntPtr]$main.Current.NativeWindowHandle
    [void][BackupUi]::ShowWindow($handle,3)
    $result.maximized = [BackupUi]::IsZoomed($handle)
} elseif ($Action -in @('auto','mixed','failure')) {
    $main = Wait-ProductWindow '.' '^In Line.*排着呢'
    try { $main.SetFocus() } catch [InvalidOperationException] {}
    Start-Sleep -Milliseconds 350
    $r = $main.Current.BoundingRectangle
    Add-Type -AssemblyName System.Windows.Forms
    $screen = [Windows.Forms.Screen]::PrimaryScreen.Bounds
    $result.width = $screen.Width
    $result.height = $screen.Height
    if ($r.Width -lt $screen.Width -or ![BackupUi]::IsZoomed([IntPtr]$main.Current.NativeWindowHandle)) { throw 'not maximized' }
    $bitmap = [Drawing.Bitmap]::new($screen.Width,$screen.Height)
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.CopyFromScreen(0,0,0,0,$bitmap.Size)
        $bitmap.Save((Join-Path $env:RO4_OUTPUT "$Action-.png"),[Drawing.Imaging.ImageFormat]::Png)
    } finally { $graphics.Dispose(); $bitmap.Dispose() }
} elseif ($Action -eq 'cleanup') {
    # Only cancel a visible warning under this app or its own WebView2 process.
    $owners = @($Product) + @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$Product AND Name='msedgewebview2.exe'" |
        ForEach-Object { $_.ProcessId })
    $controls = foreach ($window in (Get-TopWindows)) {
        if ($window.Current.ProcessId -notin $owners -or $window.Current.IsOffscreen) { continue }
        $texts = @(Get-ChildrenOfType $window ([Windows.Automation.ControlType]::Text) | ForEach-Object { $_.Current.Name }) -join ' '
        if ($texts -notmatch '警告：全部') { continue }
        $result.message = $texts.Substring($texts.IndexOf('警告：全部')).Split('？')[0]
        Get-ChildrenOfType $window ([Windows.Automation.ControlType]::Button) |
            Where-Object { $_.Current.Name -in @('取消','Cancel') }
    }
    if (@($controls).Count -ne 1) { throw 'cannot identify cleanup cancel button' }
    Invoke-VisibleControl @($controls)[0]
    $result.choice = '取消'
} else {
    if ($Action -in @('tray','exit')) {
        foreach ($bar in (Get-TopWindows | Where-Object { $_.Current.ClassName -eq 'Shell_TrayWnd' })) {
            $more = @(Get-ChildrenOfType $bar ([Windows.Automation.ControlType]::Button) |
                Where-Object { $_.Current.Name -match '^(Show hidden icons(?: Show)?|显示隐藏的图标)$' })
            if ($more.Count -eq 1) { Invoke-VisibleControl $more[0]; Start-Sleep -Milliseconds 400 }
        }
        $icon = [BackupUi]::Tray($Product)
        $result.icon = @($icon.Left,$icon.Top,$icon.Right,$icon.Bottom)
        if (![BackupUi]::SetPhysicalCursorPos((($icon.Left+$icon.Right)/2),(($icon.Top+$icon.Bottom)/2))) { throw 'icon' }
        [BackupUi]::mouse_event(8,0,0,0,[UIntPtr]::Zero)
        [BackupUi]::mouse_event(16,0,0,0,[UIntPtr]::Zero)
        $popup = Wait-ProductWindow '32768' '.*'
        $items = @(Get-ChildrenOfType $popup ([Windows.Automation.ControlType]::MenuItem))
        $result.menu = @($items | ForEach-Object { $_.Current.Name })
        $label = if ($Action -eq 'exit') { '退出' } else { '立即备份' }
        $item = @($items | Where-Object { $_.Current.Name -ceq $label })
        if ($item.Count -ne 1 -or '打开主界面' -notin $result.menu -or '立即备份' -notin $result.menu) { throw 'wrong menu' }
        Invoke-VisibleControl $item[0]
    }
    if ($Action -ne 'exit') {
        $dialog = Wait-ProductWindow '32770' '还要再备份一次吗'
        Start-Sleep -Milliseconds 300
        $result.title = $dialog.Current.Name
        $result.body = @(Get-ChildrenOfType $dialog ([Windows.Automation.ControlType]::Text) |
            ForEach-Object { $_.Current.Name }) -join ' '
        $buttons = @(Get-ChildrenOfType $dialog ([Windows.Automation.ControlType]::Button))
        $result.buttons = @($buttons | ForEach-Object { $_.Current.Name })
        $result.focus = [Windows.Automation.AutomationElement]::FocusedElement.Current.Name
        $r = $dialog.Current.BoundingRectangle
        $bitmap = [Drawing.Bitmap]::new([int]$r.Width,[int]$r.Height)
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        try {
            $graphics.CopyFromScreen([int]$r.X,[int]$r.Y,0,0,$bitmap.Size)
            $bitmap.Save((Join-Path $env:RO4_OUTPUT "$Action-$Choice.png"),[Drawing.Imaging.ImageFormat]::Png)
        } finally { $graphics.Dispose(); $bitmap.Dispose() }
        $target = @($buttons | Where-Object { $_.Current.Name -ceq $Choice })
        if ($target.Count -ne 1) { throw "unexpected buttons $($result.buttons)" }
        Invoke-VisibleControl $target[0]
        $result.choice = $Choice
    }
}
$result | ConvertTo-Json -Compress -Depth 4
