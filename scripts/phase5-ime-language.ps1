param([Parameter(Mandatory)][ValidateSet('Enable','Restore')][string]$Operation)
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
if($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
  $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -cne 'bluntvoice/In-Line' -or
  $env:GITHUB_REF -cne 'refs/heads/diagnostics/v050-f5-r1-phase5-ime-20261211' -or $env:PHASE5_NATIVE_CASE -cne 'ime' -or
  (Get-Process -Id $PID).SessionId -lt 1){
    throw 'Only the approved interactive hosted IME job may change input languages.'
}
$evidence=Join-Path $env:GITHUB_WORKSPACE 'phase5-evidence'
$original=Join-Path $evidence 'ime-original-languages.json'
$defaultBefore=Join-Path $evidence 'ime-original-default.json'
if($Operation -eq 'Restore'){
    if(!(Test-Path -LiteralPath $original)){return}
    $before=@(Get-Content -LiteralPath $original -Raw|ConvertFrom-Json)
    $list=New-WinUserLanguageList -Language $before[0].tag
    $list.Clear()
    foreach($item in $before){
        $entry=(New-WinUserLanguageList -Language $item.tag)[0]
        $entry.InputMethodTips.Clear()
        foreach($tip in $item.tips){$entry.InputMethodTips.Add([string]$tip)}
        $list.Add($entry)
    }
    Set-WinUserLanguageList -LanguageList $list -Force
    $default=Get-Content -LiteralPath $defaultBefore -Raw|ConvertFrom-Json
    if($default.tip){Set-WinDefaultInputMethodOverride -InputTip $default.tip}
    else{Set-WinDefaultInputMethodOverride}
    return
}

$list=Get-WinUserLanguageList
$saved=@(foreach($item in $list){@{tag=$item.LanguageTag;tips=@($item.InputMethodTips)}})
if($saved.Count -lt 1 -or !$saved[0].tag){throw 'Windows did not return a usable original input language list.'}
ConvertTo-Json -InputObject $saved -Depth 6|Set-Content -LiteralPath $original -Encoding UTF8
@{tip=(Get-WinDefaultInputMethodOverride).InputMethodTip}|ConvertTo-Json|Set-Content -LiteralPath $defaultBefore -Encoding UTF8
$feature=Get-WindowsCapability -Online -Name 'Language.Basic~~~zh-CN~0.0.1.0'
@{state=$feature.State.ToString();name=$feature.Name}|ConvertTo-Json|Set-Content -LiteralPath "$evidence/ime-capability-before.json" -Encoding UTF8
if($feature.State -ne 'Installed'){
    $add=Add-WindowsCapability -Online -Name $feature.Name
    @{restartNeeded=$add.RestartNeeded}|ConvertTo-Json|Set-Content -LiteralPath "$evidence/ime-capability-install.json" -Encoding UTF8
}
$after=Get-WindowsCapability -Online -Name 'Language.Basic~~~zh-CN~0.0.1.0'
@{state=$after.State.ToString()}|ConvertTo-Json|Set-Content -LiteralPath "$evidence/ime-capability-after.json" -Encoding UTF8
if($after.State -ne 'Installed'){throw 'The Microsoft Chinese basic typing capability is unavailable.'}
$tip='0804:{81D4E9C9-1D3B-41BC-9E6C-4B40BF79E35E}{FA550B04-5AD7-411F-A5AC-CA038EC515D7}'
$chinese=$list|Where-Object {$_.LanguageTag -match '^zh-(Hans-CN|CN)$'}|Select-Object -First 1
if(!$chinese){
    $chinese=(New-WinUserLanguageList -Language 'zh-CN')[0]
    $list.Add($chinese)
}
if($chinese.InputMethodTips -notcontains $tip){$chinese.InputMethodTips.Add($tip)}
$list.Clear()
$list.Add($chinese)
Set-WinUserLanguageList -LanguageList $list -Force
Set-WinDefaultInputMethodOverride -InputTip $tip
$active=@(foreach($item in (Get-WinUserLanguageList)){@{tag=$item.LanguageTag;tips=@($item.InputMethodTips)}})
ConvertTo-Json -InputObject $active -Depth 6|Set-Content -LiteralPath "$evidence/ime-active-languages.json" -Encoding UTF8
if(@($active|Where-Object {$_.tips -contains $tip}).Count -ne 1){throw 'Windows did not retain the official Microsoft Pinyin input profile.'}
$override=(Get-WinDefaultInputMethodOverride).InputMethodTip
@{tip=$override}|ConvertTo-Json|Set-Content -LiteralPath "$evidence/ime-active-default.json" -Encoding UTF8
if($override -ine $tip){throw 'Windows did not make the exact Microsoft Pinyin input profile the runner default.'}
