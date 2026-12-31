param([switch]$Open, [switch]$SkipBuild, [switch]$ApplyPrivacy, [switch]$ApplyHistoryPrivacy)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)
$OutputEncoding=[Console]::OutputEncoding
$root = Split-Path $PSScriptRoot
$desktop = Join-Path $root 'desktop'
$quick = Join-Path $desktop 'build\CareerMatrix-3.0-Quick'
$exe = Join-Path $quick 'CareerMatrix.exe'
$cli = Join-Path $quick 'cm.exe'
if (!(Test-Path -LiteralPath (Join-Path $quick 'portable.txt')) -or !(Test-Path -LiteralPath $exe) -or !(Test-Path -LiteralPath $cli)) { throw 'Existing Quick installation required' }
if (!$SkipBuild) {
    Push-Location $desktop
    try {
        cargo build --locked --offline --bins
        if ($LASTEXITCODE) { throw 'Build failed' }
    } finally { Pop-Location }
}
$names = @('CareerMatrix.exe','cm.exe')
foreach($name in $names){if(!(Test-Path -LiteralPath (Join-Path $desktop "target\debug\$name"))){throw "Build artifact missing: $name"}}
$oldNames=@($names|Where-Object {Test-Path -LiteralPath (Join-Path $quick $_)})
$busyCli=Get-Process -Name cm,careermatrix-bridge -ErrorAction SilentlyContinue | Where-Object {$_.Path -and [IO.Path]::GetDirectoryName($_.Path) -eq $quick}
if($busyCli){throw 'Existing portable CLI or bridge is active; finish IPC work before updating'}
$backup = Join-Path $desktop ('build\backup-update-' + (Get-Date -Format yyyyMMdd-HHmmssfff))
if (Test-Path -LiteralPath $backup) { throw 'Unexpected existing backup path' }
New-Item -ItemType Directory -Path $backup | Out-Null
# Do not copy personal data until the new directory has a verified private ACL.
$acl = Get-Acl -LiteralPath $backup
$acl.SetAccessRuleProtection($true,$false)
foreach($rule in @($acl.Access)) { [void]$acl.RemoveAccessRuleAll($rule) }
$allowed=@([System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value,'S-1-5-18','S-1-5-32-544') | Select-Object -Unique
foreach($sid in $allowed){
    $rule=[System.Security.AccessControl.FileSystemAccessRule]::new([System.Security.Principal.SecurityIdentifier]::new($sid),'FullControl','ContainerInherit,ObjectInherit','None','Allow')
    $acl.AddAccessRule($rule)
}
Set-Acl -LiteralPath $backup -AclObject $acl
$verifiedAcl=Get-Acl -LiteralPath $backup
$actual=$verifiedAcl.GetAccessRules($true,$true,[System.Security.Principal.SecurityIdentifier])
if (!$verifiedAcl.AreAccessRulesProtected -or @($actual | Where-Object {$_.IdentityReference.Value -notin $allowed -or $_.AccessControlType -ne 'Allow'}).Count -ne 0 -or @($actual | Where-Object {$_.IdentityReference.Value -eq $allowed[0] -and (($_.FileSystemRights -band [System.Security.AccessControl.FileSystemRights]::FullControl) -eq [System.Security.AccessControl.FileSystemRights]::FullControl)}).Count -eq 0) {throw 'Backup ACL verification failed'}
$shortcut = Join-Path ([Environment]::GetFolderPath('Desktop')) 'CareerMatrix 求职.lnk'
$hadShortcut=Test-Path -LiteralPath $shortcut
if ($hadShortcut) { Copy-Item -LiteralPath $shortcut -Destination $backup }
foreach ($name in $oldNames) {
    Copy-Item -LiteralPath (Join-Path $quick $name) -Destination $backup
}
$running = Get-Process -Name CareerMatrix -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }
if (@($running).Count -gt 1){throw 'Multiple Quick instances found'}
if ($running) {
    $state = & $cli status | ConvertFrom-Json
    if (!$state.runtime -or $state.runtime.pid -ne $running.Id -or $state.runtime.busy -or $state.runtime.webview_count -or $state.runtime.enabled -contains $true) {
        throw 'Quick is active. Close windows and finish running tasks before updating.'
    }
    & $cli shutdown
    if ($LASTEXITCODE -or !$running.WaitForExit(10000)) { throw 'Quick is still open' }
}
if (Get-Process -Name CareerMatrix -ErrorAction SilentlyContinue | Where-Object {$_.Path -eq $exe}) {throw 'Quick did not stop'}
$db=Join-Path $quick 'data\career-v3.sqlite3'
if (Test-Path -LiteralPath $db) {
    & python -c "import sqlite3,sys; a=sqlite3.connect(sys.argv[1]); b=sqlite3.connect(sys.argv[2]); a.backup(b); assert b.execute('PRAGMA quick_check').fetchone()[0]=='ok'; b.close(); a.close()" $db (Join-Path $backup 'career-v3.sqlite3')
    if ($LASTEXITCODE) {throw 'SQLite backup failed; no binaries replaced'}
}
$oldDoc=Join-Path $quick 'compact-cli.md'
$hadDoc=Test-Path -LiteralPath $oldDoc
if($hadDoc){Copy-Item -LiteralPath $oldDoc -Destination $backup}
$newProcess=$null
try {
    foreach ($name in $names) {
        $src = Join-Path $desktop "target\debug\$name"
        $dst = Join-Path $quick $name
        Copy-Item -LiteralPath $src -Destination $dst -Force
        if ((Get-FileHash -LiteralPath $src).Hash -ne (Get-FileHash -LiteralPath $dst).Hash) { throw "Hash mismatch $name" }
    }
    Copy-Item -LiteralPath (Join-Path $root 'docs\compact-cli.md') -Destination $oldDoc -Force
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($shortcut)
    $link.TargetPath = $exe
    $link.WorkingDirectory = $quick
    $link.Arguments = ''
    $link.Description = 'CareerMatrix Quick 求职工作台'
    $link.IconLocation = "$exe,0"
    $link.WindowStyle = 1
    $link.Save()
    $verify = $shell.CreateShortcut($shortcut)
    if ($verify.TargetPath -ne $exe -or $verify.Arguments) { throw 'Shortcut mismatch' }
    if($ApplyPrivacy){
        $privacyResult=& $cli privacy protect --confirm
        $privacyExit=$LASTEXITCODE
        $privacyJson=$privacyResult | ConvertFrom-Json
        if($privacyExit -or $privacyJson.error){throw "Privacy protection did not complete; inspect local status"}
        Write-Output $privacyResult
    }
    if($ApplyHistoryPrivacy){
        $historyResult=& $cli privacy protect-history --confirm
        $historyExit=$LASTEXITCODE
        $historyJson=$historyResult | ConvertFrom-Json
        if($historyExit -or $historyJson.error){throw "History ACL protection did not complete; inspect local status"}
        Write-Output $historyResult
    }
    if($Open){$newProcess=Start-Process -FilePath $exe -WorkingDirectory $quick -PassThru}
    elseif($running){$newProcess=Start-Process -FilePath $exe -WorkingDirectory $quick -ArgumentList '--pause' -WindowStyle Hidden -PassThru}
    if($newProcess){
        $ok=$false
        for($i=0;$i -lt 60;$i++){
            Start-Sleep -Milliseconds 250
            if($newProcess.HasExited){break}
            $response=& $cli status
            if($LASTEXITCODE){continue}
            $status=$response | ConvertFrom-Json
            if($status.runtime -and $status.runtime.pid -eq $newProcess.Id -and !$status.runtime.busy -and !($status.runtime.enabled -contains $true) -and (!$Open -or $status.runtime.main_open)){$ok=$true;break}
        }
        if(!$ok){throw 'New instance failed paused heartbeat verification'}
    }
} catch {
    $reason=$_.Exception.Message
    # Never overwrite binaries while the newly launched app is live, or
    # blindly restore a database that may have newer records.
    if($newProcess -and !$newProcess.HasExited){
        & $cli shutdown
        if(!$newProcess.WaitForExit(15000)){throw "Update failed: $reason. New instance not stopped; private backup available, manual recovery required."}
    }
    if(Get-Process -Name CareerMatrix -ErrorAction SilentlyContinue | Where-Object {$_.Path -eq $exe}){throw "Update failed: $reason. Running instance prevents rollback."}
    foreach($name in $oldNames){Copy-Item -LiteralPath (Join-Path $backup $name) -Destination $quick -Force}
    if($hadDoc){Copy-Item -LiteralPath (Join-Path $backup 'compact-cli.md') -Destination $oldDoc -Force}
    elseif(Test-Path -LiteralPath $oldDoc){Remove-Item -LiteralPath $oldDoc -Force}
    $prior=Join-Path $backup 'CareerMatrix 求职.lnk'
    if($hadShortcut){Copy-Item -LiteralPath $prior -Destination $shortcut -Force}
    elseif(Test-Path -LiteralPath $shortcut){Remove-Item -LiteralPath $shortcut -Force}
    if($running){Start-Process -FilePath $exe -WorkingDirectory $quick -ArgumentList '--pause' -WindowStyle Hidden}
    throw "Update failed; old binaries restored, SQLite backup retained: $reason"
}
Write-Output "Updated $quick"
Write-Output "Private backup: $backup"
