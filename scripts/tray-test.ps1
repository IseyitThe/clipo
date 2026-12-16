# Starts clipo, asks it where its tray icon is, then clicks that spot with real input.
Add-Type -TypeDefinition @"
using System; using System.Text; using System.Runtime.InteropServices;
public class TrayHit {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint flags, int dx, int dy, uint data, UIntPtr extra);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  public static void Click(int x, int y) {
    SetCursorPos(x, y);
    System.Threading.Thread.Sleep(150);
    mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
    System.Threading.Thread.Sleep(80);
    mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
  }
}
"@
[void][TrayHit]::SetProcessDpiAwarenessContext([IntPtr]-4)

function Get-PanelVisible([int]$procId) {
    $script:seen = $false
    $cb = [TrayHit+EnumProc]{
        param($h, $l)
        $o = 0
        [void][TrayHit]::GetWindowThreadProcessId($h, [ref]$o)
        if ($o -eq $procId) {
            $sb = New-Object System.Text.StringBuilder 256
            [void][TrayHit]::GetClassNameW($h, $sb, 256)
            if ($sb.ToString() -eq "clipo.panel" -and [TrayHit]::IsWindowVisible($h)) { $script:seen = $true }
        }
        return $true
    }
    [void][TrayHit]::EnumWindows($cb, [IntPtr]::Zero)
    return $script:seen
}

$dir = Join-Path $env:TEMP "clipo-dev"
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$err = Join-Path $dir "tray-rect.txt"
Remove-Item $err -ErrorAction SilentlyContinue
Get-Process clipo -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 400

$p = Start-Process -FilePath "$PSScriptRoot\..\target\release\clipo.exe" -ArgumentList "--tray-rect" -RedirectStandardError $err -PassThru
Start-Sleep -Milliseconds 2000
$line = (Get-Content $err -ErrorAction SilentlyContinue | Where-Object { $_ -match 'tray rect' } | Select-Object -First 1)
Write-Host $line

if ($line -match 'Some\(\((-?\d+), (-?\d+), (-?\d+), (-?\d+)\)\)') {
    $l = [int]$matches[1]; $t = [int]$matches[2]; $r = [int]$matches[3]; $b = [int]$matches[4]
    $x = [int](($l + $r) / 2)
    $y = [int](($t + $b) / 2)
    Write-Host "icon centre $x,$y  panel before=$((Get-PanelVisible $p.Id))"
    [TrayHit]::Click($x, $y)
    Start-Sleep -Milliseconds 1200
    Write-Host "panel after=$((Get-PanelVisible $p.Id))"
} else {
    Write-Host "no rect reported (icon may be in the overflow flyout)"
}

Get-Process clipo -ErrorAction SilentlyContinue | Stop-Process -Force
