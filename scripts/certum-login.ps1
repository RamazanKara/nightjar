# Logs a GitHub-hosted Windows runner in to Certum SimplySign, so that signtool can sign with
# the maintainer's code signing certificate ("Open Source Developer Ramazan Kara"), whose key
# stays in Certum's cloud. Used by Rubylight's signing-check.yml and by
# Nightjar's release.yml.
#
#   $env:CERTUM_USERNAME = <the Certum account's e-mail>
#   $env:CERTUM_TOTP_SECRET = <the secret= value of the otpauth URI Certum issued>
#   .\certum-login.ps1                # installs SimplySign Desktop, logs in, waits for the certificate
#   .\certum-login.ps1 -SelfTest      # checks the TOTP code against RFC 6238's SHA-256 vector only
#   .\certum-login.ps1 -FillOnly 20   # on a GitHub runner: fills in made-up values 20 times and reads
#                                     # them back, with SimplySign cut off the network, and sends nothing
#
# SimplySign Desktop has no command-line login, so this starts it, writes the e-mail address and
# the current six-digit code (TOTP, HMAC-SHA-256, 30 s) into the two fields of its login window and
# presses Enter. The characters go straight to the fields, not through the keyboard: typed keys lost
# their Ctrl, and an "a" for "select all" ended up in front of the address (23 December 2026).
# Enter is the only key this ever presses, once, and only when both fields read back exactly right,
# the window is in front, the cursor is in the code's field and the code is still valid for 6 seconds.
# Otherwise it stops without sending, after a few tries where another one can help, as it does when it
# can't find or read the fields or when this PC's clock is more than 5 seconds off. "Sending the login"
# is the last line before Enter: a log that ends with this script's own error and doesn't have that line
# says that nothing was sent, and signing_logins.py says how to clear it at once. A log that just breaks off says nothing.
# Wrong codes lock the account: a login that is refused or brings no certificate prints which windows
# are open and what SimplySign's say. Don't run the job again then; the maintainer looks at the
# account first. Rubylight and Nightjar share the account: never two logins at once. Each job stops
# before this script while the other repository's is under way.
# test-certum-login.ps1 tries all this on a stand-in for SimplySign.
# Neither the secret, a code nor what stands in a field is ever printed. The certificate's SHA-1 thumbprint goes to the step output
# `thumbprint` and to $env:GITHUB_ENV as CERTUM_THUMBPRINT.
param(
    [string]$MsiVersion = '9.4.4.92',
    [string]$MsiSha256 = '8ec420fc27798b86078b7bd02fe7152097e1b3005bab51820eaca8e57df84da3',
    [string]$Subject = 'CN=Open Source Developer Ramazan Kara',
    [int]$TimeoutSeconds = 120,
    [string]$TimeServer = 'https://files.certum.eu/',
    [switch]$SelfTest,
    # Not 0, which an empty variable would give: that would be the real login.
    [ValidateRange(1, 100)][int]$FillOnly
)
$ErrorActionPreference = 'Stop'

function ConvertFrom-Base32([string]$Text) {
    $alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'
    $clean = ($Text -replace '[\s=-]', '').ToUpperInvariant()
    $bytes = [Collections.Generic.List[byte]]::new()
    $buffer = 0; $bits = 0
    foreach ($char in $clean.ToCharArray()) {
        $index = $alphabet.IndexOf($char)
        if ($index -lt 0) { throw 'The TOTP secret is not Base32' }
        $buffer = (($buffer -shl 5) -bor $index) -band 0xFFFF; $bits += 5
        if ($bits -ge 8) { $bits -= 8; $bytes.Add([byte](($buffer -shr $bits) -band 0xFF)) }
    }
    $bytes.ToArray()
}
function Get-Totp([byte[]]$Key, [long]$UnixTime, [int]$Digits = 6, [int]$Period = 30) {
    $counter = [BitConverter]::GetBytes([long][math]::Floor($UnixTime / $Period))
    if ([BitConverter]::IsLittleEndian) { [Array]::Reverse($counter) }
    $hmac = [Security.Cryptography.HMACSHA256]::new($Key)
    try { $hash = $hmac.ComputeHash($counter) } finally { $hmac.Dispose() }
    $offset = $hash[$hash.Length - 1] -band 0x0F
    $binary = (([int]$hash[$offset] -band 0x7F) -shl 24) -bor ([int]$hash[$offset + 1] -shl 16) -bor ([int]$hash[$offset + 2] -shl 8) -bor [int]$hash[$offset + 3]
    ($binary % [math]::Pow(10, $Digits)).ToString().PadLeft($Digits, '0')
}
# RFC 6238 appendix B, SHA-256: the 32-byte ASCII key "1234567890..." at T = 59 and 1111111109.
$vectorKey = [Text.Encoding]::ASCII.GetBytes('12345678901234567890123456789012')
foreach ($vector in @(@(59, '46119246'), @(1111111109, '68084774'))) {
    if ((Get-Totp $vectorKey $vector[0] 8) -ne $vector[1]) { throw "TOTP self-test failed at T=$($vector[0])" }
}
if ((ConvertFrom-Base32 'GEZDGNBVGY3TQOJQ' | ForEach-Object { [char]$_ }) -join '' -ne '1234567890') { throw 'Base32 self-test failed' }
Write-Host 'TOTP self-test passed'
if ($SelfTest) { return }

