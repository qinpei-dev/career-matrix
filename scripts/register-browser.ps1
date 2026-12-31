param(
    [Parameter(Mandatory=$true)][ValidateSet("Edge","Chrome")][string]$Browser,
    [Parameter(Mandatory=$true)][ValidatePattern("^[a-p]{32}$")][string]$ExtensionId,
    [switch]$Uninstall
)
$ErrorActionPreference="Stop"
$root=Split-Path -Parent $PSScriptRoot
$hostName="com.ai_job_copilot.service_control"
$vendor=if($Browser -eq "Chrome"){"Google\Chrome"}else{"Microsoft\Edge"}
$key="HKCU:\Software\$vendor\NativeMessagingHosts\$hostName"
$path=Join-Path $root "data\host-$Browser.json"
$binary=Join-Path $root 'native_host\bridge\target\release\careermatrix-bridge.exe'
if(Test-Path -LiteralPath $key){
    if((Get-Item -LiteralPath $key).GetValue('') -ne $path){throw "Another host is registered. No changes made."}
}
if($Uninstall){
    if(Test-Path -LiteralPath $key){Remove-Item -LiteralPath $key}
    return
}
if(!(Test-Path -LiteralPath $binary -PathType Leaf)){throw "Build the native bridge first."}
New-Item -ItemType Directory -Path (Join-Path $root data) -Force | Out-Null
$json=@{name=$hostName;type="stdio";path=$binary;description="CareerMatrix";allowed_origins=@("chrome-extension://$ExtensionId/")}|ConvertTo-Json
[IO.File]::WriteAllText($path,$json,[Text.UTF8Encoding]::new($false))
New-Item -Path $key -Force | Out-Null
Set-Item -LiteralPath $key -Value $path
Write-Host "CareerMatrix connected to $Browser."
