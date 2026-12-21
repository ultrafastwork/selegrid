# Lays out the app's folder as it is installed: ./scripts/app-folder.ps1 <program> <version> <out>
# Both the installer and an update's zip are made from it, so an update finds
# the files it replaces where the installer put them:
#   <out>\Selegrid\Selegrid.exe
#   <out>\Selegrid\licenses\...
#   <out>\Selegrid\nsh\app.json                  (the app's id, which NSH's updater checks)
#   <out>\Selegrid\nsh\assets\nsh-updater.json   (where updates come from, and the key they're signed with)
# Writes the folder's path.
param(
    [Parameter(Mandatory)][string]$Program,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Out
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$app = Join-Path $Out 'Selegrid'
if (Test-Path $app) { Remove-Item -Recurse -Force $app }
New-Item -ItemType Directory -Force (Join-Path $app 'licenses'), (Join-Path $app 'nsh\assets') | Out-Null

Copy-Item $Program (Join-Path $app 'Selegrid.exe')
# Selegrid's own license (PolyForm Strict 1.0.0), and the icons' (Microsoft's, MIT).
Copy-Item (Join-Path $root 'LICENSE.md') (Join-Path $app 'licenses\Selegrid.txt')
Copy-Item (Join-Path $root 'crates\sg-app\icons\fluent\LICENSE') (Join-Path $app 'licenses\Fluent UI System Icons.txt')

# The id, the releases' repository and the public key are nsh.json's, which
# `nsh update-manifest` reads too.
$nsh = Get-Content (Join-Path $root 'crates\sg-app\nsh.json') -Raw | ConvertFrom-Json
$id = $nsh.id
$utf8 = [Text.UTF8Encoding]::new($false)
$appJson = [ordered]@{ id = $id; name = 'Selegrid'; version = $Version } | ConvertTo-Json -Compress
$updater = [ordered]@{
    id        = $id
    version   = $Version
    name      = 'Selegrid'
    github    = $nsh.updater.github
    publicKey = $nsh.updater.publicKey
} | ConvertTo-Json -Compress
[IO.File]::WriteAllText((Join-Path $app 'nsh\app.json'), $appJson, $utf8)
[IO.File]::WriteAllText((Join-Path $app 'nsh\assets\nsh-updater.json'), $updater, $utf8)
$app