if ($FillOnly) {
    if ($env:CERTUM_USERNAME -or $env:CERTUM_TOTP_SECRET) { throw '-FillOnly takes made-up values only: run it without the account' }
    $account = 'Nobody+made_up@example.com'
    $key = $vectorKey
} else {
    if (!$env:CERTUM_USERNAME -or !$env:CERTUM_TOTP_SECRET) { throw 'CERTUM_USERNAME and CERTUM_TOTP_SECRET must be set' }
    $account = $env:CERTUM_USERNAME
    $key = ConvertFrom-Base32 $env:CERTUM_TOTP_SECRET
}
if ($account -match '[\x00-\x1F]') { throw 'The account has a control character in it' }
if ($key.Length -lt 10) { throw 'The TOTP secret is too short' }
if (!$FillOnly) {
    if ($PSBoundParameters.ContainsKey('TimeServer') -and $MsiSha256 -match '^[0-9a-f]{64}$') { throw 'Another time server is for the tests, which can''t install SimplySign. Nothing was sent, no login was used' }
    # A code from a clock that is off is a wrong code. Certum's file server says the time; github.com's answers
    # can be stored ones, 12 seconds old.
    $server = ([uri]$TimeServer).Host
    $there = $null
    for ($try = 1; $try -le 3 -and !$there; $try++) {
        # Each try has its own start, and a late answer doesn't count: it would hide a clock that runs ahead.
        $asked = [DateTimeOffset]::UtcNow
        try {
            $there = [DateTimeOffset]::Parse((Invoke-WebRequest $TimeServer -Method Head -SkipHttpErrorCheck -TimeoutSec 5).Headers['Date'][0], [cultureinfo]::InvariantCulture)
            $answered = [DateTimeOffset]::UtcNow
        } catch { Start-Sleep -Seconds 2 }
    }
    if (!$there) { throw "$server didn't say the time within 5 seconds, three times. Nothing was sent, no login was used" }
    # The server said it somewhere between the two: within 5 seconds of both, or this doesn't know.
    $ahead = if ($there -lt $answered.AddSeconds(-5)) { $answered - $there } elseif ($there -gt $asked.AddSeconds(5)) { $asked - $there }
    if ($ahead) { throw "This PC and $server differ by $([int]$ahead.TotalSeconds) seconds. Nothing was sent, no login was used" }
}

# SimplySign Desktop, pinned by version and SHA-256, signed by its publisher.
$app = 'C:\Program Files\Certum\SimplySign Desktop\SimplySignDesktop.exe'

