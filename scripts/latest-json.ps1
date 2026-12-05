# latest.json for the in-app updater (Windows): run after `npx tauri build` with TAURI_SIGNING_PRIVATE_KEY set,
# then attach latest.json to the GitHub release next to Mycel-X.Y.Z-windows-setup.exe.
#   scripts\latest-json.ps1 0.5.2
param([Parameter(Mandatory)][string]$Version, [string]$Target = "$PSScriptRoot\..\target")
$sig = Get-ChildItem "$Target\release\bundle\nsis\*_${Version}_x64-setup.exe.sig" -ErrorAction Stop | Select-Object -First 1
if (-not $sig) { throw "No .sig for $Version in $Target\release\bundle\nsis (TAURI_SIGNING_PRIVATE_KEY not set at build?)" }
$json = [ordered]@{
  version   = $Version
  pub_date  = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
  platforms = @{
    "windows-x86_64" = @{
      signature = (Get-Content $sig.FullName -Raw).Trim()
      url       = "https://github.com/psoniik2000-tech/Mycel/releases/download/v$Version/Mycel-$Version-windows-setup.exe"
    }
  }
} | ConvertTo-Json -Depth 4
[IO.File]::WriteAllText("$PWD\latest.json", $json, (New-Object Text.UTF8Encoding $false))
Write-Output "$PWD\latest.json"
