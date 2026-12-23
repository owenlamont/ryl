# Usage: irm https://github.com/owenlamont/ryl/releases/latest/download/install.ps1 | iex
#
# RYL_INSTALL_DIR       where to put ryl.exe (default: ~\.local\bin)
# RYL_INSTALL_BASE_URL  mirror of https://github.com/owenlamont/ryl/releases/download

function Install-Ryl {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol =
        [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    function Get-Sha256($Path) {
        (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    }

    $tag = '@RYL_TAG@'
    if (-not $tag.StartsWith('v')) { throw 'ryl install: run the install.ps1 attached to a release' }
    $base = $env:RYL_INSTALL_BASE_URL
    if (-not $base) { $base = 'https://github.com/owenlamont/ryl/releases/download' }

    # An emulated shell reports its own architecture; the registry has the machine's.
    $arch = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment').PROCESSOR_ARCHITECTURE
    switch ($arch) {
        'AMD64' { $target = 'x86_64-pc-windows-msvc'; $redist = 'x64' }
        'ARM64' { $target = 'aarch64-pc-windows-msvc'; $redist = 'arm64' }
        default { throw "ryl install: no release binary for Windows $arch" }
    }
    if (-not (Test-Path "$env:SystemRoot\System32\vcruntime140.dll")) {
        throw "ryl install: ryl needs the Visual C++ runtime; run: winget install Microsoft.VCRedist.2015+.$redist"
    }
    $archive = "ryl-$target.zip"

    $binDir = $env:RYL_INSTALL_DIR
    if (-not $binDir) { $binDir = "$env:USERPROFILE\.local\bin" }
    $binDir = (New-Item -ItemType Directory -Force $binDir).FullName.TrimEnd('\')
    $bin = "$binDir\ryl.exe"
    $dataDir = "$env:LOCALAPPDATA\ryl\install"
    $receipt = "$dataDir\receipt"

    $previous = $null
    if (Test-Path -LiteralPath $bin) {
        $previous = Get-Sha256 $bin
        $lines = @()
        if (Test-Path -LiteralPath $receipt) { $lines = [IO.File]::ReadAllLines($receipt) }
        $isLink = (Get-Item -LiteralPath $bin).LinkType -eq 'SymbolicLink'
        if ($isLink -or $lines -notcontains 'version=1' -or $lines -notcontains "path=$bin" -or
            $lines -notcontains "sha256=$previous") {
            throw "ryl install: $bin was not installed by this script; remove it or set RYL_INSTALL_DIR"
        }
    }

    # A replaced binary stays locked until its last process exits, so clear it next time.
    Get-ChildItem -LiteralPath $binDir -Filter '.ryl-old-*' -Force |
        Remove-Item -Force -ErrorAction SilentlyContinue

    $id = [Guid]::NewGuid()
    $stage = "$binDir\.ryl-install-$id"
    New-Item -ItemType Directory $stage | Out-Null
    try {
        Write-Host "Downloading ryl $tag ($target)"
        Invoke-WebRequest -UseBasicParsing "$base/$tag/SHA256SUMS" -OutFile "$stage\SHA256SUMS"
        Invoke-WebRequest -UseBasicParsing "$base/$tag/$archive" -OutFile "$stage\$archive"
        $expected = [IO.File]::ReadAllLines("$stage\SHA256SUMS") |
            Where-Object { $_.EndsWith("  $archive") } | ForEach-Object { $_.Split(' ')[0] }
        if (-not $expected) { throw "ryl install: SHA256SUMS does not list $archive" }
        if ((Get-Sha256 "$stage\$archive") -ne $expected) {
            throw "ryl install: checksum mismatch for $archive"
        }

        Expand-Archive -LiteralPath "$stage\$archive" -DestinationPath "$stage\ryl.d"
        $staged = "$stage\ryl.exe"
        Move-Item -LiteralPath "$stage\ryl.d\ryl.exe" $staged
        if ((& $staged --version) -ne "ryl $($tag.Substring(1))") {
            throw "ryl install: the $target binary does not run on this system"
        }

        New-Item -ItemType Directory -Force $dataDir | Out-Null
        if (Test-Path -LiteralPath "$dataDir\licenses") {
            Remove-Item -LiteralPath "$dataDir\licenses" -Recurse -Force
        }
        Copy-Item -LiteralPath "$stage\ryl.d" "$dataDir\licenses" -Recurse

        # Listing both digests keeps the receipt valid on either side of the swap.
        $lines = @('version=1', "path=$bin", "target=$target", "sha256=$(Get-Sha256 $staged)")
        if ($previous) { $lines += "sha256=$previous" }
        [IO.File]::WriteAllText("$receipt.new", ($lines -join "`n") + "`n")
        Move-Item -LiteralPath "$receipt.new" $receipt -Force

        if ($previous) {
            $old = "$binDir\.ryl-old-$id"
            try {
                [IO.File]::Replace($staged, $bin, $old)
            } catch {
                if (-not (Test-Path -LiteralPath $bin)) { Move-Item -LiteralPath $old $bin }
                throw
            }
            Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue
        } else {
            Move-Item -LiteralPath $staged $bin
        }
    } finally {
        Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
    }

    Write-Host "Installed ryl $($tag.Substring(1)) to $bin"
    if (($env:Path -split ';').TrimEnd('\') -notcontains $binDir) {
        Write-Host "Add $binDir to your user Path in System Settings. For this session, run:"
        Write-Host "`n    `$env:Path = `"$binDir;`$env:Path`""
    } else {
        $found = (Get-Command ryl).Source
        if ($found -ne $bin) { Write-Host "Note: $found comes first on your Path" }
    }
}

Install-Ryl
