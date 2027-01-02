# fast.ps1 -Root <进程号,…>：这几个进程和它们的子孙不走能效核，直到它们都退出。
#
# Windows 11 把没有窗口的进程当后台：有能效核的处理器上放过去，还压着频率。在后台的会话里编译、测试因此慢好几倍，
# 处理器看着却是闲的。这项设置不传给子进程，所以隔一会儿看一遍有没有新起的。tools/check.mjs 用它；别的命令：
#   pwsh -File tools/fast.ps1 -Root <它的进程号>
param([Parameter(Mandatory)] [int[]] $Root)
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Power {
  [StructLayout(LayoutKind.Sequential)] struct State { public uint Version, ControlMask, StateMask; }
  [DllImport("kernel32.dll")] static extern bool SetProcessInformation(IntPtr process, int kind, ref State state, int size);
  // ProcessPowerThrottling，EXECUTION_SPEED：不省电
  public static void Full(IntPtr process) { var s = new State { Version = 1, ControlMask = 1 }; SetProcessInformation(process, 4, ref s, Marshal.SizeOf(s)); }
}
'@
$done = @{}
while ($Root | Where-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue }) {
    $kids = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId | Group-Object ParentProcessId -AsHashTable -AsString
    $todo = [Collections.Generic.Queue[int]]::new($Root)
    $seen = [Collections.Generic.HashSet[int]]::new()
    while ($todo.Count) {
        $id = $todo.Dequeue()
        if (-not $seen.Add($id)) { continue }
        if (-not $done[$id]) { try { [Power]::Full((Get-Process -Id $id -ErrorAction Stop).Handle); $done[$id] = $true } catch { } }
        foreach ($kid in $kids["$id"]) { $todo.Enqueue($kid.ProcessId) }
    }
    Start-Sleep -Milliseconds 1000
}
