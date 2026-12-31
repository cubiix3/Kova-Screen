# Rewrites the symbol list in package.blood from the extern services in src/.
$root = Split-Path $PSScriptRoot
$names = Get-ChildItem "$root/src" -Recurse -Filter *.blood | Get-Content |
    Select-String 'fn .* = "([A-Za-z0-9_]+)";|@c_symbol\("([a-z0-9_]+)"\)|^@c_fn\("([a-z0-9_]+)"\)' |
    ForEach-Object { $_.Matches[0].Groups[1..3].Value | Where-Object { $_ } } | Sort-Object -Unique -CaseSensitive -Culture ''
$list = (@('@indirect') + $names | ForEach-Object { "`"$_`"" }) -join ', '
$file = "$root/package.blood"
$text = [IO.File]::ReadAllText($file) -creplace 'symbols: \[[^\]]*\]', "symbols: [$list]"
[IO.File]::WriteAllText($file, $text)
