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

    verify_checksum() {
        expected=$(cut -d ' ' -f 1 < "$1.sha256")
        actual=$(sha256sum < "$1")
        if [ "$expected" != "${actual%% *}" ]; then
            echo "Vita release checksum mismatch: ${1##*/}." >&2
            exit 1
        fi
    }
    # Missing optional assets are permitted for older releases. A transfer
    # failure other than a confirmed 404 must still fail the installation.
    fetch_optional() {
        if http=$(curl --proto '=https' --proto-redir '=https' --fail --silent --show-error --location \
            --write-out '%{http_code}' "$1" -o "$2" 2>"$work/optional-error"); then
            return 0
        else
            status=$?
            if [ "$status" -eq 22 ] && [ "$http" = 404 ]; then
                return 44
            fi
            cat "$work/optional-error" >&2
            if [ "$status" -eq 23 ]; then
                printf 'Could not write %s. Check available space, quota, and write permissions.\n' "$2" >&2
            fi
            return 1
        fi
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
        verify_checksum "$work/$asset"
        binary="$work/$asset"

        companion=vitafmt-x86_64-unknown-linux-gnu
        formatter=
        binary_status=0
        checksum_status=0
        fetch_optional "$url/$companion" "$work/$companion" || binary_status=$?
        fetch_optional "$url/$companion.sha256" "$work/$companion.sha256" || checksum_status=$?
        if [ "$binary_status" -eq 0 ] && [ "$checksum_status" -eq 0 ]; then
            verify_checksum "$work/$companion"
            formatter="$work/$companion"
        elif [ "$binary_status" -ne 44 ] || [ "$checksum_status" -ne 44 ]; then
            echo "Vita formatter release assets are incomplete or could not be downloaded." >&2
            exit 1
        fi
    else
        require tar rustc cargo "${CLANG:-clang}" "${AR:-ar}"
        printf 'Downloading Vita (%s)\n' "$ref"
        fetch "https://codeload.github.com/phosphorus-lab/vita/tar.gz/$ref" "$work/source.tar.gz"
        tar -xzf "$work/source.tar.gz" -C "$work" --strip-components=1
        mkdir "$work/tmp"
        (cd "$work" && TMPDIR="$work/tmp" cargo build --locked --offline --release --bin vitac --target-dir target)
        binary="$work/target/release/vitac"
        formatter=
        if [ -f "$work/selfhost/src/main.vita" ]; then
            formatter="$work/target/release/vitafmt"
            (cd "$work" && TMPDIR="$work/tmp" "$binary" -O2 selfhost/src/main.vita -o "$formatter")
        fi
    fi
    chmod 755 "$binary"
    "$binary" --version
    if [ -n "$formatter" ]; then
        chmod 755 "$formatter"
        "$formatter" --version
    fi
    mv -fT -- "$binary" "$prefix/bin/vitac"
    printf 'Installed %s/bin/vitac\n' "$prefix"
    if [ -n "$formatter" ]; then
        mv -fT -- "$formatter" "$prefix/bin/vitafmt"
        printf 'Installed %s/bin/vitafmt\n' "$prefix"
    fi
    case ":${PATH:-}:" in
        *:"$prefix/bin":*) ;;
        *) printf 'Add %s/bin to PATH to run Vita tools from any directory.\n' "$prefix" ;;
    esac
)

main "$@"
