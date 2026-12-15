Param([Parameter(Mandatory)][ValidateRange(1,2147483647)][int]$RootProcessId)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$process=Get-Process -Id $RootProcessId -ErrorAction Stop
if ($process.ProcessName -cne 'mycel-app' -or $process.MainWindowHandle -eq [IntPtr]::Zero) {
  throw 'Not a launched synthetic Mycel window'
}
$root=[System.Windows.Automation.AutomationElement]::FromHandle($process.MainWindowHandle)
if (!$root -or $root.Current.ProcessId -ne $RootProcessId) { throw 'Unowned window' }
$elements=$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
$result=[ordered]@{documents=0;maskedEditors=0;openButtons=0;mainMenus=0}
foreach($entry in $elements){
  try { $state=$entry.Current } catch { continue }
  if ($state.IsOffscreen) { continue }
  if ($state.ControlType -eq [System.Windows.Automation.ControlType]::Document) { $result.documents++ }
  if ($state.ControlType -eq [System.Windows.Automation.ControlType]::Edit -and $state.IsPassword) { $result.maskedEditors++ }
  if ($state.ControlType -eq [System.Windows.Automation.ControlType]::Button) {
    # Names are compared locally, never logged. Code points avoid file-encoding ambiguity on Windows.
    $open=-join ([char[]]@(1054,1090,1082,1088,1099,1090,1100))
    $menu=-join ([char[]]@(1043,1083,1072,1074,1085,1086,1077,32,1084,1077,1085,1102))
    if ($state.Name -ceq $open) { $result.openButtons++ }
    if ($state.Name -ceq $menu) { $result.mainMenus++ }
  }
}
$result|ConvertTo-Json -Compress
