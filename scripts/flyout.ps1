# Opens the hidden-icons flyout and screenshots it, so the tray icon can be located.
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public class Fly {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr c);
  public static void Click(int x, int y) {
    SetCursorPos(x, y);
    System.Threading.Thread.Sleep(150);
    mouse_event(0x0002, 0, 0, 0, UIntPtr.Zero);
    System.Threading.Thread.Sleep(80);
    mouse_event(0x0004, 0, 0, 0, UIntPtr.Zero);
  }
}
"@
[void][Fly]::SetProcessDpiAwarenessContext([IntPtr]-4)

Get-Process clipo -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 400
$p = Start-Process -FilePath "$PSScriptRoot\..\target\release\clipo.exe" -PassThru
Start-Sleep -Milliseconds 1800

$root = [System.Windows.Automation.AutomationElement]::RootElement
$byName = New-Object System.Windows.Automation.PropertyCondition(
    [System.Windows.Automation.AutomationElement]::NameProperty, "Show Hidden Icons")
$chevron = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $byName)
if (-not $chevron) {
    Write-Host "chevron not found by name; dumping taskbar buttons"
    foreach ($el in $root.FindAll([System.Windows.Automation.TreeScope]::Descendants,
            (New-Object System.Windows.Automation.PropertyCondition(
                [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
                [System.Windows.Automation.ControlType]::Button)))) {
        Write-Host "  button: '$($el.Current.Name)'"
    }
    exit 1
}

$pt = $chevron.GetClickablePoint()
Write-Host "chevron at $($pt.X),$($pt.Y)"
[Fly]::Click([int]$pt.X, [int]$pt.Y)
Start-Sleep -Milliseconds 900

Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($b.Location, [System.Drawing.Point]::Empty, $b.Size)
$dir = Join-Path $env:TEMP "clipo-dev"
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$out = Join-Path $dir "flyout.png"
$bmp.Save($out)
$g.Dispose(); $bmp.Dispose()
Write-Host "saved $out (pid $($p.Id) still running)"
