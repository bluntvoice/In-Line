# Temporary Windows UIA driver, restricted to the process launched by backup-native.mjs.
param([int]$Product, [ValidateSet('auto','mixed','failure','cleanup','maximize','settings','tray','exit',
    'pick','accept','import','batch','detail','plan')][string]$Action,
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
    [StructLayout(LayoutKind.Sequential)] struct Point { public int X,Y; }
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h,out Rect r);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h,ref Point p);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point p);
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h,uint flags);
    public static void ClickAccept(IntPtr main,uint pid,double x,double y) {
        Rect r;
        uint owner;
        GetWindowThreadProcessId(main,out owner);
        if(owner!=pid || main!=GetForegroundWindow() || !IsZoomed(main) ||
           !(x>0 && x<1 && y>0 && y<1) || !GetClientRect(main,out r))
            throw new Exception("invalid confirmation window");
        var p=new Point { X=(int)(x*r.Right), Y=(int)(y*r.Bottom) };
        if(!ClientToScreen(main,ref p) || !SetPhysicalCursorPos(p.X,p.Y) ||
           GetAncestor(WindowFromPoint(p),2)!=main || main!=GetForegroundWindow())
            throw new Exception("confirmation obscured");
        mouse_event(2,0,0,0,UIntPtr.Zero);
        mouse_event(4,0,0,0,UIntPtr.Zero);
    }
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
} elseif ($Action -eq 'pick') {
    # Never type into the foreground window or accept a caller-provided file name.
    $root = Get-Item -LiteralPath $env:RO4_OUTPUT
    if ($root.Parent.FullName -ne (Get-Item -LiteralPath $env:RUNNER_TEMP).FullName -or
        $root.Name -cnotmatch '^inline-ro4-[a-zA-Z0-9]{6}$' -or
        ($root.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'fixture root' }
    $fixture = Get-Item -LiteralPath (Join-Path $root.FullName 'ro4-import.db')
    if ($fixture.PSIsContainer -or !$fixture.Length -or
        ($fixture.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'fixture file' }
    $main = Wait-ProductWindow '.' '^In Line.*排着呢'
    $dialogDeadline = [DateTime]::UtcNow.AddSeconds(10)
    $dialog = $null
    do {
        $candidates = @()
        $candidates += @(Get-TopWindows)
        $candidates += @($main.FindAll([Windows.Automation.TreeScope]::Children,[Windows.Automation.Condition]::TrueCondition))
        $found = @($candidates | Where-Object { $_.Current.ProcessId -eq $Product -and
            !$_.Current.IsOffscreen -and $_.Current.ClassName -ceq '#32770' -and
            $_.Current.Name -match '^(Open( File)?|打开)(\s.*)?$' } |
            Group-Object { $_.Current.NativeWindowHandle } | ForEach-Object { $_.Group[0] })
        if ($found.Count -eq 1) { $dialog = $found[0]; break }
        Start-Sleep -Milliseconds 150
    } while ([DateTime]::UtcNow -lt $dialogDeadline)
    if ($null -eq $dialog) { throw "missing product window #32770 Open" }
    $deadline = [DateTime]::UtcNow.AddSeconds(6)
    do {
        $allEdits = @(Get-ChildrenOfType $dialog ([Windows.Automation.ControlType]::Edit) |
            Where-Object { $_.Current.ProcessId -eq $Product })
        $edits = @($allEdits | Where-Object { $_.Current.AutomationId -eq '1148' })
        if ($edits.Count -eq 0) {
            $edits = @($allEdits | Where-Object { $_.Current.Name -match '^(File name|文件名)' })
        }
        if ($edits.Count -eq 0) {
            $edits = @($allEdits | Where-Object { $_.Current.AutomationId -eq '1001' })
        }
        $open = @(Get-ChildrenOfType $dialog ([Windows.Automation.ControlType]::Button) |
            Where-Object { $_.Current.ProcessId -eq $Product -and $_.Current.AutomationId -eq '1' -and
                $_.Current.Name -match '^(Open|打开)' })
        if ($edits.Count -eq 1 -and $open.Count -eq 1) { break }
        Start-Sleep -Milliseconds 150
    } while ([DateTime]::UtcNow -lt $deadline)
    if ($edits.Count -ne 1 -or $open.Count -ne 1) { throw 'file picker controls' }
    $edits[0].SetFocus()
    $value = $edits[0].GetCurrentPattern([Windows.Automation.ValuePattern]::Pattern)
    $value.SetValue($fixture.FullName)
    if ($value.Current.Value -cne $fixture.FullName -or $dialog.Current.ProcessId -ne $Product -or
        $dialog.Current.ClassName -cne '#32770') { throw 'file picker scope' }
    $result.dialog = $dialog.Current.Name
    $result.fixture = $fixture.Name
    $result.sha256 = (Get-FileHash -LiteralPath $fixture.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $open[0].GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
} elseif ($Action -eq 'accept') {
    $main = Wait-ProductWindow '.' '^In Line.*排着呢'
    try { $main.SetFocus() } catch [InvalidOperationException] {}
    Start-Sleep -Milliseconds 150
    $point = $env:RO4_CENTER | ConvertFrom-Json
    [BackupUi]::ClickAccept([IntPtr]$main.Current.NativeWindowHandle,$Product,$point.x,$point.y)
    $result.clicked = $point
} elseif ($Action -in @('auto','mixed','cleanup','failure','import','batch','detail','plan')) {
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
