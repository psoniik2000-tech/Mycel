Param(
  [Parameter(Mandatory)][ValidateRange(1,2147483647)][int]$RootProcessId,
  [Parameter(Mandatory)][string]$StartUtc,
  [Parameter(Mandatory)][string]$FixtureExecutable
)
$ErrorActionPreference = 'Stop'
if (!$env:RUNNER_TEMP -or $env:GITHUB_ACTIONS -cne 'true') { throw 'Hosted sandbox required' }
$known=[IO.Path]::GetFullPath((Join-Path $env:RUNNER_TEMP 'mycel-qa-native'))+[IO.Path]::DirectorySeparatorChar
$expected=(Get-Item -LiteralPath $FixtureExecutable).FullName
if (!$expected.StartsWith($known,[StringComparison]::OrdinalIgnoreCase) -or [IO.Path]::GetFileName($expected) -ine 'mycel-app.exe') {
  throw 'Unexpected fixture path'
}
$since=[datetimeoffset]::Parse($StartUtc,[Globalization.CultureInfo]::InvariantCulture).LocalDateTime
if ((Get-Date)-$since -gt [TimeSpan]::FromMinutes(6)) { throw 'Unexpected event range' }
$categories=@(
  foreach ($rec in (Get-WinEvent -FilterHashtable @{LogName='Application';ProviderName='Application Error';ID=1000;StartTime=$since} -ErrorAction SilentlyContinue)) {
    $data=@{}
    foreach($field in ([xml]($rec.ToXml())).Event.EventData.Data){$data[[string]$field.Name]=[string]$field.'#text'}
    if ($data.AppName -ine 'mycel-app.exe' -or $data.AppPath -ine $expected) { continue }
    $raw=$data.ProcessId
    if ($raw -match '^0x[0-9a-f]+$') { $found=[Convert]::ToUInt32($raw.Substring(2),16) }
    elseif ($raw -match '^\d+$') { $found=[uint32]$raw }
    else { continue }
    if ($found -ne $RootProcessId) { continue }
    if ($data.ModuleName -match '^[A-Za-z0-9_.-]{1,72}$' -and $data.ExceptionCode -match '^(?:0x)?[0-9a-f]{8}$') {
      [pscustomobject]@{module=$data.ModuleName;code=$data.ExceptionCode}
    }
  }
)
[pscustomobject]@{categories=$categories} | ConvertTo-Json -Compress -Depth 3
