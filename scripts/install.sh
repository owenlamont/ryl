#!/bin/sh
# Usage: curl -LsSf https://github.com/owenlamont/ryl/releases/latest/download/install.sh | sh
#
# RYL_INSTALL_DIR       where to put ryl (default: ~/.local/bin)
# RYL_INSTALL_BASE_URL  mirror of https://github.com/owenlamont/ryl/releases/download
set -eu

tag='@RYL_TAG@'

fail() {
    printf 'ryl install: %s\n' "$1" >&2
    exit 1
}

have() {
    command -v "$1" >/dev/null 2>&1
}

download() {
    if have curl; then
        curl --proto-redir '=https' -fsSL -o "$2" "$1"
    elif have wget; then
        wget -q -O "$2" "$1"
    else
        fail 'curl or wget is required'
    fi || fail "could not download $1"
}

sha256() {
    if have sha256sum; then
        sum=$(sha256sum <"$1")
    elif have shasum; then
        sum=$(shasum -a 256 <"$1")
    else
        fail 'sha256sum or shasum is required'
    fi
    printf '%s\n' "${sum%% *}"
}

release_target() {
    os=$(uname -s)
    arch=$(uname -m)
    if [ "$os" = Darwin ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then
        arch=arm64 # Rosetta reports x86_64.
    fi
    case "$os-$arch" in
        Linux-x86_64 | Linux-amd64) echo x86_64-unknown-linux-musl ;;
        Linux-aarch64 | Linux-arm64) echo aarch64-unknown-linux-musl ;;
        Linux-armv7l | Linux-armv8l) echo armv7-unknown-linux-gnueabihf ;;
        Linux-i686) echo i686-unknown-linux-gnu ;;
        Linux-ppc64le) echo powerpc64le-unknown-linux-gnu ;;
        Linux-s390x) echo s390x-unknown-linux-gnu ;;
        Darwin-arm64) echo aarch64-apple-darwin ;;
        *) fail "no release binary for $os $arch; see https://ryl-docs.pages.dev/getting-started/installation/" ;;
    esac
}

expected_sha256() {
    while read -r sum name; do
        if [ "$name" = "$2" ]; then
            printf '%s\n' "$sum"
            return
        fi
    done <"$1"
    fail "SHA256SUMS does not list $2"
}

owns() {
    [ ! -L "$1" ] && [ -f "$receipt" ] &&
        grep -Fqx 'version=1' "$receipt" &&
        grep -Fqx "path=$1" "$receipt" &&
        grep -Fqx "sha256=$2" "$receipt"
}

main() {
    case "$tag" in
        v*) ;;
        *) fail 'run the install.sh attached to a release' ;;
    esac
    base=${RYL_INSTALL_BASE_URL:-https://github.com/owenlamont/ryl/releases/download}
    target=$(release_target)
    archive="ryl-$target.tar.gz"

    bin_dir=${RYL_INSTALL_DIR:-$HOME/.local/bin}
    mkdir -p "$bin_dir"
    bin_dir=$(CDPATH='' cd -- "$bin_dir" && pwd -P)
    bin="$bin_dir/ryl"
    data_dir="${XDG_DATA_HOME:-$HOME/.local/share}/ryl/install"
    receipt="$data_dir/receipt"

    previous=
    if [ -e "$bin" ] || [ -L "$bin" ]; then
        [ ! -f "$bin" ] || previous=$(sha256 "$bin")
        owns "$bin" "$previous" ||
            fail "$bin was not installed by this script; remove it or set RYL_INSTALL_DIR"
    fi

    stage=$(mktemp -d "$bin_dir/.ryl-install.XXXXXX")
    trap 'rm -rf "$stage"' EXIT
    trap 'exit 1' HUP INT TERM

    echo "Downloading ryl $tag ($target)"
    download "$base/$tag/SHA256SUMS" "$stage/SHA256SUMS"
    download "$base/$tag/$archive" "$stage/$archive"
    expected=$(expected_sha256 "$stage/SHA256SUMS" "$archive")
    [ "$(sha256 "$stage/$archive")" = "$expected" ] ||
        fail "checksum mismatch for $archive"

    mkdir "$stage/ryl.d"
    # -o drops the archive's build user when root extracts it.
    tar -xzof "$stage/$archive" -C "$stage/ryl.d"
    mv "$stage/ryl.d/ryl" "$stage/ryl"
    chmod 755 "$stage/ryl"
    [ "$("$stage/ryl" --version)" = "ryl ${tag#v}" ] ||
        fail "the $target binary does not run on this system"

    mkdir -p "$data_dir"
    rm -rf "$data_dir/licenses"
    mv "$stage/ryl.d" "$data_dir/licenses"

    # Listing both digests keeps the receipt valid on either side of the swap.
    {
        printf 'version=1\npath=%s\ntarget=%s\n' "$bin" "$target"
        printf 'sha256=%s\n' "$(sha256 "$stage/ryl")" ${previous:+"$previous"}
    } >"$receipt.new"
    mv "$receipt.new" "$receipt"
    mv "$stage/ryl" "$bin"

    echo "Installed ryl ${tag#v} to $bin"
    case ":$PATH:" in
        *":$bin_dir:"*)
            found=$(command -v ryl)
            [ "$found" = "$bin" ] || echo "Note: $found comes first on your PATH"
            ;;
        *)
            echo "Add it to your PATH in your shell profile:"
            echo "    export PATH=\"$bin_dir:\$PATH\""
            ;;
    esac
}

main
