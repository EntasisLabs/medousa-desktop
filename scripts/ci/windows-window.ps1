# Metadata only: enumerate this exact launch's real top-level app window, not
# Process.MainWindowHandle (which can select a console or Winit event target).
Add-Type @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class MedousaWindowMetadata {
    public delegate bool EnumProc(IntPtr hwnd, IntPtr unused);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr unused);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out int pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int length);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, StringBuilder text, int length);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr hwnd, out Rect rect);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr hwnd, int attribute, out int value, int size);
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int Left, Top, Right, Bottom; }
    public sealed class Window {
        public long Hwnd; public int Pid; public string Title, Class;
        public bool Visible, Minimized; public int? Cloaked;
        public int Left, Top, Right, Bottom;
    }
    public static Window[] Find(int pid) {
        var found = new List<Window>();
        EnumWindows(delegate(IntPtr hwnd, IntPtr unused) {
            int owner;
            GetWindowThreadProcessId(hwnd, out owner);
            if (owner != pid) return true;
            var title = new StringBuilder(128);
            GetWindowText(hwnd, title, title.Capacity);
            if (title.ToString() != "Medousa") return true;
            var windowClass = new StringBuilder(128);
            GetClassName(hwnd, windowClass, windowClass.Capacity);
            Rect r; int cloak;
            if (!GetWindowRect(hwnd, out r)) return true;
            int hr = DwmGetWindowAttribute(hwnd, 14, out cloak, sizeof(int));
            found.Add(new Window { Hwnd = hwnd.ToInt64(), Pid = owner, Title = title.ToString(),
                Class = windowClass.ToString(), Visible = IsWindowVisible(hwnd), Minimized = IsIconic(hwnd),
                Cloaked = hr == 0 ? (int?)cloak : null, Left = r.Left, Top = r.Top, Right = r.Right, Bottom = r.Bottom });
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }
}
'@

function Wait-MedousaWindow([Diagnostics.Process]$Process, [int]$TimeoutSeconds = 30) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($Process.HasExited) { throw "App exited ($($Process.ExitCode)) before the Medousa window was visible" }
        $observed = @([MedousaWindowMetadata]::Find($Process.Id))
        $visible = $observed | Where-Object {
            $_.Visible -and !$_.Minimized -and $_.Cloaked -eq 0 -and $_.Right -gt $_.Left -and $_.Bottom -gt $_.Top
        } | Select-Object -First 1
        if ($visible) {
            return [ordered]@{ session = $Process.SessionId; elapsedMs = $clock.ElapsedMilliseconds; window = $visible }
        }
        Start-Sleep -Milliseconds 100
    } while ($clock.Elapsed.TotalSeconds -lt $TimeoutSeconds)
    throw "PID $($Process.Id) did not show a Medousa window within ${TimeoutSeconds}s; last metadata: $(ConvertTo-Json -InputObject $observed -Compress)"
}
