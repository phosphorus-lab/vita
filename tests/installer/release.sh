#!/bin/sh
# Run with a packaged binary and its adjacent .sha256 file.
set -eu
asset=$(realpath "$1")
source_root=$(CDPATH='' cd -- "$(dirname "$0")/../.." && pwd)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/mocks" "$scratch/assets"
name=vitac-x86_64-unknown-linux-gnu
cp "$asset" "$scratch/assets/$name"
cp "$asset.sha256" "$scratch/assets/$name.sha256"
formatter=
companion=vitafmt-x86_64-unknown-linux-gnu
if [ "$#" -gt 1 ]; then
    formatter=$(realpath "$2")
    cp "$formatter" "$scratch/assets/$companion"
    cp "$formatter.sha256" "$scratch/assets/$companion.sha256"
fi
# Serve the packaged bytes through the exact release URLs used by install.sh.
cat > "$scratch/mocks/curl" <<'MOCK'
#!/bin/sh
set -eu
write_status=false
while [ "$#" -gt 3 ]; do
    if [ "$1" = --write-out ]; then
        write_status=true
        shift
    fi
    shift
done
case "$1" in
    "https://github.com/phosphorus-lab/vita/releases/latest/download/"* | \
    "https://github.com/phosphorus-lab/vita/releases/download/v1.2.3/"* | \
    "https://github.com/phosphorus-lab/vita/releases/download/v1.2.3-beta.1/"* | \
    "https://github.com/phosphorus-lab/vita/releases/download/nightly-20261207-1234abcd/"*) ;;
    *) exit 1 ;;
esac
test "$2" = -o
if [ "${CURL_FAIL_ASSET:-}" = "${1##*/}" ]; then
    $write_status && printf '503'
    exit 22
fi
if [ ! -f "$ASSETS/${1##*/}" ]; then
    $write_status && printf '404'
    exit 22
fi
cp "$ASSETS/${1##*/}" "$3"
if "$write_status"; then printf '200'; fi
MOCK
chmod +x "$scratch/mocks/curl"
export ASSETS="$scratch/assets" PATH="$scratch/mocks:$PATH" VITA_INSTALL_ROOT="$scratch/prefix with spaces"
unset VITA_REF VITA_STDLIB
# Installation must also work when the system temporary directory cannot accept files.
for release in latest v1.2.3 v1.2.3-beta.1 nightly-20261207-1234abcd; do
    TMPDIR="$scratch/unavailable" VITA_RELEASE=$release sh "$source_root/install.sh"
done
installed="$VITA_INSTALL_ROOT/bin/vitac"
cmp "$installed" "$asset"
cd "$scratch"
printf '%s\n' '#stdlib::string;' 'fn main() { print(string::before("installed:Vita", ":")); }' > smoke.vita
"$installed" -O2 smoke.vita -o smoke
test "$(./smoke)" = installed

if [ -n "$formatter" ]; then
    installed_formatter="$VITA_INSTALL_ROOT/bin/vitafmt"
    cmp "$installed_formatter" "$formatter"
    "$installed_formatter" --write smoke.vita
    "$installed_formatter" --check smoke.vita
    "$installed" -O2 smoke.vita -o smoke
    test "$(./smoke)" = installed

    printf 'damaged' >> "$ASSETS/$companion"
    if VITA_RELEASE=latest sh "$source_root/install.sh"; then
        echo "Installer accepted damaged formatter" >&2
        exit 1
    fi
    cmp "$installed" "$asset"
    cmp "$installed_formatter" "$formatter"
    cp "$formatter" "$ASSETS/$companion"

    # Each absent half of the pair is an incomplete release, not a legacy release.
    for missing in "$companion" "$companion.sha256"; do
        mv "$ASSETS/$missing" "$scratch/$missing"
        if VITA_RELEASE=latest sh "$source_root/install.sh"; then
            echo "Installer accepted incomplete formatter pair" >&2
            exit 1
        fi
        cmp "$installed" "$asset"
        cmp "$installed_formatter" "$formatter"
        mv "$scratch/$missing" "$ASSETS/$missing"
    done
    if CURL_FAIL_ASSET="$companion" VITA_RELEASE=latest sh "$source_root/install.sh"; then
        echo "Installer treated a formatter download error as a legacy release" >&2
        exit 1
    fi
    # Installing an older release in a new directory works without the formatter.
    rm "$ASSETS/$companion" "$ASSETS/$companion.sha256"
    VITA_INSTALL_ROOT="$scratch/legacy" VITA_RELEASE=latest sh "$source_root/install.sh"
    cmp "$scratch/legacy/bin/vitac" "$asset"
    test ! -e "$scratch/legacy/bin/vitafmt"
fi

printf 'damaged' >> "$ASSETS/$name"
if VITA_RELEASE=latest sh "$source_root/install.sh"; then
    echo "Installer accepted damaged release asset" >&2
    exit 1
fi
cmp "$installed" "$asset"
