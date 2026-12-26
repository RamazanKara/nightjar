# certum-login.ps1 against a stand-in for SimplySign Desktop, on a GitHub runner only: made-up account, no
# secrets, SimplySign itself is not installed. Only "server time" asks the network for anything, Certum's file
# server for the time, and is skipped when that doesn't answer. The stand-in sits at SimplySign's
# path, has its two fields and its Enter, and writes down what it was sent. Like a runner on a bad day it takes
# Ctrl+A for a plain "a". Each case spoils one more thing. Should the two scripts ever disagree on that path, the
# login script still can't install the real one: it gets no SHA-256 for it ("no stand-in" shows that), or a wrong one.
param([string]$Script = "$PSScriptRoot\certum-login.ps1", [string[]]$Only)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'This puts a program at SimplySign''s path and runs only on a GitHub runner' }
$app = 'C:\Program Files\Certum\SimplySign Desktop\SimplySignDesktop.exe'
if (Test-Path $app) { throw 'SimplySign Desktop is installed here: this test never touches it' }
$work = Join-Path ([IO.Path]::GetTempPath()) "certum-stand-in-$PID"
New-Item -ItemType Directory -Force $work, (Split-Path $app) | Out-Null
Set-Content "$work\stand-in.cs" @'
using System; using System.Drawing; using System.IO; using System.Runtime.InteropServices; using System.Threading; using System.Windows.Forms;
using Timer = System.Windows.Forms.Timer;
class Field : TextBox {
    public int Extra; public bool Mute, Slow; public char More = '7';
    protected override bool ProcessCmdKey(ref Message m, Keys keys) {
        if (keys == (Keys.Control | Keys.A)) { AppendText("a"); return true; }
        return base.ProcessCmdKey(ref m, keys);
    }
    protected override void WndProc(ref Message m) {
        if (m.Msg == 0x000D && Mute) { m.Result = IntPtr.Zero; return; }
        if (m.Msg == 0x0102 && Slow) Thread.Sleep(4500);
        if (m.Msg == 0x0102 && TextLength == 0 && Extra > 0) {
            Extra--;
            var more = Message.Create(m.HWnd, m.Msg, (IntPtr)More, m.LParam); base.WndProc(ref more);
        }
        base.WndProc(ref m);
    }
}
// Another program's window that takes the front again and again.
class Cover : Form {
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr window);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, IntPtr process);
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint from, uint to, bool attach);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    public Cover() {
        Text = "Cover"; var timer = new Timer { Interval = 20 };
        timer.Tick += (_, __) => {
            if (WindowState == FormWindowState.Minimized) WindowState = FormWindowState.Normal;
            if (GetForegroundWindow() == Handle) return;
            uint own = GetCurrentThreadId(), front = GetWindowThreadProcessId(GetForegroundWindow(), IntPtr.Zero);
            bool joined = front != 0 && AttachThreadInput(own, front, true);
            SetForegroundWindow(Handle);
            if (joined) AttachThreadInput(own, front, false);
        };
        timer.Start();
    }
}
static class Program {
    static Label Say(string text, int top) { return new Label { Text = text, Left = 20, Top = top, Width = 70, Height = 24 }; }
    [STAThread] static void Main() {
        string mode = Environment.GetEnvironmentVariable("STANDIN_MODE"), sent = Environment.GetEnvironmentVariable("STANDIN_SENT");
        if (Path.GetFileName(Application.ExecutablePath) == "cover.exe") { Application.Run(new Cover()); return; }
        var id = new Field { Left = 100, Top = 20, Width = 260 }; var token = new Field { Left = 100, Top = 60, Width = 260 };
        if (mode == "longer once") id.Extra = 1;
        if (mode == "longer") id.Extra = 99;
        if (mode == "longer code") token.Extra = 99;
        if (mode == "invisible") { id.Extra = 99; id.More = '\u200B'; }
        if (mode == "slow") token.Slow = true;
        if (mode == "unreadable") id.Mute = true;
        var form = new Form { Text = "SimplySign Desktop", Width = 420, Height = 200, StartPosition = FormStartPosition.CenterScreen };
        var ok = new Button { Text = "Ok", Left = 100, Top = 110 };
        ok.Click += (_, __) => {
            if (mode == "good") Thread.Sleep(1000); // Let the script finish before the stand-in writes.
            File.AppendAllText(sent, id.Text + "|" + token.Text + "\n");
            File.WriteAllText(sent + ".done", "");
            if (mode == "refused") MessageBox.Show(form, "Invalid user name or token", "SimplySign Desktop"); else form.Hide();
        };
        form.Controls.AddRange(new Control[] { Say("ID:", 20), id, Say(mode == "other form" ? "Code:" : "Token:", 60), token, ok });
        form.AcceptButton = ok;
        var timer = new Timer { Interval = 20 };
        timer.Tick += (_, __) => {
            if (mode == "restless") id.Focus();
            if (mode == "covered") token.Focus(); // the cursor right, the window still behind another one
            if (mode == "second window" && token.TextLength == 6) { timer.Stop(); new Form { Text = "News" }.Show(); }
        };
        timer.Start();
        Application.Run(form);
    }
}
'@
& "$env:SystemRoot\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:winexe "/out:$work\stand-in.exe" "$work\stand-in.cs"
if ($LASTEXITCODE) { throw 'The stand-in was not built' }

