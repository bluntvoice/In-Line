$ErrorActionPreference='Stop'
if($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or
   $env:RUNNER_OS -ne 'Windows' -or $env:GITHUB_REPOSITORY -ne 'bluntvoice/In-Line' -or
   $env:GITHUB_REF -ne 'refs/heads/diagnostics/v050-contact-association-r1-native-20261201'){
  throw 'Pinned toolchain preparation requires the isolated R1 build'
}
if((node -p "require('./node_modules/@tauri-apps/cli/package.json').version") -ne '2.11.4'){
  throw 'Tauri CLI version differs from the reviewed archive pins'
}
$inputRoot=Join-Path $env:RUNNER_TEMP 'inline-f4-r1-package-tools'
[void][IO.Directory]::CreateDirectory($inputRoot)
$archive=Join-Path $inputRoot 'nsis-3.11.zip'
$plugin=Join-Path $inputRoot 'nsis_tauri_utils.dll'
gh api -H 'Accept: application/octet-stream' repos/tauri-apps/binary-releases/releases/assets/317051073 > $archive
if($LASTEXITCODE){throw 'NSIS archive asset download failed'}
gh api -H 'Accept: application/octet-stream' repos/tauri-apps/nsis-tauri-utils/releases/assets/345882097 > $plugin
if($LASTEXITCODE){throw 'NSIS plugin asset download failed'}
$archiveSha256=(Get-FileHash -LiteralPath $archive).Hash
$pluginSha256=(Get-FileHash -LiteralPath $plugin).Hash
if((Get-FileHash -LiteralPath $archive -Algorithm SHA1).Hash -ne 'EF7FF767E5CBD9EDD22ADD3A32C9B8F4500BB10D' -or
   $archiveSha256 -ne 'C7D27F780DDB6CFFB4730138CD1591E841F4B7EDB155856901CDF5F214394FA1' -or
   (Get-FileHash -LiteralPath $plugin -Algorithm SHA1).Hash -ne '75197FEE3C6A814FE035788D1C34EAD39349B860' -or
   $pluginSha256 -ne '5BA143B5DB4A87D32D6E7802E033330AAE56CBCEABE0D1E3BA41948385AD4709'){
  throw 'NSIS tools did not match the pinned Tauri and GitHub asset digests'
}
$tauriCache=Join-Path ([IO.Path]::GetFullPath($env:LOCALAPPDATA)) 'tauri'
$nsisRoot=Join-Path $tauriCache 'NSIS'
if((Test-Path -LiteralPath $nsisRoot) -or (Test-Path -LiteralPath (Join-Path $tauriCache 'nsis-3.11'))){
  throw 'Unexpected existing toolchain in the isolated runner'
}
[void][IO.Directory]::CreateDirectory($tauriCache)
Expand-Archive -LiteralPath $archive -DestinationPath $tauriCache
Rename-Item -LiteralPath (Join-Path $tauriCache 'nsis-3.11') -NewName 'NSIS'
$pluginFolder=Join-Path $nsisRoot 'Plugins/x86-unicode/additional'
[void][IO.Directory]::CreateDirectory($pluginFolder)
Copy-Item -LiteralPath $plugin -Destination $pluginFolder
if(!(Test-Path -LiteralPath (Join-Path $nsisRoot 'makensis.exe') -PathType Leaf)){throw 'Verified archive lacks its compiler'}
[void][IO.Directory]::CreateDirectory((Join-Path $PWD 'release'))
@{tauriCli='2.11.4';archiveSha256=$archiveSha256;pluginSha256=$pluginSha256;tauriSha1Verified=$true} |
  ConvertTo-Json | Set-Content -LiteralPath 'release/nsis-toolchain-r1.json' -Encoding utf8
