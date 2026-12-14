$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
$OutputEncoding=[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$branch='diagnostics/v050-f5-r1-phase6-20261214'
$candidate='73bbc2c3eca0b6dc1b31fa2e06055226a8add361'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -cne 'bluntvoice/In-Line' -or
    $env:GITHUB_REF -cne "refs/heads/$branch" -or (git rev-parse HEAD) -cne $env:GITHUB_SHA -or
    ![Environment]::UserInteractive -or (Get-Process -Id $PID).SessionId -lt 1) {
    throw 'The Stage 4 About driver requires the authorized interactive hosted Windows job.'
}
$OutputDirectory=Join-Path $env:GITHUB_WORKSPACE 'final-evidence'
$proof=Get-Content -LiteralPath "$OutputDirectory/provenance.json" -Raw | ConvertFrom-Json
if($proof.candidate -cne $candidate -or $proof.driver -cne $env:GITHUB_SHA -or
    (Get-FileHash -LiteralPath $proof.installer).Hash -cne $proof.digest){
    throw 'Stage 4 installation proof mismatch.'
}

$tokens=$null;$errors=$null
$source=[Management.Automation.Language.Parser]::ParseFile((Join-Path $PSScriptRoot 'test-f5-native-nsis.ps1'),[ref]$tokens,[ref]$errors)
if($errors){throw 'Existing native helpers have unexpected syntax.'}
$helpers=@('Assert-Lab','Start-LabProgram','Wait-Lab','Window-List','Get-ProductWindow','Get-ReadyMainWindow','Get-WebControl',
    'Invoke-LabControl','Focus-VerifiedProduct','Click-InstalledGui','Describe-ProductControls','Find-TrayControl',
    'Find-ProductQuitMenu','Exit-FromTray','Save-WizardSnapshot')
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
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class AboutNative {
  [StructLayout(LayoutKind.Sequential)]
  public struct Rect { public int Left, Top, Right, Bottom; }
  [DllImport("user32.dll")]
  public static extern bool GetWindowRect(IntPtr window, out Rect rect);
  [DllImport("user32.dll")]
  public static extern bool GetClientRect(IntPtr window, out Rect rect);
  [DllImport("user32.dll")]
  public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
  [DllImport("dwmapi.dll")]
  public static extern int DwmGetWindowAttribute(IntPtr window, uint attr, out Rect rect, uint size);
  [DllImport("user32.dll", SetLastError = true)]
  public static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
  [DllImport("user32.dll")]
  public static extern bool ShowWindowAsync(IntPtr window, int command);
}
'@

$lab=Join-Path $env:RUNNER_TEMP ('inline-phase4-'+[guid]::NewGuid().ToString('N'))
$install=Join-Path $lab 'install'
$app=Join-Path $install 'in-line.exe'
$checks=[Collections.Generic.List[object]]::new()
$processes=[Collections.Generic.List[object]]::new()
$rules=[Collections.Generic.List[string]]::new()
$result=@{candidate=$candidate;driver=$env:GITHUB_SHA;checks=$checks;processes=$processes;image=$env:ImageVersion;
    evidence=@{};scales=@();dpi=@();failure=$null}
$gui=$null
$profiles=@()