# Says the time for the other cases, wrong or late when they want it.
Add-Type -TypeDefinition @'
using System; using System.Net; using System.Net.Sockets; using System.Text; using System.Threading;
public static class Clock {
    public static volatile int Ahead, Late;
    public static int Start() {
        var listener = new TcpListener(IPAddress.Loopback, 0); listener.Start();
        new Thread(() => { while (true) { var client = listener.AcceptTcpClient(); ThreadPool.QueueUserWorkItem(_ => Answer(client)); } }) { IsBackground = true }.Start();
        return ((IPEndPoint)listener.LocalEndpoint).Port;
    }
    static void Answer(TcpClient client) {
        try {
            using (client) {
                var stream = client.GetStream(); stream.Read(new byte[4096], 0, 4096); Thread.Sleep(Late * 1000);
                var answer = Encoding.ASCII.GetBytes("HTTP/1.1 200 OK\r\nDate: " + DateTime.UtcNow.AddSeconds(Ahead).ToString("r") + "\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                stream.Write(answer, 0, answer.Length);
            }
        } catch (Exception) { } // the script didn't wait for a late one
    }
}
'@
$clock = "http://127.0.0.1:$([Clock]::Start())/"

$subject = 'CN=Stand-in for SimplySign'
$rule = 'SimplySign without a network' # certum-login.ps1 -FillOnly makes it
$certificate = New-SelfSignedCertificate -Type CodeSigningCert -Subject $subject -CertStoreLocation Cert:\CurrentUser\My -Provider 'Microsoft Software Key Storage Provider'
# mode, how the script ends, how often something was sent, what the log says
$cases = @(
    @('good', 0, 1, 'SimplySign connected: CN=Stand-in for SimplySign'),
    @('server time', 0, 1, 'SimplySign connected: CN=Stand-in for SimplySign'),
    @('longer once', 0, 1, 'e-mail address reads back longer than what was written \(try 1 of 3\)'),
    @('longer', 1, 0, 'e-mail address can''t be filled in right. Nothing was sent'),
    @('longer code', 1, 0, 'the code can''t be filled in right. Nothing was sent'),
    @('invisible', 1, 0, 'e-mail address reads back longer than what was written \(try 3 of 3\)'),
    @('slow', 1, 0, 'The code ran out before it could be sent. Nothing was sent'),
    @('clock ahead', 1, 0, 'This PC and 127.0.0.1 differ by (19|20|21) seconds. Nothing was sent'),
    @('clock behind', 1, 0, 'This PC and 127.0.0.1 differ by -(19|20|21) seconds. Nothing was sent'),
    @('late answer', 1, 0, '127.0.0.1 didn''t say the time within 5 seconds, three times. Nothing was sent'),
    @('late and ahead', 1, 0, 'This PC and 127.0.0.1 differ by (8|9) seconds. Nothing was sent'),
    @('another clock', 1, 0, 'Another time server is for the tests, which can''t install SimplySign. Nothing was sent'),
    @('unreadable', 1, 0, 'e-mail address reads back empty or not at all'),
    @('other form', 1, 0, 'doesn''t have the two fields this knows'),
    @('restless', 1, 0, 'The cursor doesn''t stay in SimplySign''s field for the code. Nothing was sent'),
    @('covered', 1, 0, 'login window doesn''t stay in front. Nothing was sent'),
    @('no stand-in', 1, 0, 'without its SHA-256 it is not fetched either'),
    @('refused', 1, 1, 'SimplySign refused the login: invalid user name or token'),
    @('fill zero', 1, 0, 'Cannot validate argument on parameter ''FillOnly'''),
    @('fill only', 0, 0, 'Round 3: both fields read back right, not sent'),
    @('second window', 1, 0, 'SimplySign shows 2 windows instead of its login form alone')
)
$account = 'Stand.In+made_up@example.com'
$bad = 0
try {
    foreach ($case in $cases) {
        $mode, $exit, $times, $says = $case
        if ($Only -and $mode -notin $Only) { continue }
        # Windows holds the last case's program for a moment after its end.
        for ($try = 1; $try -le 20; $try++) { try { Copy-Item "$work\stand-in.exe" $app -Force; break } catch { if ($try -eq 20) { throw }; Start-Sleep -Milliseconds 250 } }
        if ($mode -eq 'no stand-in') { Remove-Item $app }
        $sent = "$work\sent.txt"; Remove-Item $sent, "$sent.done" -ErrorAction SilentlyContinue
        $env:STANDIN_MODE = $mode; $env:STANDIN_SENT = $sent
        $fill = $mode -in 'fill only', 'second window'
        if ($fill) { $env:CERTUM_USERNAME = $env:CERTUM_TOTP_SECRET = $null } else { $env:CERTUM_USERNAME = $account; $env:CERTUM_TOTP_SECRET = 'GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ' }
        $env:GITHUB_OUTPUT = "$work\output.txt"; $env:GITHUB_ENV = "$work\env.txt"
        # A refused login brings no certificate; the others find the stand-in's.
        $arguments = @('-NoProfile', '-File', $Script, '-Subject', $(if ($mode -eq 'refused') { 'CN=Nobody' } else { $subject }), '-TimeoutSeconds', '20', '-MsiSha256', $(if ($mode -eq 'another clock') { '0' * 64 } else { 'none' }))
        Remove-NetFirewallRule -DisplayName $rule -ErrorAction SilentlyContinue
        if ($fill) { $arguments += '-FillOnly', '3' } elseif ($mode -eq 'fill zero') { $arguments += '-FillOnly', '0' }
        if ($mode -ne 'server time') { $arguments += '-TimeServer', $clock }
        [Clock]::Ahead = switch ($mode) { 'clock ahead' { -20 } 'clock behind' { 20 } { $_ -in 'late answer', 'late and ahead' } { -8 } default { 0 } }
        [Clock]::Late = switch ($mode) { 'late answer' { 9 } 'late and ahead' { 4 } default { 0 } }
        if ($mode -eq 'covered') { Copy-Item "$work\stand-in.exe" "$work\cover.exe"; Start-Process "$work\cover.exe" }
        $watch = [Diagnostics.Stopwatch]::StartNew()
        $log = (& pwsh @arguments 2>&1 | Out-String); $code = $LASTEXITCODE
        # The certificate already exists. The script can exit before the form handles Enter.
        if ($times -and $code -eq 0) {
            for ($i = 0; $i -lt 100 -and !(Test-Path "$sent.done"); $i++) { Start-Sleep -Milliseconds 50 }
        }
        Get-Process SimplySignDesktop, cover -ErrorAction SilentlyContinue | Stop-Process -Force -PassThru | Wait-Process -Timeout 10
        $lines = @(if (Test-Path $sent) { Get-Content $sent })
        $flat = $log -replace '\x1b\[[0-9;]*m' -replace '\s*\r?\n\s*(\|\s*)?', ' '
        if ($mode -eq 'server time' -and $flat -match 'files\.certum\.eu didn''t say the time') { Write-Host "skipped ${mode}: files.certum.eu didn't answer"; continue }
        $wrong = @(
            if (($log -match 'Sending the login') -ne [bool]$times) { "the log $(if ($times) { 'doesn''t say' } else { 'says' }) that the login is sent" }
            if ($code -ne $exit) { "exit $code instead of $exit" }
            if ($lines.Count -ne $times) { "sent $($lines.Count) times instead of $times" }
            foreach ($line in $lines) { if ($line -cnotmatch "^$([regex]::Escape($account))\|\d{6}$") { "sent something else: $line" } }
            if ($flat -notmatch $says) { "the log doesn't say '$says'" }
            if ($log -match 'Stand\.In|made_up') { 'the log shows the account' }
        )
        $bad += [bool]$wrong
        Write-Host "$(if ($wrong) { 'FAILED' } else { 'passed' }) $mode, $([int]$watch.Elapsed.TotalSeconds) s$(if ($wrong) { ': ' + ($wrong -join '; ') + "`n$log" })"
    }
} finally {
    Remove-NetFirewallRule -DisplayName $rule -ErrorAction SilentlyContinue
    Remove-Item "Cert:\CurrentUser\My\$($certificate.Thumbprint)" -ErrorAction SilentlyContinue
    Remove-Item $app, $work -Recurse -Force -ErrorAction SilentlyContinue
}
if ($bad) { throw "$bad cases failed" }
exit 0 # not the last case's
