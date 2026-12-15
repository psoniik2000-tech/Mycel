Param(
  [Parameter(Mandatory)][int]$RootProcessId,
  [Parameter(Mandatory)][string]$UserData
)
$ErrorActionPreference='Stop'
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class QaMemory {
  [StructLayout(LayoutKind.Sequential)]
  public struct Counters {
    public uint Cb, PageFaultCount;
    public UIntPtr PeakWorkingSetSize, WorkingSetSize, QuotaPeakPaged, QuotaPaged;
    public UIntPtr QuotaPeakNonPaged, QuotaNonPaged, PagefileUsage, PeakPagefile, PrivateUsage;
    public UIntPtr PrivateWorkingSetSize, SharedCommitUsage;
  }
  [StructLayout(LayoutKind.Sequential)]
  public struct Rect { public int Left, Top, Right, Bottom; }
  [DllImport("kernel32.dll", SetLastError=true)]
  public static extern IntPtr OpenProcess(uint access, bool inherit, int processId);
  [DllImport("kernel32.dll", SetLastError=true)]
  public static extern bool CloseHandle(IntPtr handle);
  [DllImport("psapi.dll", SetLastError=true)]
  public static extern bool GetProcessMemoryInfo(IntPtr handle, ref Counters counters, uint size);
  [DllImport("user32.dll", SetLastError=true)]
  public static extern bool GetClientRect(IntPtr hWnd, out Rect rect);
  [DllImport("user32.dll")]
  public static extern bool IsWindowVisible(IntPtr hWnd);

  public static Counters Read(int pid) {
    IntPtr h = OpenProcess(0x1410, false, pid);
    if (h == IntPtr.Zero) throw new InvalidOperationException("Cannot open fixture process");
    try {
      Counters c = new Counters();
      c.Cb = (uint) Marshal.SizeOf(typeof(Counters));
      if (!GetProcessMemoryInfo(h, ref c, c.Cb)) throw new InvalidOperationException("EX2 counters not supported");
      return c;
    } finally { CloseHandle(h); }
  }
}
'@
$hostProcess=Get-Process -Id $RootProcessId -ErrorAction Stop
$hWnd=$hostProcess.MainWindowHandle
$rect=[QaMemory+Rect]::new()
if ($hWnd -eq [IntPtr]::Zero -or ![QaMemory]::IsWindowVisible($hWnd) -or ![QaMemory]::GetClientRect($hWnd,[ref]$rect)) {
  throw 'No visible native WebView host window'
}
$all=@(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'")
$known=[Collections.Generic.HashSet[int]]::new()
[void]$known.Add($RootProcessId)
foreach($item in $all){
  if($item.CommandLine -and $item.CommandLine.IndexOf($UserData,[StringComparison]::OrdinalIgnoreCase) -ge 0){
    [void]$known.Add([int]$item.ProcessId)
  }
}
for($i=0;$i -lt 8;$i++){
  foreach($item in $all){
    if($known.Contains([int]$item.ParentProcessId)){ [void]$known.Add([int]$item.ProcessId) }
  }
}
$measures=foreach($id in $known){
  $item=$all | Where-Object {$_.ProcessId -eq $id} | Select-Object -First 1
  $role='host'
  if ($item) {
    if ($item.CommandLine -match '(?:^|\s)--type=([A-Za-z0-9_-]+)') {$role=$Matches[1]}
    else {$role='browser'}
  }
  try {$c=[QaMemory]::Read($id)}
  catch {
    if ($id -ne $RootProcessId -and !(Get-Process -Id $id -ErrorAction SilentlyContinue)) {continue}
    throw
  }
  [pscustomobject]@{
    role=$role
    privateSet=[int64]$c.PrivateWorkingSetSize.ToUInt64()
    privateCommit=[int64]$c.PrivateUsage.ToUInt64()
  }
}
if (!($measures | Where-Object role -eq 'browser') -or
    !($measures | Where-Object role -eq 'renderer') -or
    @($measures | Where-Object { $_.privateSet -le 0 -or $_.privateCommit -le 0 }).Count) {
  throw 'Incomplete WebView2 process sample; not substituting shared working set'
}
[pscustomobject]@{
 width=$rect.Right-$rect.Left
 height=$rect.Bottom-$rect.Top
 processes=@($measures)
} | ConvertTo-Json -Compress -Depth 4