function Read-NativeControls($Window,[switch]$Visible) {
    $nodes=$Window.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.Condition]::TrueCondition)
    foreach($node in $nodes){
        try {
            $item=$node.Current
            if($item.Name -and (!$Visible -or !$item.IsOffscreen)){
                [pscustomobject]@{name=$item.Name;type=$item.ControlType.ProgrammaticName;node=$node;id=$item.AutomationId}
            }
        } catch [Windows.Automation.ElementNotAvailableException] {}
    }
}
function Show-About {
    Click-InstalledGui $gui.Id '^关于$'
    Wait-Lab {@(Read-NativeControls (Get-ProductWindow $gui.Id) | Where-Object name -ceq '更新日志').Count -gt 0} 15 'The live About changelog did not appear.'
}
function Read-AboutNames([switch]$Visible){
    @(Read-NativeControls (Get-ProductWindow $gui.Id) -Visible:$Visible | ForEach-Object name)
}
function Save-AboutEvidence([string]$name){
    Focus-VerifiedProduct $gui.Id
    $window=Get-ProductWindow $gui.Id
    Describe-ProductControls $window $name
    $handle=[IntPtr]$window.Current.NativeWindowHandle
    $previous=[AboutNative]::SetThreadDpiAwarenessContext([IntPtr](-4))
    if($previous -eq [IntPtr]::Zero){throw 'Could not request physical coordinates for evidence.'}
    try{
        $frame=[AboutNative+Rect]::new()
        Assert-Lab ([AboutNative]::DwmGetWindowAttribute($handle,9,[ref]$frame,16) -eq 0) 'Read the real physical DWM frame.'
        $display=[Windows.Forms.Screen]::FromHandle($handle).Bounds
        $width=$frame.Right-$frame.Left
        $height=$frame.Bottom-$frame.Top
        Assert-Lab ($width -gt 0 -and $height -gt 0 -and $frame.Left -ge $display.Left -and $frame.Top -ge $display.Top -and
            $frame.Right -le $display.Right -and $frame.Bottom -le $display.Bottom) 'The complete physical app frame fits inside the actual hosted display.'
        $bitmap=[Drawing.Bitmap]::new($width,$height)
        $graphics=[Drawing.Graphics]::FromImage($bitmap)
        try{
            $graphics.CopyFromScreen($frame.Left,$frame.Top,0,0,$bitmap.Size)
            $bitmap.Save((Join-Path $OutputDirectory "$name.png"),[Drawing.Imaging.ImageFormat]::Png)
        }finally{$graphics.Dispose();$bitmap.Dispose()}
        $screen=@{file="$name.png";width=$width;height=$height;x=$frame.Left;y=$frame.Top;
            dpi=[F5WizardNative]::GetDpiForWindow($handle);displayWidth=$display.Width;displayHeight=$display.Height}
    }finally{[void][AboutNative]::SetThreadDpiAwarenessContext($previous)}
    $result.evidence[$name]=$screen
    $screen
}
function Scroll-About([switch]$Top,[int]$Notches=20){
    Focus-VerifiedProduct $gui.Id
    $bounds=(Get-ProductWindow $gui.Id).Current.BoundingRectangle
    $screen=[Windows.Forms.Screen]::PrimaryScreen.Bounds
    [void][F5WizardNative]::SetPhysicalCursorPos([int][Math]::Min($screen.Width-15,$bounds.X+$bounds.Width*.78),[int][Math]::Min($screen.Height-30,$bounds.Y+$bounds.Height*.57))
    $delta=[uint32]($Notches*120)
    [F5WizardNative]::mouse_event(0x0800,0,0,$(if($Top){$delta}else{[uint32](0x100000000-$delta)}),[UIntPtr]::Zero)
    Start-Sleep -Milliseconds 450
}
function Find-VersionArea {
    Scroll-About -Top
    for($tries=0;$tries -lt 5;$tries++){
        $visible=Read-AboutNames -Visible
        if(($visible -contains '软件版本') -and ($visible -contains '检查更新')){return $true}
        Scroll-About -Notches 2
    }
    return $false
}
function Test-AboutScroll([string]$name){
    Assert-Lab (Find-VersionArea) 'The original version area and update control are reachable in the native page.'
    $screen=Save-AboutEvidence "$name-top"
    Scroll-About
    $bottom=Read-AboutNames -Visible
    Assert-Lab ((($bottom -join ' ') -match 'GNU General Public License') -and (($bottom -join ' ') -match '能够准确关联的作废办理')) 'The long changelog and original license are visible at the bottom.'
    [void](Save-AboutEvidence "$name-bottom")
    Assert-Lab (Find-VersionArea) 'The same page returned to the version area.'
    $screen
}
function Set-NarrowWindow {
    $window=Get-ProductWindow $gui.Id
    $window.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState([Windows.Automation.WindowVisualState]::Normal)
    Start-Sleep -Milliseconds 250
    $handle=[IntPtr]$window.Current.NativeWindowHandle
    $dpi=[F5WizardNative]::GetDpiForWindow($handle)
    $outer=[AboutNative+Rect]::new()
    $client=[AboutNative+Rect]::new()
    Assert-Lab ([AboutNative]::GetWindowRect($handle,[ref]$outer) -and [AboutNative]::GetClientRect($handle,[ref]$client)) 'Measured the actual window and client dimensions.'
    $expectedWidth=[int][Math]::Ceiling(980*$dpi/96)
    $expectedHeight=[int][Math]::Ceiling(660*$dpi/96)
    $width=$expectedWidth+$outer.Right-$outer.Left-$client.Right
    $height=$expectedHeight+$outer.Bottom-$outer.Top-$client.Bottom
    Assert-Lab ([AboutNative]::SetWindowPos($handle,[IntPtr]::Zero,6,6,$width,$height,0x14)) 'Applied the configured minimum client size to the actual OS window.'
    Start-Sleep -Milliseconds 500
    Assert-Lab ([AboutNative]::GetClientRect($handle,[ref]$client) -and
        [Math]::Abs($client.Right-$expectedWidth) -le 2 -and [Math]::Abs($client.Bottom-$expectedHeight) -le 2) 'Measured native client dimensions match the configured minimum.'
    $result.minimum=@($result.minimum|Where-Object {$_})+@(@{dpi=$dpi;clientWidth=$client.Right;clientHeight=$client.Bottom})
}
function Set-AppScale([int]$index){
    Click-InstalledGui $gui.Id '^软件设置$'
    $expected=(100+$index*10).ToString()
    $database=Join-Path $env:APPDATA 'in-line/inline.db'
    $readScale=@'
const { DatabaseSync } = require("node:sqlite");
const db = new DatabaseSync(process.argv[1], { readOnly: true });
console.log(db.prepare("SELECT value FROM settings WHERE key='ui_scale'").get()?.value ?? "100");
db.close();
'@
    for($attempt=0;$attempt -lt 8;$attempt++){
        $saved=[int](node -e $readScale $database)
        if($saved -eq [int]$expected){break}
        $control=Get-WebControl $gui.Id '^界面大小$' 'ComboBox'
        Focus-VerifiedProduct $gui.Id
        $control.SetFocus()
        Start-Sleep -Milliseconds 250
        [Windows.Forms.SendKeys]::SendWait($(if($saved -lt [int]$expected){'{DOWN}'}else{'{UP}'}))
        Start-Sleep -Milliseconds 850
    }
    Wait-Lab {(node -e $readScale $database) -ceq $expected} 14 "The actual app setting did not persist $expected percent."
    Show-About
    $result.scales+=@{selected=$expected;window=(Test-AboutScroll "app-scale-$expected")}
}
function Start-ProductOffline {
    $script:profiles=@(Get-NetFirewallProfile | Where-Object Enabled -ne 'True' | Select-Object -ExpandProperty Name)
    foreach($profile in $profiles){Set-NetFirewallProfile -Profile $profile -Enabled True}
    Assert-Lab (@(Get-NetFirewallProfile | Where-Object Enabled -ne 'True').Count -eq 0) 'Firewall enforcement is active in the hosted test environment.'
    $descendants=@(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'")
    $ids=@($gui.Id)
    do {
        $next=@($descendants|Where-Object {$_.ParentProcessId -in $ids -and $_.ProcessId -notin $ids})
        $ids+=@($next.ProcessId)
    } while($next.Count)
    $browser=@($descendants|Where-Object {$_.ProcessId -in $ids -and $_.ExecutablePath -match '\\Microsoft\\EdgeWebView\\Application\\'}|Select-Object -ExpandProperty ExecutablePath -Unique)
    Assert-Lab ($browser.Count -eq 1) 'Located the browser engine of the verified installed process.'
    foreach($program in @($app)+$browser){
        $name='In-Line-Phase4-Offline-'+[guid]::NewGuid().ToString('N')
        $rules.Add($name)
        New-NetFirewallRule -Name $name -DisplayName $name -Action Block -Direction Outbound -Profile Any -Program $program | Out-Null
        $rule=Get-NetFirewallRule -Name $name
        Assert-Lab ($rule.Action -eq 'Block' -and $rule.Direction -eq 'Outbound' -and
            ($rule|Get-NetFirewallApplicationFilter).Program -ieq $program) 'Verified the effective per-program offline test rule.'
    }
    $result.offline=@{programs=@($app)+$browser;rules=@($rules);profiles=@(Get-NetFirewallProfile|Select-Object Name,Enabled)}
}
function Set-HostedScale([int]$percent){
    Start-Process 'ms-settings:display' -WindowStyle Normal
    $until=[DateTime]::UtcNow.AddSeconds(22)
    $picker=$null
    do{
        foreach($window in (Window-List)){
            try {
                $state=$window.Current
                if($state.IsOffscreen -or !$state.NativeWindowHandle){continue}
                $owner=Get-Process -Id $state.ProcessId -ErrorAction SilentlyContinue
                if(!$owner -or $owner.SessionId -ne $gui.SessionId -or $owner.ProcessName -notin 'SystemSettings','ApplicationFrameHost'){continue}
                $controls=@(Read-NativeControls $window)
                $picker=$controls|Where-Object {$_.type -ceq 'ControlType.ComboBox' -and
                    ($_.id -match 'scale' -or $_.name -match 'scale|size of text|缩放')}|Select-Object -First 1
                if($picker){
                    $settings=$window
                    [void][F5WizardNative]::SetForegroundWindow([IntPtr]$state.NativeWindowHandle)
                    break
                }
            }catch [Windows.Automation.ElementNotAvailableException]{}
        }
        if(!$picker){Start-Sleep -Milliseconds 250}
    } while(!$picker -and [DateTime]::UtcNow -lt $until)
    if(!$picker){throw "Hosted Display Settings has no owned scale control for $percent percent."}
    $controls|Select-Object name,type,id|ConvertTo-Json -Depth 4|Set-Content -LiteralPath "$OutputDirectory/display-settings-$percent-uia.json" -Encoding UTF8
    $expand=$picker.node.GetCurrentPattern([Windows.Automation.ExpandCollapsePattern]::Pattern)
    $expand.Expand()
    Start-Sleep -Milliseconds 650
    [Windows.Automation.Condition[]]$matching=@("$percent%","$percent% (Recommended)","$percent%（推荐）","$percent% (推荐)"|ForEach-Object {
        [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty,$_)
    })
    $options=[Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Descendants,[Windows.Automation.OrCondition]::new($matching))
    $selected=$null
    foreach($option in $options){
        $state=$option.Current
        $owner=Get-Process -Id $state.ProcessId -ErrorAction SilentlyContinue
        if($owner -and $owner.ProcessName -in 'SystemSettings','ApplicationFrameHost' -and $owner.SessionId -eq $gui.SessionId -and !$state.IsOffscreen -and
            $option.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern,[ref]$selected)){break}
    }
    if(!$selected){$expand.Collapse();throw "Hosted Display Settings lacks a selectable $percent percent scale."}
    $selected.Select()
    $expected=[int](96*$percent/100)
    Wait-Lab {
        $window=Get-ProductWindow $gui.Id
        $window -and [F5WizardNative]::GetDpiForWindow([IntPtr]$window.Current.NativeWindowHandle) -eq $expected
    } 15 "The actual app HWND did not report $expected DPI after the Windows Display setting."
    $settings.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()
}
function Test-RealDpi([int]$currentDpi){
    Assert-Lab ($currentDpi -eq 96) 'The baseline native HWND reports 96 DPI.'
    $handle=[IntPtr](Get-ProductWindow $gui.Id).Current.NativeWindowHandle
    try{
        Set-HostedScale 125
        [uint32]$owner=0
        [void][F5WizardNative]::GetWindowThreadProcessId($handle,[ref]$owner)
        Assert-Lab ($owner -eq $gui.Id) 'The same installed GUI owns the native window after the DPI switch.'
        Assert-Lab ([AboutNative]::ShowWindowAsync($handle,3)) 'Activated the verified GUI window while Windows Settings was closing.'
        Wait-Lab {
            $window=Get-ProductWindow $gui.Id
            $pattern=$null
            $window -and $window.TryGetCurrentPattern([Windows.Automation.WindowPattern]::Pattern,[ref]$pattern) -and
                $pattern.Current.WindowVisualState -eq [Windows.Automation.WindowVisualState]::Maximized
        } 12 'The original About window did not return to the foreground at high DPI.'
        $second=Test-AboutScroll 'second-native-dpi'
        $logicalWidth=[int]($second.width*96/$second.dpi)
        Assert-Lab ($second.dpi -eq 120 -and $logicalWidth -le 980) 'The native 120 DPI window fit the small hosted display at its effective narrow width.'
        $second.effectiveWidthAt96Dpi=$logicalWidth
        $result.dpi+=$second
    }finally{
        $measured=[F5WizardNative]::GetDpiForWindow($handle)
        if($measured -gt 0 -and $measured -ne $currentDpi){
            Set-HostedScale 100
            [void][AboutNative]::ShowWindowAsync($handle,3)
            Wait-Lab {Get-ProductWindow $gui.Id} 12 'The original About window did not return after resetting DPI.'
        }
    }
}

