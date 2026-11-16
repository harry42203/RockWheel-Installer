# The RockWheel app: the playlist folders in iTunes, for playlist_folders.txt
# on the iPod. install.ps1's Get-Id and Read-Folders, for PowerShell 5.1, with
# exit codes instead of Die (10: iTunes can't be reached; 11: reading failed),
# the COM object released before the exit, and the text printed as hex digits
# of its UTF-8 bytes. It only reads. The app runs it from its own folder
# in Program Files: powershell.exe -NoProfile -NonInteractive
# -ExecutionPolicy Bypass -File read-folders.ps1
$ErrorActionPreference = 'Stop'
function Get-Id($ITunes, $Object) {
    try {
        return '{0:X8}{1:X8}' -f $ITunes.ITObjectPersistentIDHigh($Object), $ITunes.ITObjectPersistentIDLow($Object)
    } catch {
        $high = 0
        $low = 0
        $ITunes.GetITObjectPersistentIDs($Object, [ref]$high, [ref]$low)
        return '{0:X8}{1:X8}' -f $high, $low
    }
}
try {
    $it = New-Object -ComObject iTunes.Application
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 10
}
$code = 0
$lines = New-Object System.Collections.Generic.List[string]
try {
    foreach ($p in $it.LibrarySource.Playlists) {
        if ($p.Kind -ne 2) { continue }            # a user playlist
        $parent = $null
        try { $parent = $p.Parent } catch { $parent = $null }
        $parentId = '-'
        if ($parent) { $parentId = Get-Id $it $parent }
        if ($p.SpecialKind -eq 4) {                # a folder
            $name = ($p.Name -replace '[\r\n]', ' ')
            $lines.Add("folder $(Get-Id $it $p) $parentId $name")
        } elseif ($parent) {
            $lines.Add("playlist $(Get-Id $it $p) $parentId")
        }
    }
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    $code = 11
} finally {
    # let go of iTunes, or it warns at quitting that a script still uses it
    try { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($it) } catch { }
}
if ($code -ne 0) { exit $code }
$bytes = [Text.Encoding]::UTF8.GetBytes(($lines -join "`n") + "`n")
[Console]::Out.Write([BitConverter]::ToString($bytes).Replace('-', ''))
exit 0
