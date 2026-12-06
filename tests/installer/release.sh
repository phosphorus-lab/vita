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
# Serve the packaged bytes through the exact release URLs used by install.sh.
cat > "$scratch/mocks/curl" <<'MOCK'
#!/bin/sh
set -eu
while [ "$#" -gt 3 ]; do shift; done
case "$1" in
    "https://github.com/phosphorus-lab/vita/releases/latest/download/"* | \
    "https://github.com/phosphorus-lab/vita/releases/download/v1.2.3/"* | \
    "https://github.com/phosphorus-lab/vita/releases/download/v1.2.3-beta.1/"* | \
    "https://github.com/phosphorus-lab/vita/releases/download/nightly-20261207-1234abcd/"*) ;;
    *) exit 1 ;;
esac
test "$2" = -o
cp "$ASSETS/${1##*/}" "$3"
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

printf 'damaged' >> "$ASSETS/$name"
if VITA_RELEASE=latest sh "$source_root/install.sh"; then
    echo "Installer accepted damaged release asset" >&2
    exit 1
fi
cmp "$installed" "$asset"