try {
    [void][IO.Directory]::CreateDirectory($lab)
    $wizard=Start-LabProgram $proof.installer @('/S',"/D=$install") 'install' $lab
    Assert-Lab ($wizard.WaitForExit(120000) -and $wizard.ExitCode -eq 0) 'The verified candidate NSIS completed an actual installation.'
    foreach($record in $proof.payload.records){
        Assert-Lab ((Get-FileHash -LiteralPath (Join-Path $install ($record.name+'.exe'))).Hash -eq $record.sha256) "Installed image identity for $($record.name)."
    }
    $result.buildInfo=(& $app --build-info | ConvertFrom-Json)
    Assert-Lab ($result.buildInfo.data.build.exactCommit -ceq $candidate) 'The installed GUI reports the exact build commit.'
    $gui=Start-LabProgram $app @() 'main' $lab
    Wait-Lab {Get-ReadyMainWindow $gui.Id} 45 'The physical installed GUI did not load.'
    (Get-ProductWindow $gui.Id).GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState([Windows.Automation.WindowVisualState]::Maximized)
    Show-About
    $names=Read-AboutNames
    $result.pageOrder=$names
    $log = ((Get-Content (Join-Path $env:GITHUB_WORKSPACE 'CHANGELOG.md') -Raw) -split '(?m)^## \[0\.5\.0\]\s*$')[1] -split '(?m)^## ' | Select-Object -First 1
    $sections=@($log -split '\r?\n' | ForEach-Object {
        (($_.Trim() -replace '^(?:#{3,4}|-|[0-9]+\.)\s+', '') -replace '\*\*|\\$','').Trim()
    } | Where-Object {$_})
    $accessible=($names -join '') -replace '\s+',''
    $position=0
    foreach($section in $sections){
        $needle=$section -replace '\s+',''
        $index=$accessible.IndexOf($needle,$position,[StringComparison]::Ordinal)
        Assert-Lab ($index -ge $position) "Installed text matches repository in order: $section"
        $position=$index+$needle.Length
    }
    Assert-Lab ($sections.Count -eq 18) 'The installed current-version changelog includes all accepted topics.'
    $result.matchedSections=$sections
    $versionIndex=[Array]::IndexOf($names,'软件版本')
    $changelogIndex=[Array]::IndexOf($names,'更新日志')
    $firstHeading=[Array]::IndexOf($names,'安装与升级')
    $secondHeading=[Array]::IndexOf($names,'事项时间线')
    Assert-Lab ($versionIndex -ge 0 -and $changelogIndex -gt $versionIndex -and
        $firstHeading -gt $changelogIndex -and $secondHeading -gt $firstHeading -and
        $names -contains 'v0.5.0' -and ($names -join ' ') -match '六朝声' -and
        ($names -join ' ') -notmatch 'v0\.4\.0') 'The native page had the author, current version and correct changelog heading order.'
    [Windows.Forms.Clipboard]::Clear()
    Click-InstalledGui $gui.Id '^复制地址$'
    Wait-Lab {
        try {
            (Get-Clipboard -Raw -ErrorAction Stop) -ceq 'https://github.com/bluntvoice/In-Line'
        } catch {
            $result.clipboardTransientError=$_.Exception.Message
            $false
        }
    } 12 'Actual project address copy did not reach the clipboard.'
    $result.copiedAddress='https://github.com/bluntvoice/In-Line'
    [Windows.Forms.Clipboard]::Clear()
    [void](Test-AboutScroll 'normal')
    Start-ProductOffline
    Exit-FromTray $gui
    $gui=Start-LabProgram $app @() 'offline-main' $lab
    Wait-Lab {Get-ReadyMainWindow $gui.Id} 45 'The verified installed app did not start while offline.'
    (Get-ProductWindow $gui.Id).GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).SetWindowVisualState([Windows.Automation.WindowVisualState]::Maximized)
    Show-About
    [void](Test-AboutScroll 'offline')
    Click-InstalledGui $gui.Id '^检查更新$'
    Wait-Lab {
        $visible=Read-AboutNames -Visible
        ($visible -contains '检查更新') -and (($visible -join ' ') -match '检查更新失败')
    } 38 'The actual update control did not report the expected offline failure.'
    [void](Save-AboutEvidence 'offline-update-result')
    Set-NarrowWindow
    $first=Test-AboutScroll 'native-minimum'
    $result.dpi+=$first
    Test-RealDpi $first.dpi
    Set-NarrowWindow
    foreach($index in 1..5){Set-AppScale $index}
    Set-AppScale 0
    Exit-FromTray $gui
    $gui=$null
} catch {
    $result.failure=@{message=$_.Exception.Message;stack=$_.ScriptStackTrace}
    if($gui -and !$gui.HasExited){try{[void](Save-AboutEvidence 'failure')}catch{}}
    throw
} finally {
    foreach($rule in $rules){Remove-NetFirewallRule -Name $rule -ErrorAction Continue}
    foreach($profile in $profiles){Set-NetFirewallProfile -Profile $profile -Enabled False -ErrorAction Continue}
    $result|ConvertTo-Json -Depth 30|Set-Content -LiteralPath "$OutputDirectory/results.json" -Encoding UTF8
    if($gui -and !$gui.HasExited -and $gui.Path -ceq $app){$gui.Kill();[void]$gui.WaitForExit(10000)}
}
