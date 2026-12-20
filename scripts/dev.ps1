# Dev helper: launch clipo, drive it, and screenshot the result.
#   .\scripts\dev.ps1 -Action panel
#   .\scripts\dev.ps1 -Action settings
#   .\scripts\dev.ps1 -Action fullscreen
#   .\scripts\dev.ps1 -Action capture
#   .\scripts\dev.ps1 -Action panel -Click 224,160

param(
    [ValidateSet("panel", "settings", "fullscreen", "capture")]
    [string]$Action = "panel",
    [string]$Click = "",
    [string]$Out = (Join-Path $env:TEMP "clipo-dev\clipo-shot.png"),
    [switch]$KeepOpen
)

Add-Type -TypeDefinition @"
using System; using System.Text; using System.Runtime.InteropServices;
public class ClipoDev3 {
 [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
 [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
 [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr ctx);
 public delegate bool EnumProc(IntPtr h, IntPtr l);
 [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr l);
}
"@
[void][ClipoDev3]::SetProcessDpiAwarenessContext([IntPtr]-4)

function Get-Windows([int]$procId, [string]$className) {
    $script:acc = New-Object System.Collections.ArrayList
    $cb = [ClipoDev3+EnumProc]{
        param($h, $l)
        $o = 0
        [void][ClipoDev3]::GetWindowThreadProcessId($h, [ref]$o)
        if ($o -eq $procId) {
            $sb = New-Object System.Text.StringBuilder 256
            [void][ClipoDev3]::GetClassNameW($h, $sb, 256)
            if ($sb.ToString() -eq $className) { [void]$script:acc.Add($h) }
        }
        return $true
    }
    [void][ClipoDev3]::EnumWindows($cb, [IntPtr]::Zero)
    return $script:acc
}

function Mouse-LParam([int]$x, [int]$y) { return [IntPtr]((($y -band 0xFFFF) -shl 16) -bor ($x -band 0xFFFF)) }

function Click-At([IntPtr]$hwnd, [int]$x, [int]$y) {
    [void][ClipoDev3]::PostMessageW($hwnd, 0x0200, [IntPtr]0, (Mouse-LParam $x $y))
    Start-Sleep -Milliseconds 120
    [void][ClipoDev3]::PostMessageW($hwnd, 0x0201, [IntPtr]1, (Mouse-LParam $x $y))
    [void][ClipoDev3]::PostMessageW($hwnd, 0x0202, [IntPtr]0, (Mouse-LParam $x $y))
    Start-Sleep -Milliseconds 220
}

$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root "target\release\clipo.exe"
$devDir = Join-Path $env:TEMP "clipo-dev"
New-Item -ItemType Directory -Force -Path $devDir | Out-Null
$err = Join-Path $devDir "clipo-err.txt"

Get-Process clipo -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 300

$proc = Start-Process -FilePath $exe -RedirectStandardError $err -PassThru
Start-Sleep -Milliseconds 1200

$ctrl = [IntPtr]((Get-Windows $proc.Id "clipo.controller") | Select-Object -First 1)
if ($ctrl -eq [IntPtr]::Zero) { Write-Host "no controller"; Get-Content $err; exit 1 }

switch ($Action) {
    "panel"      { [void][ClipoDev3]::PostMessageW($ctrl, 0x8001, [IntPtr]3, [IntPtr]0) }
    "settings"   { [void][ClipoDev3]::PostMessageW($ctrl, 0x8001, [IntPtr]3, [IntPtr]0) }
    "fullscreen" { [void][ClipoDev3]::PostMessageW($ctrl, 0x0312, [IntPtr]2, [IntPtr]0) }
    "capture"    { [void][ClipoDev3]::PostMessageW($ctrl, 0x0312, [IntPtr]1, [IntPtr]0) }
}
Start-Sleep -Milliseconds 700

if ($Action -eq "settings") {
    $panel = [IntPtr]((Get-Windows $proc.Id "clipo.panel") | Select-Object -First 1)
    if ($panel -ne [IntPtr]::Zero) {
        # Gear icon: 346,28 in DIPs at 125% scaling.
        Click-At $panel 433 35
        Start-Sleep -Milliseconds 500
    }
}

if ($Click -ne "") {
    $parts = $Click.Split(",")
    $panel = [IntPtr]((Get-Windows $proc.Id "clipo.panel") | Select-Object -First 1)
    if ($panel -ne [IntPtr]::Zero) {
        Click-At $panel ([int]$parts[0]) ([int]$parts[1])
        Start-Sleep -Milliseconds 400
    }
}

Start-Sleep -Milliseconds 2500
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
Get-Content $err -ErrorAction SilentlyContinue | Select-Object -Last 3

if (-not $KeepOpen) { Get-Process clipo -ErrorAction SilentlyContinue | Stop-Process -Force }
