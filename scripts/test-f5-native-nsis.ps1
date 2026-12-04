[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('single','multiple','desktop','tray','uninstall','foreign-user','retry','v8','v15','v16')][string]$Scenario,
    [Parameter(Mandatory)][ValidatePattern('^[a-f0-9]{40}$')][string]$ProductCommit,
    [Parameter(Mandatory)][string]$PackageDirectory,
    [Parameter(Mandatory)][string]$OutputDirectory
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
    $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -ne 'bluntvoice/In-Line' -or
    ($env:GITHUB_REF -ne 'refs/heads/codex/v050-f1-f2-f3' -and
        !($env:GITHUB_REF -ceq 'refs/heads/diagnostics/v050-f5-r1-phase1-20261204' -and
          $ProductCommit -ceq $env:GITHUB_SHA -and (git rev-parse HEAD) -ceq $ProductCommit -and
          $env:F5_R1_CANDIDATE_TREE -cmatch '^[a-f0-9]{40}$' -and
          (git rev-parse 'HEAD^{tree}') -ceq $env:F5_R1_CANDIDATE_TREE -and
          (Test-Path -LiteralPath (Join-Path $OutputDirectory 'provenance.json') -PathType Leaf)))) {
    throw 'F5 native acceptance requires the approved hosted Windows workflow.'
}
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class F5WizardNative {
    [DllImport("user32.dll", SetLastError=true)]
    public static extern bool PostMessage(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll", SetLastError=true)]
    public static extern int GetDlgCtrlID(IntPtr control);
    [DllImport("user32.dll")]
    public static extern IntPtr GetAncestor(IntPtr window, uint kind);
}
'@

$lab = Join-Path $env:RUNNER_TEMP ('inline-f5-' + [guid]::NewGuid().ToString('N'))
$install = Join-Path $lab 'install'
$database = Join-Path $env:APPDATA 'in-line/inline.db'
$registry = 'HKCU:/Software/Microsoft/Windows/CurrentVersion/Uninstall/In Line'
$checks = [Collections.Generic.List[object]]::new()
$processes = [Collections.Generic.List[object]]::new()
$operations = [Collections.Generic.List[object]]::new()
$result = [ordered]@{
    scenario=$Scenario; candidateCommit=$ProductCommit; harnessCommit=$env:GITHUB_SHA
    image="$env:ImageOS/$env:ImageVersion"; packageSha256=$null
    checks=$checks; processes=$processes; operations=$operations; failure=$null; databaseChecks=@()
}

function Assert-Lab([bool]$Condition, [string]$Label) {
    $checks.Add(@{label=$Label; passed=$Condition})
    if (!$Condition) { throw $Label }
}
function Read-Hash([string]$Path) {
    (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
}
function Start-LabProgram([string]$Path, [string[]]$Arguments, [string]$Tag, [string]$TempRoot, [hashtable]$Grant) {
    $info = [Diagnostics.ProcessStartInfo]::new($Path)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = Split-Path -Parent $Path
    $info.Environment['TMP'] = $TempRoot
    $info.Environment['TEMP'] = $TempRoot
    foreach ($key in @($info.Environment.Keys)) {
        if ($key -match 'TOKEN|SECRET|PASSWORD|CREDENTIAL|^IN_LINE_MCP_') { [void]$info.Environment.Remove($key) }
    }
    if ($Grant) {
        $info.Environment['IN_LINE_MCP_CLIENT_ID'] = $Grant.clientId
        $info.Environment['IN_LINE_MCP_TOKEN'] = $Grant.token
    }
    foreach ($argument in $Arguments) { $info.ArgumentList.Add($argument) }
    if ($Tag -in @('mcp','cli-input')) {
        $info.CreateNoWindow = $true
        $info.RedirectStandardInput = $true
        $info.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
        $info.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
        $info.StandardErrorEncoding = [Text.UTF8Encoding]::new($false)
        $info.RedirectStandardOutput = $true
        $info.RedirectStandardError = $true
    }
    $process = [Diagnostics.Process]::Start($info)
    $processes.Add(@{tag=$Tag; pid=$process.Id; image=(Split-Path -Leaf $Path); started=$process.StartTime.ToUniversalTime().ToString('o')})
    return $process
}
function Wait-Lab([scriptblock]$Probe, [int]$Seconds, [string]$Label) {
    $until = [DateTime]::UtcNow.AddSeconds($Seconds)
    do {
        if (& $Probe) { return }
        Start-Sleep -Milliseconds 180
    } while ([DateTime]::UtcNow -lt $until)
    throw $Label
}
function Window-List {
    $root = [Windows.Automation.AutomationElement]::RootElement
    $root.FindAll([Windows.Automation.TreeScope]::Children, [Windows.Automation.Condition]::TrueCondition)
}
function Get-ProductWindow([int]$ProcessId) {
    foreach ($window in (Window-List)) {
        try {
            $state = $window.Current
            if ($state.ProcessId -eq $ProcessId -and !$state.IsOffscreen -and $state.Name -eq 'In Line｜排着呢') {
                return $window
            }
        } catch [Windows.Automation.ElementNotAvailableException] {}
    }
}
function Get-ReadyMainWindow([int]$ProcessId) {
    $window = Get-ProductWindow $ProcessId
    if (!$window) { return }
    foreach ($node in $window.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)) {
        try {
            $state = $node.Current
            if ($state.ControlType -eq [Windows.Automation.ControlType]::Button -and
                $state.IsEnabled -and !$state.IsOffscreen -and $state.Name -match '^新增取号') { return $window }
        } catch [Windows.Automation.ElementNotAvailableException] {}
    }
}
function Wizard-Button($Window, [string]$Pattern) {
    $matches = foreach ($node in $Window.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)) {
        try {
            $state = $node.Current
            $label = ([string]$state.Name).Replace('&','').Trim()
            if ($state.ControlType -eq [Windows.Automation.ControlType]::Button -and $state.ClassName -eq 'Button' -and $state.IsEnabled -and
                !$state.IsOffscreen -and $label -match $Pattern -and $state.NativeWindowHandle) {
                $node
            }
        } catch [Windows.Automation.ElementNotAvailableException] {}
    }
    if (@($matches).Count -eq 1) { return $matches[0] }
}
function Describe-Wizard($Window) {
    try {
        $top = $Window.Current
        $labels = foreach ($node in $Window.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)) {
            try {
                $item = $node.Current
                if (!$item.IsOffscreen -and $item.Name -and
                    $item.ControlType -in @([Windows.Automation.ControlType]::Text, [Windows.Automation.ControlType]::Button, [Windows.Automation.ControlType]::RadioButton)) {
                    @{name=$item.Name; id=$item.AutomationId; enabled=$item.IsEnabled; control=$item.ControlType.ProgrammaticName}
                }
            } catch [Windows.Automation.ElementNotAvailableException] {}
        }
        return @{window=$top.Name; pid=$top.ProcessId; className=$top.ClassName; controls=@($labels | Select-Object -First 20)}
    } catch [Windows.Automation.ElementNotAvailableException] { return $null }
}
function Press-WizardButton($Button) {
    if (![F5WizardNative]::PostMessage([IntPtr]$Button.Current.NativeWindowHandle, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero)) {
        throw 'Cannot invoke the verified visible wizard button.'
    }
}
function Read-Receipt([string]$TempRoot) {
    foreach ($file in Get-ChildItem -LiteralPath $TempRoot -File -Filter 'In-Line-install-*.json') {
        try {
            $entry = Get-Content -LiteralPath $file.FullName -Raw | ConvertFrom-Json
            [ordered]@{
                reason=$entry.Reason; code=$entry.Code; rolledBack=$entry.RolledBack; message=$entry.Message
                holders=@($entry.Holders | ForEach-Object { @{pid=$_.Pid; confirmed=$_.IdentityConfirmed} })
            }
        } catch [System.IO.IOException] {}
    }
}
function Run-Wizard([string]$Exe, [string]$Label, [string]$Mode, [string]$Consent = '', [scriptblock]$BeforeRetry) {
    $temp = Join-Path $lab ('attempt-' + $operations.Count)
    [void][IO.Directory]::CreateDirectory($temp)
    $arguments = switch ($Mode) {
        silent { @('/S', "/D=$install") }
        install { @("/D=$install") }
        uninstall { @() }
    }
    $program = Start-LabProgram $Exe $arguments "wizard-$Mode" $temp
    $action = [ordered]@{label=$Label; mode=$Mode; pid=$program.Id; childPids=@(); exitCode=$null; consent=$null; buttons=@(); receipts=@(); windows=@(); lastWindows=@(); pauses=@()}
    $operations.Add($action)
    $cliInput = $null
    if ($Mode -eq 'silent') {
        Assert-Lab ($program.WaitForExit(120000)) "$Label completed"
    } else {
        $until = [DateTime]::UtcNow.AddSeconds(110)
        $lastButton = ''
        $lastPress = [DateTime]::MinValue
        $lastPauseReceiptCount = 0
        $uninstallerBodies = @{}
        do {
            if ($Mode -eq 'uninstall' -and !$uninstallerBodies.Count) {
                $descendants = Get-CimInstance Win32_Process -Filter "ParentProcessId=$($program.Id)"
                foreach ($body in $descendants) {
                    if ($body.ExecutablePath -and $body.ExecutablePath.StartsWith($temp + '\', [StringComparison]::OrdinalIgnoreCase)) {
                        $child = Get-Process -Id $body.ProcessId -ErrorAction SilentlyContinue
                        if ($child -and $child.StartTime -ge $program.StartTime) {
                            $uninstallerBodies[$child.Id] = $child
                            $action.childPids += $child.Id
                        }
                    }
                }
            }
            foreach ($window in (Window-List)) {
                try {
                    $state = $window.Current
                    if ($state.IsOffscreen) { continue }
                    if ($state.Name -ceq 'In Line 安装维护') {
                        $helper = Get-Process -Id $state.ProcessId -ErrorAction SilentlyContinue
                        if (!$helper -or !$helper.Path -or
                            (Split-Path -Leaf $helper.Path) -ne 'inline-maintenance-consent.exe' -or
                            !$helper.Path.StartsWith($temp + '\', [StringComparison]::OrdinalIgnoreCase)) { continue }
                        Assert-Lab ($Consent -in @('yes','no')) "$Label requested interactive confirmation as expected"
                        if (!$action.consent) {
                            $pattern = if ($Consent -eq 'yes') { '^(Yes|是)(\s*\([YN]\))?$' } else { '^(No|否)(\s*\([YN]\))?$' }
                            $button = Wizard-Button $window $pattern
                            if ($button) {
                                if ($Scenario -eq 'multiple' -and $Consent -eq 'yes') {
                                    foreach ($retry in 1..3) {
                                        $attempt = Start-LabProgram (Join-Path $install 'in-line-mcp.exe') @() 'mcp' $lab
                                        $script:clients.Add($attempt)
                                        Assert-Lab ($attempt.WaitForExit(4500) -and $attempt.ExitCode -eq 78 -and
                                            $attempt.StandardOutput.ReadToEnd().Length -eq 0 -and
                                            $attempt.StandardError.ReadToEnd() -match '安装事务尚未完成') "host relaunch $retry hit the live maintenance barrier"
                                    }
                                }
                                if ($cliInput) {
                                    Assert-Lab (!$cliInput.HasExited) 'in-flight CLI was alive when consent was obtained'
                                }
                                if ($Label -eq 'authorized write during install') {
                                    $request = @{jsonrpc='2.0';id=103;method='tools/call';params=@{name='manage_business_data';arguments=@{
                                        action='backup';idempotencyKey='f5-active-backup-during-install';reason='安装期间排空实际合成备份'
                                        intent=@{summary='隔离环境中的合成备份';explicitUserRequest=$true;confirmedRealWork=$true}
                                    }}}
                                    $script:drainClient.StandardInput.WriteLine(($request | ConvertTo-Json -Depth 10 -Compress))
                                    $script:drainClient.StandardInput.Flush()
                                    $script:writeResult = $script:drainClient.StandardOutput.ReadLineAsync()
                                    if ($script:writeResult.Wait(50)) {
                                        $early = ($script:writeResult.Result | ConvertFrom-Json).result.structuredContent
                                        throw ('Backup returned before the maintenance confirmation with status '+$early.status+'/'+$early.error.code)
                                    }
                                    Assert-Lab ($true) 'authorized backup is still in flight before consent'
                                }
                                Press-WizardButton $button
                                $action.consent = @{choice=$Consent; pid=$helper.Id; title=$state.Name}
                                if ($Label -eq 'authorized write during install') {
                                    Assert-Lab (!$script:writeResult.IsCompleted -and !$script:drainClient.HasExited) 'original MCP is still serving the backup when consent is sent'
                                    Assert-Lab ($script:writeResult.Wait(30000)) 'original MCP returned its in-flight backup response'
                                    $body = ($script:writeResult.Result | ConvertFrom-Json).result.structuredContent
                                    if ($body.status -ne 'ok') { throw ('In-flight backup returned '+$body.error.code) }
                                    $archiveName = $body.data.artifactName
                                    Assert-Lab ($archiveName -cmatch '^manual-mcp-[a-f0-9]+\.db$') 'authorized in-flight backup returned its real artifact receipt'
                                    $result.drainWrite = @{artifactName=$archiveName}
                                }
                                if ($cliInput) {
                                    $cliInput.StandardInput.Close()
                                    Assert-Lab ($cliInput.WaitForExit(10000)) 'CLI exited naturally after its input closed'
                                    $reply = $cliInput.StandardOutput.ReadToEnd() | ConvertFrom-Json
                                    Assert-Lab ($cliInput.ExitCode -ne 0 -and $reply.error.code -eq 'invalid_arguments') 'CLI produced its normal bounded input error'
                                    $action.cliExit = @{pid=$cliInput.Id;code=$cliInput.ExitCode;error=$reply.error.code}
                                }
                            }
                        }
                        continue
                    }
                    if ($state.ProcessId -ne $program.Id -and !$uninstallerBodies.ContainsKey([int]$state.ProcessId)) { continue }
                    if ($state.ClassName -ne '#32770') { continue }
                    $view = Describe-Wizard $window
                    if ($view) {
                        $action.lastWindows = @($action.lastWindows | Where-Object { $_.className -ne $view.className -or $_.window -ne $view.window })
                        $action.lastWindows += $view
                    }
                    $retryButton = Wizard-Button $window '^(Retry|重试)\s*(?:\([A-Za-z]\))?$'
                    if ($retryButton) {
                        $receipts = @(Read-Receipt $temp)
                        if ($receipts.Count -le $lastPauseReceiptCount) { continue }
                        $lastPauseReceiptCount = $receipts.Count
                        $cancelButton = Wizard-Button $window '^(Cancel|取消)\s*(?:\([A-Za-z]\))?$'
                        Assert-Lab ($Mode -eq 'install' -and $null -ne $cancelButton) "$Label paused the original installation wizard with Retry and Cancel"
                        $action.pauses += @{pid=$state.ProcessId; window=$view; receipts=$receipts}
                        if ($BeforeRetry) {
                            & $BeforeRetry $action.pauses.Count $receipts
                            $action.buttons += $retryButton.Current.Name
                            Press-WizardButton $retryButton
                        } else {
                            $action.buttons += $cancelButton.Current.Name
                            Press-WizardButton $cancelButton
                        }
                        continue
                    }
                    $button = Wizard-Button $window '^(Next|Install|Uninstall|Finish|Close|OK|下一步|安装|卸载|完成|关闭|确定)\s*(?:\([A-Za-z]\))?\s*[<>]?$'
                    if (!$button -and $view -and @($view.controls | Where-Object { $_.name -match '安装中止|卸载中止|Installation Aborted|Uninstallation Aborted' }).Count) {
                        $button = Wizard-Button $window '^(Cancel|取消)\s*(?:\([A-Za-z]\))?$'
                    }
                    if (!$button) { continue }
                    $name = $button.Current.Name
                    $key = "$($state.NativeWindowHandle)/$name"
                    if ($key -eq $lastButton -and ([DateTime]::UtcNow-$lastPress).TotalSeconds -lt 2) { continue }
                    if ($name -match 'Finish|完成') {
                        $action.successPage = [bool](@($view.controls | Where-Object { $_.name -match '成功安装|successfully installed' }).Count)
                        $action.targetExitSnapshot = @($targets | ForEach-Object {
                            @{pid=$_.Id; exited=$_.HasExited; code=if($_.HasExited){$_.ExitCode}else{$null}}
                        })
                        foreach ($checkbox in $window.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)) {
                            if ($checkbox.Current.ControlType -ne [Windows.Automation.ControlType]::CheckBox -or
                                !$checkbox.Current.IsEnabled -or $checkbox.Current.IsOffscreen) { continue }
                            $toggle = $null
                            if ($checkbox.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$toggle) -and
                                $toggle.Current.ToggleState -eq [Windows.Automation.ToggleState]::On) { $toggle.Toggle() }
                        }
                        $handle = [IntPtr]$button.Current.NativeWindowHandle
                        $parent = [F5WizardNative]::GetAncestor($handle, 2)
                        $id = [F5WizardNative]::GetDlgCtrlID($handle)
                        if ($parent -ne [IntPtr]$state.NativeWindowHandle -or $id -ne 1 -or !$action.successPage) {
                            throw 'Finish button is not linked to the verified success page.'
                        }
                        if (![F5WizardNative]::PostMessage($parent, 0x0111, [IntPtr]$id, $handle)) {
                            throw 'Cannot invoke the verified wizard completion command.'
                        }
                    } else {
                        if ($Scenario -eq 'multiple' -and $Mode -eq 'install' -and $Consent -eq 'yes' -and !$cliInput -and
                            $view.controls.name -contains '选择安装位置' -and $name -match 'Next|下一步') {
                            $cliExe = Join-Path $install 'in-line-cli.exe'
                            $cliInput = Start-LabProgram $cliExe @('data','backup','--format','json','--execute','--input','-') 'cli-input' $lab
                            $script:clients.Add($cliInput)
                            Assert-Lab (!$cliInput.WaitForExit(200)) 'real CLI is blocked waiting for synthetic input before preflight'
                        }
                        Press-WizardButton $button
                    }
                    if ($view) { $action.windows += $view }
                    $action.buttons += $name
                    $lastButton = $key
                    $lastPress = [DateTime]::UtcNow
                } catch [Windows.Automation.ElementNotAvailableException] {}
            }
            $activeChildren = @($uninstallerBodies.Values | Where-Object { !$_.HasExited })
            if ($program.HasExited -and ($Mode -ne 'uninstall' -or ($uninstallerBodies.Count -and !$activeChildren.Count))) { break }
            Start-Sleep -Milliseconds 180
        } while ([DateTime]::UtcNow -lt $until)
        $action.receipts = @(Read-Receipt $temp)
        Assert-Lab ($program.HasExited -and ($Mode -ne 'uninstall' -or ($uninstallerBodies.Count -gt 0 -and !$activeChildren.Count))) "$Label native wizard completed"
        if ($Consent) { Assert-Lab ($action.consent.choice -eq $Consent) "$Label real consent clicked" }
    }
    $action.exitCode = $program.ExitCode
    $action.receipts = @(Read-Receipt $temp)
    return $action
}
function Initialize-Mcp($Client, [int]$Number) {
    $request = @{jsonrpc='2.0';id=$Number;method='initialize';params=@{
        protocolVersion='2025-11-25';capabilities=@{};clientInfo=@{name='F5 合成连接';version='1'}
    }}
    $Client.StandardInput.WriteLine(($request | ConvertTo-Json -Depth 5 -Compress))
    $Client.StandardInput.Flush()
    $pending = $Client.StandardOutput.ReadLineAsync()
    Assert-Lab ($pending.Wait(15000)) "MCP $Number replied to initialize"
    $reply = $pending.Result | ConvertFrom-Json
    Assert-Lab ($reply.id -eq $Number -and $null -ne $reply.result.protocolVersion -and !$Client.HasExited) "MCP $Number remains connected"
}
function Probe-Mcp([string]$Executable, [int]$Number, [hashtable]$Grant) {
    $client = Start-LabProgram $Executable @() 'mcp' $lab $Grant
    $script:clients.Add($client)
    Initialize-Mcp $client $Number
    return $client
}
function Seed-SyntheticAuthorization {
    Add-Type -AssemblyName System.Security.Cryptography.ProtectedData
    $authPath = Join-Path $env:USERPROFILE '.in-line/mcp-security/authorization.dpapi'
    Wait-Lab { Test-Path -LiteralPath $authPath -PathType Leaf } 15 'host did not create an isolated authorization store'
    $scope = [Security.Cryptography.DataProtectionScope]::CurrentUser
    $bytes = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($authPath),$null,$scope)
    $token = [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(32)).ToLowerInvariant()
    $clientId = [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(32)).ToLowerInvariant()
    try {
        $state = [Text.Encoding]::UTF8.GetString($bytes) | ConvertFrom-Json
        Assert-Lab ($state.clients.Count -eq 0 -and $state.sid -eq [Security.Principal.WindowsIdentity]::GetCurrent().User.Value) 'authorization fixture is an empty synthetic current-user store'
        $digest = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes($token))).ToLowerInvariant()
        $rights = @{regularRead=$true;fullRead=$false;write=$true}
        $state.groups = $rights
        $state.clients = @(@{
            id=$clientId;name='F5 合成授权';kind='codex';tokenHash=$digest;revoked=$false
            permissions=$rights;scope=@{departments=@('海运业务部');taskTypes=$null}
        })
        $state.revision++
        $encoded = [Text.Encoding]::UTF8.GetBytes(($state | ConvertTo-Json -Depth 15 -Compress))
        try { [IO.File]::WriteAllBytes($authPath,[Security.Cryptography.ProtectedData]::Protect($encoded,$null,$scope)) }
        finally { [Array]::Clear($encoded) }
    } finally { [Array]::Clear($bytes) }
    return @{file=$authPath; digest=(Read-Hash $authPath); clientId=$clientId; token=$token}
}
function Invoke-McpTool($Client, [int]$Id, [string]$Tool, [hashtable]$Arguments) {
    $request = @{jsonrpc='2.0';id=$Id;method='tools/call';params=@{name=$Tool;arguments=$Arguments}}
    $Client.StandardInput.WriteLine(($request | ConvertTo-Json -Depth 9 -Compress))
    $Client.StandardInput.Flush()
    $pending = $Client.StandardOutput.ReadLineAsync()
    Assert-Lab ($pending.Wait(25000)) "authenticated MCP tool $Tool responded"
    $reply = $pending.Result | ConvertFrom-Json
    $envelope = $reply.result.structuredContent
    Assert-Lab ($reply.id -eq $Id -and !$reply.error -and !$reply.result.isError -and
        $envelope.status -eq 'ok' -and $null -ne $envelope.data) "authenticated MCP tool $Tool completed"
    return $envelope.data
}
function Verify-InstalledAuthorization([string]$Sidecar, [hashtable]$Grant) {
    $connected = Probe-Mcp $Sidecar 92 $Grant
    try {
        $connected.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
        $connected.StandardInput.Flush()
        $capabilities = Invoke-McpTool $connected 93 'get_capabilities' @{}
        Assert-Lab ($capabilities.clientId -eq $Grant.clientId) 'same synthetic authorization identity reconnected'
        Assert-Lab ($capabilities.permissions.write -and !$capabilities.permissions.fullRead) 'original restricted write permission is unchanged'
        Assert-Lab ($capabilities.scope.departments -contains '海运业务部') 'original Chinese department scope is unchanged'
        Assert-Lab ($capabilities.schemaVersion -eq 16 -and $capabilities.mcpVersion -eq 1) 'authenticated session retains schema 16 and MCP v1'
        $request = @{action='backup';idempotencyKey='f5-native-backup-privacy';reason='合成回归备份'
            intent=@{summary='合成回归备份';explicitUserRequest=$true;confirmedRealWork=$true}}
        $backup = Invoke-McpTool $connected 94 'manage_business_data' $request
        $replayed = Invoke-McpTool $connected 95 'manage_business_data' $request
        Assert-Lab ($backup.artifactName -cmatch '^manual-mcp-[a-f0-9]+\.db$' -and $replayed.replayed -and
            $replayed.artifactName -eq $backup.artifactName) 'actual installed MCP replays the same backup'
        $artifacts = Join-Path (Split-Path -Parent $database) 'backups/mcp-created'
        $archive = Join-Path $artifacts $backup.artifactName
        $all = @(Get-ChildItem -LiteralPath $artifacts -Filter '*.db' -File)
        Assert-Lab ($all.Count -eq 1 -and (Test-Path -LiteralPath $archive -PathType Leaf)) 'one real backup artifact persisted'
        $verified = node (Join-Path $PSScriptRoot 'f5-native-fixture.mjs') verify-mcp-backup $archive 16
        Assert-Lab ($LASTEXITCODE -eq 0) 'installed MCP backup contains business data and excludes private F4 state'
        $result.mcpPrivacy = $verified | ConvertFrom-Json
    } finally {
        Close-Mcp $connected
    }
}
function Verify-ForeignAccount([string]$Candidate, [string]$Sidecar, [string]$OriginalState) {
    $name = 'f5_' + [guid]::NewGuid().ToString('N').Substring(0,16)
    $secret = [Convert]::ToHexString([Security.Cryptography.RandomNumberGenerator]::GetBytes(20)) + 'q7!'
    $password = ConvertTo-SecureString -String $secret -AsPlainText -Force
    $secret = $null
    $programAcl = Get-Acl -LiteralPath $install
    $account = $null
    $outside = $null
    try {
        $account = New-LocalUser -Name $name -Password $password -AccountNeverExpires
        $sameUser = $account.SID.Value -eq [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
        Assert-Lab (!$sameUser) 'created a separate synthetic Windows account'
        $profile = Join-Path $lab 'separate-profile'
        $data = Join-Path $profile 'data'
        [void][IO.Directory]::CreateDirectory($data)
        $programRead = [Security.AccessControl.FileSystemAccessRule]::new($account.SID,'ReadAndExecute','ContainerInherit,ObjectInherit','None','Allow')
        $readAcl = Get-Acl -LiteralPath $install
        [void]$readAcl.AddAccessRule($programRead)
        Set-Acl -LiteralPath $install -AclObject $readAcl
        $profileWrite = [Security.AccessControl.FileSystemAccessRule]::new($account.SID,'Modify','ContainerInherit,ObjectInherit','None','Allow')
        $profileAcl = Get-Acl -LiteralPath $profile
        [void]$profileAcl.AddAccessRule($profileWrite)
        Set-Acl -LiteralPath $profile -AclObject $profileAcl
        $info = [Diagnostics.ProcessStartInfo]::new($Sidecar)
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $info.RedirectStandardInput = $true
        $info.RedirectStandardOutput = $true
        $info.RedirectStandardError = $true
        $info.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
        $info.StandardOutputEncoding = [Text.UTF8Encoding]::new($false)
        $info.StandardErrorEncoding = [Text.UTF8Encoding]::new($false)
        $info.Domain = $env:COMPUTERNAME
        $info.UserName = $name
        $info.Password = $password
        $info.LoadUserProfile = $true
        $info.WorkingDirectory = $install
        $info.Environment.Clear()
        foreach ($key in @('SystemRoot','WINDIR','PATH','COMSPEC')) {
            $info.Environment[$key] = [Environment]::GetEnvironmentVariable($key)
        }
        $info.Environment['TEMP'] = $data
        $info.Environment['TMP'] = $data
        $info.Environment['APPDATA'] = $data
        $info.Environment['LOCALAPPDATA'] = $data
        $info.Environment['USERPROFILE'] = $profile
        $outside = [Diagnostics.Process]::Start($info)
        $script:clients.Add($outside)
        $processes.Add(@{tag='other-account-mcp'; pid=$outside.Id; image='in-line-mcp.exe'})
        $processInfo = Get-CimInstance -ClassName Win32_Process -Filter "ProcessId=$($outside.Id)"
        $owner = Invoke-CimMethod -InputObject $processInfo -MethodName GetOwnerSid
        Assert-Lab ($owner.ReturnValue -eq 0 -and $owner.Sid -eq $account.SID.Value) 'MCP image runs under the independent Windows SID'
        Initialize-Mcp $outside 51
        $refusal = Run-Wizard $Candidate 'running MCP under another Windows account' install
        Assert-Lab ('holder_unverified' -in $refusal.receipts.reason -and !$outside.HasExited -and
            (Copy-ProgramState) -ceq $OriginalState) 'other account retained its session and program group'
        Close-Mcp $outside
    } finally {
        if ($outside -and !$outside.HasExited) {
            try { $outside.StandardInput.Close() } catch [System.IO.IOException] {}
            [void]$outside.WaitForExit(12000)
        }
        Set-Acl -LiteralPath $install -AclObject $programAcl
        if ($account -and (!$outside -or $outside.HasExited)) { Remove-LocalUser -Name $name }
        $password.Dispose()
    }
}
function Assert-Payload {
    foreach ($record in $payload.records) {
        Assert-Lab ((Read-Hash (Join-Path $install ($record.name + '.exe'))) -eq $record.sha256) "installed payload identity $($record.name)"
    }
    Assert-Lab (!(Test-Path -LiteralPath (Join-Path $install '.in-line-install-preparation'))) 'maintenance preparation cleared'
    Assert-Lab (!(Test-Path -LiteralPath (Join-Path $install '.in-line-install-transaction'))) 'transaction journal cleared'
}
function Use-SyntheticDatabase([string]$Action, [int]$Version) {
    $text = node (Join-Path $PSScriptRoot 'f5-native-fixture.mjs') $Action $database $Version
    Assert-Lab ($LASTEXITCODE -eq 0) "isolated SQLite $Action passed at schema $Version"
    $check = $text | ConvertFrom-Json
    Assert-Lab ($check.integrity -eq 'ok' -and $check.syntheticItemPreserved) 'synthetic item and database integrity verified'
    $result.databaseChecks += @{phase=$Action; schema=$Version; integrity=$check.integrity}
}
function Copy-ProgramState {
    @(Get-ChildItem -LiteralPath $install -File |
        Where-Object { $_.Name -match '\.(exe|dll)$' } |
        Sort-Object Name |
        ForEach-Object { "$($_.Name) $(Read-Hash $_.FullName)" }) -join ';'
}
function Assert-RetryPreflight([string]$ProgramState) {
    Assert-Lab ((Copy-ProgramState) -ceq $ProgramState) 'paused wizard has not replaced any payload'
    foreach ($state in @('.in-line-install.lock','.in-line-install-preparation','.in-line-install-transaction')) {
        Assert-Lab (!(Test-Path -LiteralPath (Join-Path $install $state))) "paused wizard did not retain $state"
    }
}
function Close-Mcp($Client) {
    if (!$Client.HasExited) { $Client.StandardInput.Close() }
    Assert-Lab ($Client.WaitForExit(15000)) 'synthetic client EOF completed normal MCP exit'
}

$clients = [Collections.Generic.List[object]]::new()
[void][IO.Directory]::CreateDirectory($OutputDirectory)
try {
    Assert-Lab (![bool](Get-Process -Name 'in-line','in-line-mcp','in-line-cli' -ErrorAction SilentlyContinue)) 'fresh product process set'
    foreach ($path in @((Split-Path -Parent $database), (Join-Path $env:USERPROFILE '.in-line'), $registry, 'HKCU:/Software/github/In Line')) {
        Assert-Lab (!(Test-Path -LiteralPath $path)) 'fresh runner product state'
    }
    Assert-Lab ([Environment]::UserInteractive -and (Get-Process -Id $PID).SessionId -gt 0) 'interactive Windows desktop session'
    $drive = [IO.DriveInfo]::new([IO.Path]::GetPathRoot($env:RUNNER_TEMP))
    Assert-Lab ($drive.AvailableFreeSpace -ge 5GB) 'isolated runner disk budget'
    [void][IO.Directory]::CreateDirectory($lab)
    $exe = @(Get-ChildItem -LiteralPath $PackageDirectory -Recurse -Filter '*-setup.exe' -File)
    $verification = Get-ChildItem -LiteralPath $PackageDirectory -Recurse -Filter 'installer-verification.json' -File
    $payloadFile = Get-ChildItem -LiteralPath $PackageDirectory -Recurse -Filter 'installer-payload.json' -File
    Assert-Lab ($exe.Count -eq 1 -and @($verification).Count -eq 1 -and @($payloadFile).Count -eq 1) 'unique candidate provenance files'
    $verification = Get-Content -LiteralPath $verification.FullName -Raw | ConvertFrom-Json
    $payload = Get-Content -LiteralPath $payloadFile.FullName -Raw | ConvertFrom-Json
    $candidate = $exe[0].FullName
    $result.packageSha256 = Read-Hash $candidate
    Assert-Lab ($result.packageSha256 -eq $verification.Sha256 -and $verification.ExpectedCommit -eq $ProductCommit -and
        $verification.PayloadMatched -and $payload.build.exactCommit -eq $ProductCommit -and !$payload.build.sourceDirty -and
        $payload.records.Count -eq 3 -and $payload.build.databaseSchemaVersion -eq 16 -and $payload.build.mcpVersion -eq 1) 'exact product artifact and payload provenance'

    $legacy = $Scenario -in @('v8','v15','v16')
    $seed = if ($legacy) {
        Join-Path $PackageDirectory "baseline-$Scenario.exe"
    } elseif ($env:GITHUB_REF -ceq 'refs/heads/diagnostics/v050-f5-r1-phase1-20261204') {
        $witness = Join-Path $PackageDirectory 'baseline-f5.exe'
        Assert-Lab ((Read-Hash $witness) -eq 'A56152690FB2309A74BCD57580B606041BF296EAB9B90DDFF8EB201E3C44B1E4') 'paired original F5 setup digest'
        $witness
    } else { $candidate }
    $first = Run-Wizard $seed 'initial clean installation' silent
    Assert-Lab ($first.exitCode -eq 0 -and (Test-Path -LiteralPath (Join-Path $install 'in-line.exe'))) 'clean NSIS installation succeeded'
    if (!$legacy) { Assert-Payload }
    if ($Scenario -eq 'v8') { Use-SyntheticDatabase 'seed-v8' 8 }
    $oldPrograms = Copy-ProgramState
    $sidecar = Join-Path $install 'in-line-mcp.exe'
    if ($Scenario -eq 'foreign-user') {
        Verify-ForeignAccount $candidate $sidecar $oldPrograms
        Assert-Payload
        return
    }
    if ($Scenario -eq 'retry') {
        Use-SyntheticDatabase 'seed-v8' 8
        $databaseBefore = Read-Hash $database
        $registrationBefore = Get-ItemPropertyValue -LiteralPath $registry -Name 'InstallLocation'
        $held = [IO.File]::Open((Join-Path $install 'WebView2Loader.dll'), 'Open', 'Read', 'Read')
        try {
            $cancel = Run-Wizard $candidate 'install waits with a file held by an unrelated process' install
            Assert-Lab ($cancel.exitCode -ne 0 -and $cancel.pauses.Count -eq 1) 'cancel stopped the blocked wizard'
            Assert-RetryPreflight $oldPrograms
            Assert-Lab ((Read-Hash $database) -eq $databaseBefore -and
                (Get-ItemPropertyValue -LiteralPath $registry -Name 'InstallLocation') -ceq $registrationBefore) 'cancel preserved the isolated database and registration'
            Use-SyntheticDatabase 'verify' 8
            $upgrade = Run-Wizard $candidate 'release file after repeated in-place refusals' install -BeforeRetry {
                param($count, $receipts)
                Assert-RetryPreflight $oldPrograms
                Assert-Lab ((Read-Hash $database) -eq $databaseBefore) 'the blocked retry did not migrate the database'
                Assert-Lab (@($receipts | Where-Object reason -in @('holder_unverified','file_busy')).Count -eq $count) 'each retry obtained a fresh sharing-conflict receipt'
                if ($count -eq 3) { $held.Dispose() }
            }
            Assert-Lab ($upgrade.exitCode -eq 0 -and $upgrade.pauses.Count -eq 3 -and
                @($upgrade.pauses | Where-Object pid -ne $upgrade.pid).Count -eq 0) 'the same NSIS process installed after three retries'
            Assert-Lab (@($upgrade.windows | ForEach-Object controls | Where-Object name -match '安装或升级前.*系统托盘').Count -gt 0) 'welcome page included instructions for full tray exit'
            Assert-Payload
            Assert-Lab ((Read-Hash $database) -eq $databaseBefore) 'successful file replacement left migration to the application startup'
            $fresh = Start-LabProgram (Join-Path $install 'in-line.exe') @() 'gui-after-retry' $lab
            Wait-Lab { Get-ReadyMainWindow $fresh.Id } 40 'installed GUI did not open after the blocked retry'
            Use-SyntheticDatabase 'verify' 16
        } finally { $held.Dispose() }
        return
    }
    $targets = @()
    $grant = $null
    if ($Scenario -in @('desktop','tray','uninstall')) {
        $gui = Start-LabProgram (Join-Path $install 'in-line.exe') @() 'gui' $lab
        Wait-Lab { Get-ReadyMainWindow $gui.Id } 40 'actual GUI renderer did not become ready'
        Assert-Lab ($true) 'main WebView reached ready task controls'
        Wait-Lab { Test-Path -LiteralPath $database } 15 'isolated GUI database unavailable'
        Use-SyntheticDatabase 'seed' 16
        if ($Scenario -eq 'desktop') { $grant = Seed-SyntheticAuthorization }
        if ($Scenario -eq 'tray') {
            $window = Get-ProductWindow $gui.Id
            $window.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()
            Wait-Lab { !$gui.HasExited -and !(Get-ProductWindow $gui.Id) } 10 'main window did not hide with process still resident'
        }
        $targets += $gui
    }
    if ($Scenario -eq 'single') { $targets += Probe-Mcp $sidecar 1 }
    if ($Scenario -in @('multiple','desktop','uninstall')) {
        $targets += @(1..3 | ForEach-Object { Probe-Mcp $sidecar $_ })
    }
    if ($legacy -and (Test-Path -LiteralPath $sidecar)) {
        # Original binaries remain untouched. Use each client's ordinary stdin EOF.
        $count = if ($Scenario -eq 'v16') { 3 } else { 1 }
        $witnesses = @(foreach ($number in 1..$count) {
            $witness = Start-LabProgram $sidecar @() 'mcp' $lab
            $clients.Add($witness)
            if ($witness.WaitForExit(500)) {
                $result.legacyStartupDiagnostic = $witness.StandardError.ReadToEnd()
                throw "Legacy MCP $number did not hold its original image"
            }
            $witness
        })
        $legacyUpgrade = Run-Wizard $candidate 'legacy interactive upgrade with in-place retry' install -BeforeRetry {
            param($count, $receipts)
            Assert-RetryPreflight $oldPrograms
            $known = @($receipts | ForEach-Object { $_.holders } | Where-Object confirmed | ForEach-Object pid)
            Assert-Lab ($count -eq 1 -and @($witnesses | Where-Object HasExited).Count -eq 0 -and
                'legacy_holder' -in $receipts.reason -and @($witnesses | Where-Object { $_.Id -notin $known }).Count -eq 0) 'legacy pause preserved all confirmed old holders'
            foreach ($witness in $witnesses) { Close-Mcp $witness }
        }
        Assert-Lab ($legacyUpgrade.exitCode -eq 0 -and $legacyUpgrade.pauses.Count -eq 1 -and
            $legacyUpgrade.pauses[0].pid -eq $legacyUpgrade.pid) 'legacy upgrade completed in the original wizard after ordinary disconnect'
    }
    if ($Scenario -eq 'multiple') {
        $other = Join-Path $lab 'other-install'
        [void][IO.Directory]::CreateDirectory($other)
        $otherExe = Join-Path $other 'in-line-mcp.exe'
        Copy-Item -LiteralPath $sidecar -Destination $otherExe
        $unrelated = Probe-Mcp $otherExe 44
        $refusal = Run-Wizard $candidate 'silent upgrade with three MCP holders' silent
        Assert-Lab ($refusal.exitCode -ne 0 -and 'interaction_required' -in $refusal.receipts.reason -and
            @($targets | Where-Object HasExited).Count -eq 0 -and (Copy-ProgramState) -ceq $oldPrograms) 'silent occupied install stopped without changes'
        $cancel = Run-Wizard $candidate 'interactive confirmation declined' install no
        Assert-Lab ('cancelled' -in $cancel.receipts.reason -and @($targets | Where-Object HasExited).Count -eq 0 -and
            (Copy-ProgramState) -ceq $oldPrograms) 'declining consent preserves programs and running targets'
    }

    if ($Scenario -eq 'uninstall') {
        $held = [IO.File]::Open((Join-Path $install 'WebView2Loader.dll'), 'Open', 'Read', 'Read')
        try {
            $blocked = Run-Wizard (Join-Path $install 'uninstall.exe') 'foreign file handle prevents uninstall' uninstall
            Assert-Lab ('holder_unverified' -in $blocked.receipts.reason -and (Copy-ProgramState) -ceq $oldPrograms -and
                @($targets | Where-Object HasExited).Count -eq 0) 'unknown holder stopped native uninstall without exiting targets'
        } finally { $held.Dispose() }
        $removal = Run-Wizard (Join-Path $install 'uninstall.exe') 'running product uninstall' uninstall yes
        Assert-Lab (!(Test-Path -LiteralPath (Join-Path $install 'in-line.exe')) -and
            !(Test-Path -LiteralPath $registry) -and (Test-Path -LiteralPath $database)) 'native uninstall removed program and registration and kept synthetic database'
        Use-SyntheticDatabase 'verify' 16
    } else {
        $upgrade = if ($legacy) {
            Assert-Lab ($null -ne $legacyUpgrade) 'paired legacy package exercised the retry transition'
            $legacyUpgrade
        } else {
            Run-Wizard $candidate 'running product interactive upgrade' install yes
        }
        Assert-Lab ($upgrade.exitCode -eq 0) 'candidate NSIS reported upgrade success'
        Assert-Payload
    }
    Assert-Lab (@($targets | Where-Object { !$_.HasExited }).Count -eq 0) 'original target processes exited during installation or removal'
    if ($unrelated) { Assert-Lab (!$unrelated.HasExited) 'same-name sidecar outside the install root remains connected' }
    if ($Scenario -ne 'uninstall') {
        if ($grant) { Assert-Lab ((Read-Hash $grant.file) -eq $grant.digest) 'installer preserved the original authorization bytes' }
        if ($Scenario -in @('desktop','tray','v8')) {
            $fresh = Start-LabProgram (Join-Path $install 'in-line.exe') @() 'gui-after-upgrade' $lab
            Wait-Lab { Get-ReadyMainWindow $fresh.Id } 40 'installed GUI renderer did not start after upgrade'
            Use-SyntheticDatabase 'verify' 16
        }
        $connected = Probe-Mcp $sidecar 91
        Close-Mcp $connected
        if ($grant) {
            Use-SyntheticDatabase 'verify-settings' 16
            Verify-InstalledAuthorization $sidecar $grant
            node (Join-Path $PSScriptRoot 'f5-active-writer.mjs') seed $database
            Assert-Lab ($LASTEXITCODE -eq 0) 'synthetic database contains 50000 additional backup fixture rows'
            $script:drainClient = Probe-Mcp $sidecar 101 $grant
            $script:drainClient.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
            $script:drainClient.StandardInput.Flush()
            $caps = Invoke-McpTool $script:drainClient 102 'get_capabilities' @{}
            Assert-Lab ($caps.permissions.write -and $caps.clientId -eq $grant.clientId) 'write scenario uses the original synthetic grant'
            $targets = @($fresh,$script:drainClient)
            $during = Run-Wizard $candidate 'authorized write during install' install yes
            Assert-Lab ($during.exitCode -eq 0 -and @($targets | Where-Object { !$_.HasExited }).Count -eq 0) 'NSIS waits for the original GUI and writing MCP to exit'
            Assert-Payload
            $folder = Join-Path (Split-Path -Parent $database) 'backups/mcp-created'
            $archive = Join-Path $folder $result.drainWrite.artifactName
            $integrity = node (Join-Path $PSScriptRoot 'f5-active-writer.mjs') verify $archive
            Assert-Lab ($LASTEXITCODE -eq 0) 'complete authorized backup remains after installation'
            $result.drainWrite.database = $integrity | ConvertFrom-Json
        }
        $cli = Start-LabProgram (Join-Path $install 'in-line-cli.exe') @('--version','--format','json') 'cli' $lab
        Assert-Lab ($cli.WaitForExit(15000) -and $cli.ExitCode -eq 0) 'installed CLI starts after maintenance'
    }
} catch {
    $result.failure = $_.Exception.Message
    throw
} finally {
    foreach ($client in $clients) {
        if (!$client.HasExited) { try { $client.StandardInput.Close() } catch [System.IO.IOException] {} }
    }
    $result | ConvertTo-Json -Depth 9 | Set-Content -LiteralPath (Join-Path $OutputDirectory 'result.json') -Encoding utf8
}
