param(
    [Parameter(Mandatory)][ValidateSet("windows","android")][string]$Platform,
    [switch]$LocalAndroidKey
)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
function Assert-NativeStep([string]$Step) {
    if ($LASTEXITCODE -ne 0) { throw "$Step failed ($LASTEXITCODE)" }
}
$bundle = Join-Path $PWD 'target\release\bundle'
$version = (Get-Content apps/mycel-native/Cargo.toml | Select-String '^version = "([^"]+)"').Matches.Groups[1].Value
if ($Platform -eq 'windows') {
    cargo build --locked --release -p mycel-native --bin mycel-native
    Assert-NativeStep 'Windows Rust'
    New-Item -ItemType Directory -Force "$bundle\nsis" | Out-Null
    $nsis = "$env:LOCALAPPDATA\tauri\NSIS\makensis.exe"
    if (!(Test-Path $nsis)) { $nsis = (Get-Command makensis.exe).Source }
    & $nsis /V2 /INPUTCHARSET UTF8 apps\mycel-native\windows.nsi
    Assert-NativeStep 'NSIS'
    Get-FileHash "$bundle\nsis\Mycel-Native_$($version)_x64-setup.exe"
    return
}
$project = (Resolve-Path 'apps\mycel-native\android').Path
if (!$LocalAndroidKey -and !(Test-Path "$project\keystore.properties")) {
    throw 'Android release signing configuration missing. Use -LocalAndroidKey only for local testing.'
}
$llvm = "$env:NDK_HOME\toolchains\llvm\prebuilt\windows-x86_64"
$tools = "$env:ANDROID_HOME\build-tools\37.0.0"
$env:ANDROID_NDK_ROOT=$env:NDK_HOME
$env:ANDROID_NDK_HOME=$env:NDK_HOME
$env:CMAKE_TOOLCHAIN_FILE_aarch64_linux_android="$project\arm64.cmake".Replace('\','/')
$env:CMAKE_GENERATOR_aarch64_linux_android='Ninja'
$env:AR_aarch64_linux_android="$llvm\bin\llvm-ar.exe"
$env:RANLIB_aarch64_linux_android="$llvm\bin\llvm-ranlib.exe"
$env:CC_aarch64_linux_android="$llvm\bin\aarch64-linux-android26-clang.cmd"
$env:CXX_aarch64_linux_android="$llvm\bin\aarch64-linux-android26-clang++.cmd"
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$llvm\bin\clang.exe"
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS='-C link-arg=--target=aarch64-linux-android26 -C link-arg=-Wl,-z,max-page-size=16384'
# whisper-rs-sys 0.15.0 tests the host OS and passes MSVC's /utf-8 and advapi32 to Android.
# Use an isolated copy with the target check. Keep Cargo.lock and the shared registry intact.
$env:WHISPER_DONT_GENERATE_BINDINGS='1'
$meta = cargo metadata --locked --format-version 1 --filter-platform aarch64-linux-android | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'Failed to resolve Whisper' }
$whisper = $meta.packages | Where-Object { $_.name -eq 'whisper-rs-sys' -and $_.version -eq '0.15.0' }
if (!$whisper) { throw 'Recheck the Android workaround after changing whisper-rs-sys' }
$override = Join-Path $meta.target_directory 'native-deps\whisper-android-0.15.0'
if (!(Test-Path -LiteralPath "$override\.patched")) {
    New-Item -ItemType Directory -Force $override | Out-Null
    $src = Split-Path $whisper.manifest_path
    Get-ChildItem -LiteralPath $src -Force | Copy-Item -Destination $override -Recurse -Force
    $script = Get-Content -Raw -LiteralPath "$override\build.rs"
    $script = $script.Replace('if cfg!(target_os = "windows") {','if target.contains("windows") {')
    [IO.File]::WriteAllText("$override\build.rs",$script)
    New-Item -ItemType File -Path "$override\.patched" | Out-Null
}
$androidConfig = 'paths=["'+$override.Replace('\','/')+'"]'
cargo build --locked --release -p mycel-native --lib --target aarch64-linux-android --config $androidConfig
Assert-NativeStep 'Android Rust'
$jni = "$project\src\main\jniLibs\arm64-v8a"
New-Item -ItemType Directory -Force $jni, "$bundle\android" | Out-Null
Copy-Item 'target\aarch64-linux-android\release\libmycel_native.so' $jni
Copy-Item "$llvm\sysroot\usr\lib\aarch64-linux-android\libc++_shared.so" $jni
$gradleArgs = @('-p',$project,'assembleRelease','--max-workers=2','--console=plain')
if ($LocalAndroidKey) { $gradleArgs += '-PlocalSigning=true' }
& .\apps\mycel-app\src-tauri\gen\android\gradlew.bat @gradleArgs
Assert-NativeStep 'Android Gradle'
$apk = (Get-ChildItem "$project\build\outputs\apk\release" -Filter '*-release.apk' | Select-Object -First 1).FullName
if (!$apk) { throw 'APK not found' }
& "$tools\apksigner.bat" verify --print-certs $apk
Assert-NativeStep 'Android signature'
& "$tools\zipalign.exe" -c -P 16 4 $apk
Assert-NativeStep 'Android zipalign'
$badging = & "$tools\aapt.exe" dump badging $apk
Assert-NativeStep 'Android metadata'
if (!($badging -match "name='org.mycel.app'.*versionName='$version'") -or !($badging -match "^native-code: 'arm64-v8a'")) {throw 'Unexpected package, version or ABI'}
$suffix = if ($LocalAndroidKey) { '-local' } else { '' }
$out = "$bundle\android\Mycel-Native_$($version)_arm64-v8a$suffix.apk"
Copy-Item -LiteralPath $apk -Destination $out
Get-FileHash $out
