# Who has the file open, as the Restart Manager of Windows sees it. Only lists; never closes anything.
param([string]$File, [string]$Log)
Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Runtime.InteropServices; using System.Text;
public static class Rm {
  [StructLayout(LayoutKind.Sequential)] public struct Unique { public int Pid; public System.Runtime.InteropServices.ComTypes.FILETIME Start; }
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)] public struct Info {
    public Unique Process; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string App; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string Service;
    public int Type; public uint Status; public uint Session; [MarshalAs(UnmanagedType.Bool)] public bool Restartable; }
  [DllImport("rstrtmgr.dll", CharSet = CharSet.Unicode)] static extern int RmStartSession(out uint h, int f, StringBuilder key);
  [DllImport("rstrtmgr.dll")] static extern int RmEndSession(uint h);
  [DllImport("rstrtmgr.dll", CharSet = CharSet.Unicode)] static extern int RmRegisterResources(uint h, uint n, string[] files, uint a, IntPtr b, uint c, IntPtr d);
  [DllImport("rstrtmgr.dll")] static extern int RmGetList(uint h, out uint needed, ref uint count, [In, Out] Info[] list, out uint reasons);
  public static List<string> Holders(string file) {
    var r = new List<string>(); uint h; if (RmStartSession(out h, 0, new StringBuilder(64)) != 0) return r;
    try { if (RmRegisterResources(h, 1, new[] { file }, 0, IntPtr.Zero, 0, IntPtr.Zero) != 0) return r;
      uint needed, count = 30, reasons; var list = new Info[30]; if (RmGetList(h, out needed, ref count, list, out reasons) != 0) return r;
      for (int i = 0; i < count; i++) r.Add(list[i].Process.Pid + " type" + list[i].Type + " [" + list[i].App + "] [" + list[i].Service + "] reasons" + reasons);
    } finally { RmEndSession(h); } return r; } }
'@
$seen = @{}
Add-Content -LiteralPath $Log '!RM ready'
while ($true) { foreach ($h in [Rm]::Holders($File)) { if (-not $seen[$h]) { $seen[$h] = 1; if ($h -notmatch 'type[125] \[Multi-Account') { Add-Content -LiteralPath $Log ('!RM {0:ss.fff} {1}' -f (Get-Date), $h) } } }
  Start-Sleep -Milliseconds 15 }