# -FillOnly: SimplySignDesktop.exe never gets a network, so its login window can't reach Certum whatever it does.
# The rule covers that program only. Shown with curl in its place: it gets out before the rule and not after it,
# while curl at its own place still does.
function Block-Network {
    if ($env:GITHUB_ACTIONS -ne 'true') { throw '-FillOnly changes the firewall and runs only on a GitHub runner' }
    $aside = "$app.aside"
    New-Item -ItemType Directory -Force (Split-Path $app) | Out-Null
    if (Test-Path $app) { Move-Item $app $aside }
    try {
        $curl = "$env:SystemRoot\System32\curl.exe"
        Copy-Item $curl $app
        $reach = {
            param($Program, $Tries)
            for ($try = 1; $try -le $Tries; $try++) {
                & $Program --silent --head --max-time 15 --output NUL https://github.com
                if ($LASTEXITCODE -eq 0) { return $true }
                Start-Sleep -Seconds 2
            }
            $false
        }
        if (!(& $reach $app 3)) { throw 'curl has no network, so the block could not be shown. Nothing was filled in' }
        Set-NetFirewallProfile -Profile Domain, Private, Public -Enabled True
        New-NetFirewallRule -DisplayName 'SimplySign without a network' -Direction Outbound -Program $app -Action Block | Out-Null
        if (& $reach $app 1) { throw "The firewall doesn't hold SimplySign's path back. Nothing was filled in" }
        if (!(& $reach $curl 3)) { throw 'The network is gone for other programs too, so the block could not be shown. Nothing was filled in' }
    } finally {
        Remove-Item $app -Force -ErrorAction SilentlyContinue
        if (Test-Path $aside) { Move-Item $aside $app }
    }
    $global:LASTEXITCODE = 0 # curl's failure was the point
    Write-Host 'SimplySignDesktop.exe is cut off the network'
}
if (!(Test-Path $app)) {
    if ($MsiSha256 -notmatch '^[0-9a-f]{64}$') { throw 'SimplySign Desktop is not installed, and without its SHA-256 it is not fetched either' }
    $msi = Join-Path ([IO.Path]::GetTempPath()) "SimplySignDesktop-$MsiVersion.msi"
    Invoke-WebRequest "https://files.certum.eu/software/SimplySignDesktop/Windows/$MsiVersion/SimplySignDesktop-$MsiVersion-64-bit-en.msi" -OutFile $msi -MaximumRetryCount 3 -RetryIntervalSec 10
    $sha = (Get-FileHash $msi -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($sha -ne $MsiSha256) { throw "SimplySignDesktop-$MsiVersion.msi is $sha, expected $MsiSha256" }
    $signature = Get-AuthenticodeSignature $msi
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notlike 'CN=Asseco Data Systems S.A.,*') { throw "The SimplySign installer's signature is $($signature.Status)" }
}
if ($FillOnly) { Block-Network }
if (!(Test-Path $app)) {
    $process = Start-Process msiexec.exe -ArgumentList '/i', "`"$msi`"", '/qn', '/norestart' -Wait -PassThru
    if ($process.ExitCode -notin 0, 3010 -or !(Test-Path $app)) { throw "SimplySign Desktop did not install (msiexec exit $($process.ExitCode))" }
}

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class CertumWindow {
    delegate bool Visit(IntPtr window, IntPtr context);
    [StructLayout(LayoutKind.Sequential)] struct Rect { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] struct ThreadInfo {
        public int Size, Flags; public IntPtr Active, Focus, Capture, Menu, Move, Caret; public Rect CaretRect;
    }
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] static extern bool BringWindowToTop(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, Visit visit, IntPtr context);
    [DllImport("user32.dll")] static extern bool EnumWindows(Visit visit, IntPtr context);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern bool IsWindowEnabled(IntPtr window);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll")] static extern bool GetGUIThreadInfo(uint thread, ref ThreadInfo info);
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint from, uint to, bool attach);
    [DllImport("user32.dll")] static extern IntPtr SetFocus(IntPtr window);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr window, StringBuilder name, int size);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessageTimeoutW(IntPtr window, uint message, IntPtr w, StringBuilder l, uint flags, uint wait, out IntPtr result);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessageTimeoutW(IntPtr window, uint message, IntPtr w, IntPtr l, uint flags, uint wait, out IntPtr result);

    static string ClassOf(IntPtr window) { var name = new StringBuilder(256); GetClassNameW(window, name, 256); return name.ToString(); }
    static List<IntPtr> Children(IntPtr parent) {
        var found = new List<IntPtr>();
        EnumChildWindows(parent, (window, _) => { found.Add(window); return true; }, IntPtr.Zero);
        return found;
    }
    // What a control says, asked of the control itself; null when it doesn't answer.
    public static string Read(IntPtr control) {
        var text = new StringBuilder(1024); IntPtr length;
        return SendMessageTimeoutW(control, 0x000D, (IntPtr)text.Capacity, text, 2, 5000, out length) == IntPtr.Zero ? null : text.ToString();
    }
    // The one text field on the same row as its label; zero when there is none, or more than one.
    public static IntPtr Field(IntPtr window, string label) {
        var field = IntPtr.Zero;
        var controls = Children(window);
        foreach (var beside in controls) {
            if (ClassOf(beside).IndexOf("EDIT", StringComparison.OrdinalIgnoreCase) >= 0 || !IsWindowVisible(beside) || Read(beside) != label) continue;
            Rect row; GetWindowRect(beside, out row);
            foreach (var control in controls) {
                Rect place; GetWindowRect(control, out place);
                int middle = (place.Top + place.Bottom) / 2;
                if (ClassOf(control).IndexOf("EDIT", StringComparison.OrdinalIgnoreCase) < 0 || !IsWindowVisible(control) || !IsWindowEnabled(control)
                    || middle < row.Top || middle > row.Bottom || control == field) continue;
                if (field != IntPtr.Zero) return IntPtr.Zero;
                field = control;
            }
        }
        return field;
    }
    // Empties the field, then gives it one character after the other, as the keyboard would, but only to this field.
    public static bool Write(IntPtr field, string text) {
        IntPtr result;
        if (SendMessageTimeoutW(field, 0x000C, IntPtr.Zero, new StringBuilder(), 2, 5000, out result) == IntPtr.Zero) return false;
        foreach (char character in text)
            if (SendMessageTimeoutW(field, 0x0102, (IntPtr)character, (IntPtr)1, 2, 5000, out result) == IntPtr.Zero) return false;
        return true;
    }
    // Windows lets only the program in front give the front away, so this joins that one's input for a moment.
    public static void Front(IntPtr window) {
        ShowWindow(window, 9);
        if (SetForegroundWindow(window) && GetForegroundWindow() == window) return;
        uint process, own = GetCurrentThreadId(), thread = GetWindowThreadProcessId(GetForegroundWindow(), out process);
        bool joined = thread != 0 && thread != own && AttachThreadInput(own, thread, true);
        try { BringWindowToTop(window); SetForegroundWindow(window); } finally { if (joined) AttachThreadInput(own, thread, false); }
    }
    public static bool HasFocus(IntPtr field) {
        uint process; var info = new ThreadInfo(); info.Size = Marshal.SizeOf(typeof(ThreadInfo));
        return GetGUIThreadInfo(GetWindowThreadProcessId(field, out process), ref info) && info.Focus == field;
    }
    public static void Focus(IntPtr field) {
        uint process, own = GetCurrentThreadId(), thread = GetWindowThreadProcessId(field, out process);
        if (!AttachThreadInput(own, thread, true)) return;
        try { SetFocus(field); } finally { AttachThreadInput(own, thread, false); }
    }
    // The visible windows of a program, none of them a child.
    public static IntPtr[] Windows(int process) {
        var found = new List<IntPtr>();
        EnumWindows((window, _) => {
            uint owner; GetWindowThreadProcessId(window, out owner);
            if (owner == process && IsWindowVisible(window)) found.Add(window);
            return true;
        }, IntPtr.Zero);
        return found.ToArray();
    }
    // The texts of the message windows a program has open.
    public static string Messages(int process) {
        var said = new List<string>();
        foreach (var window in Windows(process))
            if (ClassOf(window) == "#32770")
                foreach (var control in Children(window)) if (ClassOf(control) == "Static") said.Add(Read(control));
        return string.Join(" ", said).Trim();
    }
}
'@
$shell = New-Object -ComObject WScript.Shell
function Get-LoginWindow {
    Get-Process SimplySignDesktop -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 -and $_.MainWindowTitle } | Select-Object -First 1
}
function Show-LoginWindow {
    $window = Get-LoginWindow
    if (!$window) { return $false }
    [CertumWindow]::Front($window.MainWindowHandle)
    Start-Sleep -Milliseconds 500
    $true
}
# How a field differs from what was written into it, never what stands in it. '' when it's right.
function Get-Difference([IntPtr]$Field, [string]$Wanted) {
    $text = [CertumWindow]::Read($Field)
    # Not -ceq: that passes over characters nobody sees.
    if ([string]::Equals($text, $Wanted, [StringComparison]::Ordinal)) { '' }
    elseif (!$text) { 'reads back empty or not at all' }
    elseif ($text.Length -gt $Wanted.Length) { 'reads back longer than what was written' }
    elseif ($text.Length -lt $Wanted.Length) { 'reads back shorter than what was written' }
    else { 'reads back as other text of the same length' }
}
# Fills one field until it reads back right, three times at most. Sends nothing.
function Set-Field([string]$Name, [IntPtr]$Field, [scriptblock]$Text) {
    for ($try = 1; $try -le 3; $try++) {
        $wanted = & $Text
        $written = [CertumWindow]::Write($Field, $wanted)
        Start-Sleep -Milliseconds 200
        $difference = if ($written) { Get-Difference $Field $wanted } else { "doesn't answer" }
        if (!$difference) { return $wanted }
        Write-Host "SimplySign's field for the $Name $difference (try $try of 3)"
    }
    throw "SimplySign's field for the $Name can't be filled in right. Nothing was sent, no login was used"
}
# A code made at least 5 seconds after its 30 began and with at least 15 left.
function Get-FreshCode {
    while (($second = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() % 30) -lt 5 -or $second -gt 15) { Start-Sleep -Milliseconds 500 }
    Get-Totp $key ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds())
}
# Both fields filled in and read back, the window in front, the cursor in the code's field. Sends nothing.
function Set-Login {
    if (!(Show-LoginWindow)) { throw 'The SimplySign Desktop login window is gone' }
    $window = (Get-LoginWindow).MainWindowHandle
    $fields = foreach ($label in 'ID:', 'Token:') { [CertumWindow]::Field($window, $label) }
    if ($fields -contains [IntPtr]::Zero -or $fields[0] -eq $fields[1]) {
        throw "SimplySign's login window doesn't have the two fields this knows (another version?). Nothing was sent, no login was used"
    }
    [void](Set-Field 'e-mail address' $fields[0] { $account })
    $code = Set-Field 'code' $fields[1] { if ($FillOnly) { Get-Totp $key ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds()) } else { Get-FreshCode } }
    for ($try = 1; $try -le 3; $try++) {
        if (!(Show-LoginWindow)) { throw 'The SimplySign Desktop login window is gone' }
        [CertumWindow]::Focus($fields[1])
        Start-Sleep -Milliseconds 100
        if (!($wrong = Test-Login $window $fields $code)) { return }
    }
    throw "$wrong. Nothing was sent, no login was used"
}
# What speaks against pressing Enter now, '' when nothing does. The code's time last: a field can take seconds to answer.
function Test-Login([IntPtr]$Window, [IntPtr[]]$Fields, [string]$Code) {
    if ($difference = Get-Difference $Fields[0] $account) { "SimplySign's field for the e-mail address $difference" }
    elseif ($difference = Get-Difference $Fields[1] $Code) { "SimplySign's field for the code $difference" }
    elseif ([CertumWindow]::GetForegroundWindow() -ne $Window) { "SimplySign's login window doesn't stay in front" }
    elseif (![CertumWindow]::HasFocus($Fields[1])) { "The cursor doesn't stay in SimplySign's field for the code" }
    elseif (!$FillOnly -and $Code -cne (Get-Totp $key ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() + 6))) { 'The code ran out before it could be sent' }
    else { '' }
}
function Get-Certificate {
    $now = Get-Date
    Get-ChildItem Cert:\CurrentUser\My | Where-Object {
        ($_.Subject -eq $Subject -or $_.Subject.StartsWith("$Subject,")) -and $_.HasPrivateKey -and $_.NotBefore -le $now -and $_.NotAfter -gt $now
    } | Sort-Object NotAfter -Descending | Select-Object -First 1
}

# These logs are public: no account, code or card number. The account first, as it can hold digits.
function Hide-Private([string]$Text) {
    if ($env:CERTUM_USERNAME) { $Text = $Text -replace [regex]::Escape($env:CERTUM_USERNAME), '(account)' }
    $Text -replace '\d(?:[ -]?\d){5,}', '(number)'
}
# Why a login failed: SimplySign says it only on the screen. Never fails itself.
function Write-Screen {
    try {
        $front = [CertumWindow]::GetForegroundWindow()
        foreach ($process in Get-Process | Where-Object { $_.MainWindowHandle -ne 0 -and $_.MainWindowTitle }) {
            Write-Host "Window: $($process.ProcessName) '$(Hide-Private $process.MainWindowTitle)'$(if ($process.MainWindowHandle -eq $front) { ', in front' })"
        }
        Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
        $everything = [Windows.Automation.Condition]::TrueCondition
        foreach ($id in (Get-Process SimplySignDesktop -ErrorAction SilentlyContinue).Id) {
            $own = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::ProcessIdProperty, $id)
            foreach ($window in [Windows.Automation.AutomationElement]::RootElement.FindAll('Children', $own)) {
                # Never what stands in a field: half an address would slip past Hide-Private.
                $names = @($window.Current.Name) + @($window.FindAll('Descendants', $everything) | Where-Object { $_.Current.ClassName -notmatch 'edit' } | ForEach-Object { $_.Current.Name })
                Write-Host "SimplySign says: $(Hide-Private (($names | Where-Object { $_ } | Select-Object -Unique) -join ' | '))"
            }
        }
    } catch { Write-Host "The screen could not be read: $($_.Exception.Message)" }
}

# The first start sets SimplySign up in the tray; starting it again opens its login window.
(New-Object -ComObject Shell.Application).MinimizeAll()
for ($start = 1; $start -le 6 -and !(Get-LoginWindow); $start++) {
    Start-Process $app
    Start-Sleep -Seconds 4
}
if (!(Get-LoginWindow)) { Write-Screen; throw 'The SimplySign Desktop login window did not open' }

if ($FillOnly) {
    # Any other window than the login form, or another form, ends it: something was not as expected.
    $form = (Get-LoginWindow).MainWindowHandle
    function Assert-OnlyForm {
        $open = @(foreach ($id in (Get-Process SimplySignDesktop -ErrorAction SilentlyContinue).Id) { [CertumWindow]::Windows($id) })
        if ($open.Count -ne 1 -or $open[0] -ne $form) { Write-Screen; throw "SimplySign shows $($open.Count) windows instead of its login form alone. Stopped" }
    }
    for ($round = 1; $round -le $FillOnly; $round++) {
        Assert-OnlyForm; Set-Login; Assert-OnlyForm
        Write-Host "Round ${round}: both fields read back right, not sent"
    }
    Get-Process SimplySignDesktop -ErrorAction SilentlyContinue | Stop-Process -Force
    return
}
try { Set-Login } catch { Write-Screen; throw }
Write-Host 'Sending the login'
$shell.SendKeys('{ENTER}')
[Array]::Clear($key, 0, $key.Length)
$certificate = $null
$deadline = (Get-Date).AddSeconds($TimeoutSeconds)
while ((Get-Date) -lt $deadline -and !($certificate = Get-Certificate)) {
    foreach ($id in (Get-Process SimplySignDesktop -ErrorAction SilentlyContinue).Id) {
        if ([CertumWindow]::Messages($id) -match 'Invalid user name or token') { Write-Screen; throw 'SimplySign refused the login: invalid user name or token. Both fields had read back right before it was sent' }
    }
    Start-Sleep -Seconds 1
}
if (!$certificate) { Write-Screen; throw "No certificate '$Subject' with a key appeared after logging in to SimplySign" }
Write-Host "SimplySign connected: $($certificate.Subject.Split(',')[0]) ($($certificate.Thumbprint)), valid until $($certificate.NotAfter.ToString('yyyy-MM-dd'))"
if ($env:GITHUB_OUTPUT) { "thumbprint=$($certificate.Thumbprint)" >> $env:GITHUB_OUTPUT }
if ($env:GITHUB_ENV) { "CERTUM_THUMBPRINT=$($certificate.Thumbprint)" >> $env:GITHUB_ENV }
