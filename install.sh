#!/bin/sh
# Install the Vita compiler from GitHub.
main() (
    set -eu

    ref=${VITA_REF:-master}
    release=${VITA_RELEASE:-}
    prefix=${VITA_INSTALL_ROOT:-"$HOME/.local"}
    case "$prefix" in
        /*) ;;
        *) echo "VITA_INSTALL_ROOT must be an absolute path." >&2; exit 1 ;;
    esac
    case "$ref" in
        *[!a-zA-Z0-9._/-]*|-*) echo "Invalid Git reference: $ref" >&2; exit 1 ;;
    esac
    if [ -n "$release" ] && [ -n "${VITA_REF:-}" ]; then
        echo "Choose either VITA_RELEASE or VITA_REF." >&2
        exit 1
    fi
    if [ "$(uname -s)" != Linux ] || [ "$(uname -m)" != x86_64 ] ||
        ! getconf GNU_LIBC_VERSION >/dev/null 2>&1; then
        echo "Vita currently supports x86-64 GNU/Linux." >&2
        exit 1
    fi
    require() {
        for tool do
            if ! command -v "$tool" >/dev/null 2>&1; then
                echo "Install $tool before running the Vita installer." >&2
                exit 1
            fi
        done
    }
    fetch() {
        curl --proto '=https' --proto-redir '=https' --fail --silent --show-error --location "$1" -o "$2" || {
            status=$?
            if [ "$status" -eq 23 ]; then
                printf 'Could not write %s. Check available space, quota, and write permissions.\n' "$2" >&2
            fi
            return "$status"
        }
    }

    require curl
    mkdir -p "$prefix/bin"
    work=$(mktemp -d "$prefix/bin/.vita-install.XXXXXXXX")
    trap 'rm -rf -- "$work"' EXIT
    trap 'exit 1' HUP INT TERM

    if [ -n "$release" ]; then
        require sha256sum
        releases=https://github.com/phosphorus-lab/vita/releases
        case "$release" in
            latest) url="$releases/latest/download" ;;
            *[!a-zA-Z0-9._-]*) echo "Invalid release tag: $release" >&2; exit 1 ;;
            v*|nightly-*) url="$releases/download/$release" ;;
            *) echo "Invalid release tag: $release" >&2; exit 1 ;;
        esac
        asset=vitac-x86_64-unknown-linux-gnu
        printf 'Downloading Vita release (%s)\n' "$release"
        fetch "$url/$asset" "$work/$asset"
        fetch "$url/$asset.sha256" "$work/$asset.sha256"
        expected=$(cut -d ' ' -f 1 < "$work/$asset.sha256")
        actual=$(sha256sum < "$work/$asset")
        if [ "$expected" != "${actual%% *}" ]; then
            echo "Vita release checksum mismatch." >&2
            exit 1
        fi
        binary="$work/$asset"
    else
        require tar rustc cargo "${CLANG:-clang}" "${AR:-ar}"
        printf 'Downloading Vita (%s)\n' "$ref"
        fetch "https://codeload.github.com/phosphorus-lab/vita/tar.gz/$ref" "$work/source.tar.gz"
        tar -xzf "$work/source.tar.gz" -C "$work" --strip-components=1
        mkdir "$work/tmp"
        (cd "$work" && TMPDIR="$work/tmp" cargo build --locked --offline --release --bin vitac --target-dir target)
        binary="$work/target/release/vitac"
    fi
    chmod 755 "$binary"
    "$binary" --version
    mv -fT -- "$binary" "$prefix/bin/vitac"
    printf 'Installed %s/bin/vitac\n' "$prefix"
    case ":${PATH:-}:" in
        *:"$prefix/bin":*) ;;
        *) printf 'Add %s/bin to PATH to run vitac from any directory.\n' "$prefix" ;;
    esac
)

main "$@"
