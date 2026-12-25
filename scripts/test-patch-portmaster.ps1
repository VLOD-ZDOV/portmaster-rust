# Test the actual standalone patcher helpers without invoking the installer.
$ErrorActionPreference = "Stop"
$tokens = $null
$errorsFound = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile(
    (Join-Path $PSScriptRoot 'patch-portmaster.ps1'), [ref]$tokens, [ref]$errorsFound)
if ($errorsFound.Count) { throw ($errorsFound | Out-String) }
foreach ($helper in @("Test-UiWanted", "Install-CoreFile")) {
    $fn = $ast.Find({
        param($node)
        $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $helper
    }, $true)
    if (-not $fn) { throw "Missing helper $helper" }
    . ([scriptblock]::Create($fn.Extent.Text))
}
$root = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
$InstallDir = Join-Path $root bin
$DataDir = Join-Path $root data
try {
    New-Item -ItemType Directory -Path "$InstallDir\rust-ui", "$DataDir\ui-disabled" -Force | Out-Null
    $Compact = $false
    $WithAngular = $false
    if ((Test-UiWanted angular) -or -not (Test-UiWanted rust-wasm)) { throw "Fresh install" }
    $WithAngular = $true
    if (-not (Test-UiWanted angular)) { throw "Fresh install WithAngular" }
    $WithAngular = $false
    $Compact = $true
    if (Test-UiWanted rust-wasm) { throw "Compact install" }
    $Compact = $false
    $core = Join-Path $InstallDir 'portmaster-core.exe'
    Set-Content "$root\previous" old
    Set-Content "$root\current" new
    Install-CoreFile "$root\previous" $core
    if ((Test-UiWanted angular) -or (Test-UiWanted rust-wasm)) { throw "Reinstalled missing UI" }
    New-Item -ItemType HardLink -Path "$InstallDir\old.exe" -Target $core | Out-Null
    Install-CoreFile "$root\current" $core
    if ((Get-Content $core) -ne "new" -or (Get-Content "$InstallDir\old.exe") -ne "old") { throw "Core replacement" }
    New-Item -ItemType File -Path "$InstallDir\portmaster.zip", "$InstallDir\rust-ui\index.html" | Out-Null
    if (-not (Test-UiWanted angular) -or -not (Test-UiWanted rust-wasm)) { throw "Skipped installed UI" }
    New-Item -ItemType File -Path "$DataDir\ui-disabled\angular", "$DataDir\ui-disabled\rust-wasm" | Out-Null
    if ((Test-UiWanted angular) -or (Test-UiWanted rust-wasm)) { throw "Reinstalled disabled UI" }
} finally {
    if (Test-Path $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
