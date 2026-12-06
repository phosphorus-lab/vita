#!/bin/sh
# Install the Vita compiler from its GitHub source archive.
main() (
    set -eu

    ref=${VITA_REF:-master}
    prefix=${VITA_INSTALL_ROOT:-"$HOME/.local"}
    case "$prefix" in
        /*) ;;
        *) echo "VITA_INSTALL_ROOT must be an absolute path." >&2; exit 1 ;;
    esac
    case "$ref" in
        *[!a-zA-Z0-9._/-]*|-*) echo "Invalid Git reference: $ref" >&2; exit 1 ;;
    esac
    if [ "$(uname -s)" != Linux ] || [ "$(uname -m)" != x86_64 ] ||
        ! getconf GNU_LIBC_VERSION >/dev/null 2>&1; then
        echo "Vita currently supports x86-64 GNU/Linux." >&2
        exit 1
    fi
    for tool in curl tar rustc cargo "${CLANG:-clang}" "${AR:-ar}"; do
        if ! command -v "$tool" >/dev/null 2>&1; then
            echo "Install $tool before running the Vita installer." >&2
            exit 1
        fi
    done

    work=$(mktemp -d "${TMPDIR:-/tmp}/vita-install.XXXXXXXX")
    trap 'rm -rf -- "$work"' EXIT
    trap 'exit 1' HUP INT TERM

    printf 'Downloading Vita (%s)\n' "$ref"
    curl --proto '=https' --proto-redir '=https' --fail --silent --show-error --location \
        "https://codeload.github.com/phosphorus-lab/vita/tar.gz/$ref" -o "$work/source.tar.gz"
    tar -xzf "$work/source.tar.gz" -C "$work" --strip-components=1
    (cd "$work" && cargo install --locked --offline --path crates/cli --bin vitac --root "$prefix")
    "$prefix/bin/vitac" --version
    case ":${PATH:-}:" in
        *:"$prefix/bin":*) ;;
        *) printf 'Add %s/bin to PATH to run vitac from any directory.\n' "$prefix" ;;
    esac
)

main "$@"
