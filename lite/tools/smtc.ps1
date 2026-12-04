# SMTC probe: lists media sessions and, with -Next, sends "next track" ONLY to the session whose app id
# matches -Match (our MVP exe), never to other players. Output: one line per session.
param([string]$Match = 'ytune-native-mvp', [switch]$Next)
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($op, [Type]$t) { $task = $asTask.MakeGenericMethod($t).Invoke($null, @($op)); $task.Wait(-1) | Out-Null; $task.Result }
[Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager, Windows.Media.Control, ContentType = WindowsRuntime] | Out-Null
$mgr = Await ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager]::RequestAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager])
foreach ($s in $mgr.GetSessions()) {
  $p = Await ($s.TryGetMediaPropertiesAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties])
  $mine = ($s.SourceAppUserModelId -like 'msedgewebview2*') -and ($p.Title -eq $Match)
  "app=$($s.SourceAppUserModelId) mine=$mine status=$($s.GetPlaybackInfo().PlaybackStatus) title=$($p.Title) artist=$($p.Artist)"
  if ($Next -and $mine) { $r = Await ($s.TrySkipNextAsync()) ([bool]); "  next sent: $r" }
}

