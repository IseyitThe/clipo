# Dev helper: launch clipo, drive it, and save a screenshot of the result.
# Usage:
#   .\scripts\dev.ps1 -Action panel
#   .\scripts\dev.ps1 -Action capture        (sends WM_HOTKEY id 1 = area hotkey)
#   .\scripts\dev.ps1 -Action fullscreen     (sends WM_HOTKEY id 2)
#   .\scripts\dev.ps1 -Action panel -KeepOpen

param(
    [ValidateSet("panel", "capture", "fullscreen")]
    [string]$Action = "panel",
    [string]$Out = "C:\Users\Alper\AppData\Local\Temp\opencode\clipo-shot.png",
    [switch]$KeepOpen
)

Add-Type -TypeDefinition @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class ClipoDev {
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
}
"@ -ErrorAction SilentlyContinue

[void][ClipoDev]::SetProcessDpiAwarenessContext([IntPtr]-4)

$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root "target\debug\clipo.exe"
Get-Process clipo -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 300

$proc = Start-Process -FilePath $exe -PassThru
Start-Sleep -Milliseconds 1200

$script:ctrl = [IntPtr]::Zero
$cb = [ClipoDev+EnumProc]{
    param($h, $l)
    $owner = 0
    [void][ClipoDev]::GetWindowThreadProcessId($h, [ref]$owner)
    if ($owner -eq $proc.Id) {
        $sb = New-Object System.Text.StringBuilder 256
        [void][ClipoDev]::GetClassNameW($h, $sb, 256)
        if ($sb.ToString() -eq "clipo.controller") { $script:ctrl = $h }
    }
    return $true
}
[void][ClipoDev]::EnumWindows($cb, [IntPtr]::Zero)

if ($script:ctrl -eq [IntPtr]::Zero) {
    Write-Host "controller window not found (pid $($proc.Id))"
    exit 1
}

switch ($Action) {
    "panel"      { [void][ClipoDev]::PostMessageW($script:ctrl, 0x8001, [IntPtr]3, [IntPtr]0) }
    "capture"    { [void][ClipoDev]::PostMessageW($script:ctrl, 0x0312, [IntPtr]1, [IntPtr]0) }
    "fullscreen" { [void][ClipoDev]::PostMessageW($script:ctrl, 0x0312, [IntPtr]2, [IntPtr]0) }
}

Start-Sleep -Milliseconds 1400

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$bmp = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
$gfx = [System.Drawing.Graphics]::FromImage($bmp)
$gfx.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
$bmp.Save($Out)
$gfx.Dispose()
$bmp.Dispose()

$mem = [math]::Round((Get-Process -Id $proc.Id).WorkingSet64 / 1MB, 1)
Write-Host "pid=$($proc.Id) ws=${mem}MB shot=$Out"

if (-not $KeepOpen) {
    Get-Process clipo -ErrorAction SilentlyContinue | Stop-Process -Force
}
