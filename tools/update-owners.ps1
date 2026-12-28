# Writes crates/forgescope-monitor/src/owners.txt: which addresses belong to which company.
#
# It asks RIPE NCC which addresses the networks below announce. Only this script uses the
# internet, ForgeScope itself does not. Run it from time to time, and look at the difference:
#
#     powershell -ExecutionPolicy Bypass -File tools\update-owners.ps1

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = 'Tls12'

# The name, a part of what RIPE calls the holder, and the numbers of the networks.
$owners = @(
    @('Akamai', 'Akamai', @(20940, 16625, 12222, 63949)),
    @('Alibaba', 'Alibaba', @(45102)),
    @('Amazon', 'Amazon', @(16509, 14618)),
    @('Anthropic', 'Anthropic', @(399358)),
    @('Apple', 'Apple', @(714, 6185)),
    @('Blizzard', 'Blizzard', @(57976)),
    @('ByteDance', 'Bytedance', @(396986)),
    @('CDN77', 'CDN77', @(60068)),
    @('Cloudflare', 'Cloudflare', @(13335)),
    @('DigitalOcean', 'DigitalOcean', @(14061)),
    @('Dropbox', 'Dropbox', @(19679)),
    @('Fastly', 'Fastly', @(54113)),
    @('GitHub', 'GitHub', @(36459)),
    @('Google', 'Google', @(15169, 396982, 36040)),
    @('Hetzner', 'Hetzner', @(24940)),
    @('Meta', 'Meta Platforms', @(32934)),
    @('Microsoft', 'Microsoft', @(8075, 8068)),
    @('Netflix', 'Netflix', @(2906)),
    @('Oracle', 'Oracle', @(31898)),
    @('OVH', 'OVH', @(16276)),
    @('Riot Games', 'Riot Games', @(6507)),
    @('Roblox', 'Roblox', @(22697)),
    @('Telegram', 'Telegram', @(62041, 59930, 62014, 44907, 211157)),
    @('Tencent', 'Tencent', @(132203)),
    @('TikTok', 'TikTok', @(138699)),
    @('Valve', 'Valve', @(32590)),
    @('X', 'Twitter', @(13414)),
    @('Zoom', 'Zoom', @(30103))
)

# The answers for each network, three at a time to be gentle.
function Get-Networks($numbers) {
    $pool = [RunspaceFactory]::CreateRunspacePool(1, 3)
    $pool.Open()
    $requests = foreach ($number in $numbers) {
        $shell = [PowerShell]::Create()
        $shell.RunspacePool = $pool
        [void]$shell.AddScript({
            param($number)
            $ErrorActionPreference = 'Stop'
            $ProgressPreference = 'SilentlyContinue'
            function Get-Ripe($what) {
                $url = "https://stat.ripe.net/data/$what/data.json?resource=AS$number"
                for ($try = 1; ; $try++) {
                    try { return (Invoke-RestMethod $url -TimeoutSec 60).data }
                    catch { if ($try -eq 4) { throw } }
                    Start-Sleep -Seconds (3 * $try)
                }
            }
            @{
                holder = (Get-Ripe 'as-overview').holder
                ranges = (Get-Ripe 'announced-prefixes').prefixes.prefix
            }
        }).AddArgument($number)
        @{ number = $number; shell = $shell; handle = $shell.BeginInvoke() }
    }
    $networks = @{}
    foreach ($request in $requests) {
        $networks[$request.number] = $request.shell.EndInvoke($request.handle)[0]
        $request.shell.Dispose()
    }
    $pool.Close()
    $networks
}

# An address range as text of '4' or '6' and its fixed bits, so that a range begins with
# the text of each range that contains it.
function ConvertTo-Bits($range) {
    $address, $length = $range.Split('/')
    $bytes = [Net.IPAddress]::Parse($address).GetAddressBytes()
    $bits = -join ($bytes | ForEach-Object { $byteBits[$_] })
    $(if ($bytes.Count -eq 4) { '4' } else { '6' }) + $bits.Substring(0, [int]$length)
}

function ConvertFrom-Bits($bits) {
    $size = if ($bits[0] -eq '4') { 32 } else { 128 }
    $length = $bits.Length - 1
    $all = $bits.Substring(1).PadRight($size, '0')
    $bytes = for ($i = 0; $i -lt $size; $i += 8) { [Convert]::ToByte($all.Substring($i, 8), 2) }
    "$([Net.IPAddress]::new([byte[]]$bytes))/$length"
}

# Removes ranges that say the same as the next larger one.
function Remove-Repeated($ranges) {
    $keys = [string[]]$ranges.Keys
    [Array]::Sort($keys, [StringComparer]::Ordinal)
    $outer = New-Object Collections.Generic.Stack[string]
    foreach ($key in $keys) {
        while ($outer.Count -and -not $key.StartsWith($outer.Peek(), [StringComparison]::Ordinal)) {
            [void]$outer.Pop()
        }
        if ($outer.Count -and $ranges[$outer.Peek()] -ceq $ranges[$key]) {
            [void]$ranges.Remove($key)
        } else {
            $outer.Push($key)
        }
    }
}

$byteBits = 0..255 | ForEach-Object { [Convert]::ToString($_, 2).PadLeft(8, '0') }
$ranges = New-Object 'Collections.Generic.Dictionary[string,string]'
$networks = Get-Networks ($owners | ForEach-Object { $_[2] })
foreach ($owner in $owners) {
    $name, $holder, $numbers = $owner
    foreach ($number in $numbers) {
        $found = $networks[$number].holder
        if ($found -notlike "*$holder*") { throw "AS$number belongs to '$found', not to $name" }
        $announced = @($networks[$number].ranges | Where-Object { $_ })
        if (-not $announced) { throw "AS$number announces nothing" }
        foreach ($range in $announced) {
            $bits = ConvertTo-Bits $range
            # Nobody owns this much. It would be a mistake in the data.
            if ($bits.Length -le 8) { throw "AS$number announces $range" }
            if (-not $ranges.ContainsKey($bits)) { $ranges[$bits] = $name }
        }
    }
}

Remove-Repeated $ranges
# Two halves with the same owner become one range.
for ($length = 129; $length -gt 9; $length--) {
    foreach ($key in @($ranges.Keys | Where-Object { $_.Length -eq $length -and $_.EndsWith('0') })) {
        $whole = $key.Substring(0, $length - 1)
        $other = $whole + '1'
        if ($ranges.ContainsKey($other) -and $ranges[$other] -ceq $ranges[$key] -and
            -not $ranges.ContainsKey($whole)) {
            $ranges[$whole] = $ranges[$key]
            [void]$ranges.Remove($key)
            [void]$ranges.Remove($other)
        }
    }
}
Remove-Repeated $ranges

$lines = New-Object Collections.Generic.List[string]
$lines.Add('# Written by tools/update-owners.ps1. Do not edit.')
$lines.Add("# Networks as announced on $((Get-Date).ToUniversalTime().ToString('yyyy-MM-dd')), from RIPE NCC (stat.ripe.net).")
foreach ($owner in $owners) {
    $lines.Add($owner[0])
    $keys = [string[]]@($ranges.Keys | Where-Object { $ranges[$_] -ceq $owner[0] })
    [Array]::Sort($keys, [StringComparer]::Ordinal)
    foreach ($key in $keys) { $lines.Add((ConvertFrom-Bits $key)) }
}
$file = Join-Path $PSScriptRoot '..\crates\forgescope-monitor\src\owners.txt'
[IO.File]::WriteAllText([IO.Path]::GetFullPath($file), ($lines -join "`n") + "`n")
Write-Host "$($ranges.Count) ranges"
