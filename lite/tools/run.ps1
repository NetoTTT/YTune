# Test driver: starts the MVP exe with a --script, samples RAM/GPU of its tree every 3 s (tagged with
# the current script step) and takes a PrintWindow screenshot of the main window at every "mark:NAME".
param([string]$Tag = 'full', [string]$Script = 'wait:60;quit', [string]$Extra = '', [int]$Max = 400, [string]$Exe = 'E:\rust\targets\native-mvp\app\release\ytune-native-mvp.exe')
$ErrorActionPreference = 'Stop'
$dir = "$PSScriptRoot\results\$Tag"; New-Item -ItemType Directory -Force $dir | Out-Null
Get-ChildItem $dir | Remove-Item
$log = "$dir\log.jsonl"; $ram = "$dir\ram.csv"
$exe = $Exe
$argList = @("--log=$log", "--script=`"$Script`"") + ($Extra -split ' ' | Where-Object { $_ })
$p = Start-Process $exe -ArgumentList $argList -PassThru
Add-Type -ReferencedAssemblies System.Drawing @'
using System; using System.Runtime.InteropServices; using System.Drawing; using System.Drawing.Imaging;
public static class Shot {
  [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, System.Text.StringBuilder s, int n);
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public static IntPtr Find(uint pid, string title) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) {
      var sb = new System.Text.StringBuilder(256); GetWindowText(h, sb, 256); if (sb.ToString() == title) { found = h; return false; } } return true; }, IntPtr.Zero);
    return found;
  }
  public static string Save(IntPtr h, string path) {
    RECT r; GetWindowRect(h, out r); int w = r.R - r.L, hh = r.B - r.T; if (w <= 0 || hh <= 0) return "bad rect";
    using (var bmp = new Bitmap(w, hh)) { using (var g = Graphics.FromImage(bmp)) { var dc = g.GetHdc(); PrintWindow(h, dc, 2); g.ReleaseHdc(dc); }
      bmp.Save(path, ImageFormat.Png); }
    return w + "x" + hh;
  }
}
'@
$marker = 'io.github.netottt.ytune-native-mvp'
[Threading.Thread]::CurrentThread.CurrentCulture = [Globalization.CultureInfo]::InvariantCulture
"t,step,app_priv_mb,wv_priv_mb,total_priv_mb,app_ws_mb,total_ws_mb,gpu_ded_mb,gpu_shared_mb,nproc" | Out-File $ram -Encoding utf8
$t0 = Get-Date; $seen = 0; $step = 'start'; $nextSample = 3
while (-not $p.HasExited -and ((Get-Date) - $t0).TotalSeconds -lt $Max) {
  Start-Sleep -Milliseconds 400
  if (Test-Path $log) {
    $lines = @(Get-Content $log -Encoding utf8)
    for ($i = $seen; $i -lt $lines.Count; $i++) {
      try { $j = $lines[$i] | ConvertFrom-Json } catch { continue }
      if ($j.ev -eq 'script') {
        $step = $j.p.step
        if ($step -like 'mark:*' -or $step -like 'markl:*' -or $step -like 'markm:*') {
          $title = if ($step -like 'markl:*') { 'Entrar com o Google - YTune' } elseif ($step -like 'markm:*') { 'YTune mini' } else { 'YTune' }
          $name = $step.Substring($step.IndexOf(':') + 1); $h = [Shot]::Find([uint32]$p.Id, $title)
          if ($h -ne [IntPtr]::Zero) { "shot $name " + [Shot]::Save($h, "$dir\$name.png") } else { "shot ${name}: window not found" }
        }
      }
    }
    $seen = $lines.Count
  }
  $t = ((Get-Date) - $t0).TotalSeconds
  if ($t -ge $nextSample) {
    $nextSample += 3
    $wv = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" | Where-Object { $_.CommandLine -like "*$marker*" })
    $app = Get-CimInstance Win32_Process -Filter "ProcessId=$($p.Id)"
    if (-not $app) { break }
    $pids = @($p.Id) + @($wv | ForEach-Object ProcessId)
    $appP = $app.PrivatePageCount / 1MB; $wvP = ($wv | Measure-Object PrivatePageCount -Sum).Sum / 1MB
    $ws = (($wv | Measure-Object WorkingSetSize -Sum).Sum + $app.WorkingSetSize) / 1MB
    $ded = 0; $sh = 0
    try {
      $c = (Get-Counter '\GPU Process Memory(*)\Dedicated Usage', '\GPU Process Memory(*)\Shared Usage' -ErrorAction Stop).CounterSamples
      foreach ($s in $c) { if ($s.InstanceName -match '^pid_(\d+)_' -and $pids -contains [int]$Matches[1]) { if ($s.Path -like '*dedicated*') { $ded += $s.CookedValue } else { $sh += $s.CookedValue } } }
    } catch {}
    $r = { param($x) [string][math]::Round($x, 1) }
    "$([int]$t),$($step -replace ',',' '),$(& $r $appP),$(& $r $wvP),$(& $r ($appP+$wvP)),$(& $r ($app.WorkingSetSize/1MB)),$(& $r $ws),$(& $r ($ded/1MB)),$(& $r ($sh/1MB)),$($pids.Count)" | Out-File $ram -Append -Encoding utf8
  }
}
if (-not $p.HasExited) { Stop-Process -Id $p.Id; "killed after $Max s" } else { "exit=$($p.ExitCode)" }

