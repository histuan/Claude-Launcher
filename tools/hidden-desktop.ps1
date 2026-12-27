# Runs a command on a separate, invisible Windows desktop, so the windows it opens never reach the screen or take focus.
# Output and exit code pass through. The clipboard is still shared with the visible desktop.
# If this script is killed (a timeout), everything it started is killed with it.
# Usage: powershell -ExecutionPolicy Bypass -File tools/hidden-desktop.ps1 <command> [arguments...]
# Set SHOW_WINDOWS=1 to watch the windows. CI always runs on its normal desktop.
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class HiddenDesktop {
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  struct STARTUPINFO {
    public int cb; public string lpReserved; public string lpDesktop; public string lpTitle;
    public int dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute, dwFlags;
    public short wShowWindow, cbReserved2;
    public IntPtr lpReserved2, hStdInput, hStdOutput, hStdError;
  }
  [StructLayout(LayoutKind.Sequential)]
  struct PROCESS_INFORMATION { public IntPtr hProcess, hThread; public int dwProcessId, dwThreadId; }

  [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr devmode, uint flags, uint access, IntPtr security);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
  static extern bool CreateProcessW(string app, StringBuilder commandLine, IntPtr processSecurity, IntPtr threadSecurity,
    bool inheritHandles, uint flags, IntPtr environment, string directory, ref STARTUPINFO startup, out PROCESS_INFORMATION process);
  [StructLayout(LayoutKind.Sequential)]
  struct JOB_LIMITS { // JOBOBJECT_EXTENDED_LIMIT_INFORMATION
    public long PerProcessUserTimeLimit, PerJobUserTimeLimit; public uint LimitFlags;
    public UIntPtr MinimumWorkingSetSize, MaximumWorkingSetSize; public uint ActiveProcessLimit;
    public UIntPtr Affinity; public uint PriorityClass, SchedulingClass;
    public ulong Io1, Io2, Io3, Io4, Io5, Io6;
    public UIntPtr ProcessMemoryLimit, JobMemoryLimit, PeakProcessMemoryUsed, PeakJobMemoryUsed;
  }
  [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr CreateJobObjectW(IntPtr security, IntPtr name);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
  [DllImport("kernel32.dll", SetLastError = true)]
  static extern bool SetInformationJobObject(IntPtr job, int infoClass, ref JOB_LIMITS limits, int size);
  [DllImport("kernel32.dll")] static extern IntPtr GetCurrentProcess();
  [DllImport("kernel32.dll")] static extern IntPtr GetStdHandle(int id);
  [DllImport("kernel32.dll")] static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
  [DllImport("kernel32.dll")] static extern bool GetExitCodeProcess(IntPtr process, out int code);

  public static int Run(string commandLine, string directory, bool visible) {
    var startup = new STARTUPINFO();
    startup.cb = Marshal.SizeOf(typeof(STARTUPINFO));
    if (!visible) {
      // The desktop lives until this process and everything started on it are gone.
      string name = "launcher-tests-" + System.Diagnostics.Process.GetCurrentProcess().Id;
      const uint GENERIC_ALL = 0x10000000;
      if (CreateDesktopW(name, IntPtr.Zero, IntPtr.Zero, 0, GENERIC_ALL, IntPtr.Zero) == IntPtr.Zero) throw new Win32Exception();
      startup.lpDesktop = "winsta0\\" + name;
    }
    // This process joins a kill-on-close job and holds its only handle; children join by inheritance.
    IntPtr job = CreateJobObjectW(IntPtr.Zero, IntPtr.Zero);
    var limits = new JOB_LIMITS();
    limits.LimitFlags = 0x2000; // JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    int limitsSize = Marshal.SizeOf(typeof(JOB_LIMITS));
    if (!SetInformationJobObject(job, 9, ref limits, limitsSize) || !AssignProcessToJobObject(job, GetCurrentProcess()))
      throw new Win32Exception();

    startup.dwFlags = 0x100; // STARTF_USESTDHANDLES
    startup.hStdInput = GetStdHandle(-10);
    startup.hStdOutput = GetStdHandle(-11);
    startup.hStdError = GetStdHandle(-12);
    PROCESS_INFORMATION process;
    if (!CreateProcessW(null, new StringBuilder(commandLine), IntPtr.Zero, IntPtr.Zero, true, 0, IntPtr.Zero, directory, ref startup, out process))
      throw new Win32Exception();
    WaitForSingleObject(process.hProcess, 0xFFFFFFFF);
    int code;
    if (!GetExitCodeProcess(process.hProcess, out code)) throw new Win32Exception();
    // A normal end kills nothing: tools/check.ps1 must still see processes the tests left behind.
    limits.LimitFlags = 0;
    SetInformationJobObject(job, 9, ref limits, limitsSize);
    return code;
  }
}
'@

if ($args.Count -eq 0) { throw 'Usage: tools/hidden-desktop.ps1 <command> [arguments...]' }
$commandLine = ($args | ForEach-Object {
  if ("$_" -match '[\s"]' -or "$_" -eq '') { '"' + ("$_" -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"' } else { "$_" }
}) -join ' '
exit [HiddenDesktop]::Run($commandLine, (Get-Location).ProviderPath, ($env:SHOW_WINDOWS -eq '1' -or $env:CI -eq 'true'))
