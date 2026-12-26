#!/bin/sh
# Exercise the source installer with a local archive and an already-built
# compiler fixture. The installer itself compiles the Vita formatter.
set -eu
compiler=$(realpath "$1")
source_root=$(CDPATH='' cd -- "$(dirname "$0")/../.." && pwd)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/mocks" "$scratch/new" "$scratch/old"
cp -R "$source_root/selfhost" "$scratch/new/"
tar -czf "$scratch/new.tar.gz" -C "$scratch" new
tar -czf "$scratch/old.tar.gz" -C "$scratch" old
cat > "$scratch/mocks/curl" <<'MOCK'
#!/bin/sh
set -eu
while [ "$#" -gt 3 ]; do shift; done
case "$1" in
    "https://codeload.github.com/phosphorus-lab/vita/tar.gz/"*) ;;
    *) exit 1 ;;
esac
test "$2" = -o
cp "$ASSETS/${1##*/}.tar.gz" "$3"
MOCK
cat > "$scratch/mocks/cargo" <<'MOCK'
#!/bin/sh
set -eu
test "$*" = 'build --locked --offline --release --bin vitac --target-dir target'
test -d "$TMPDIR"
mkdir -p target/release
cp "$COMPILER" target/release/vitac
MOCK
chmod +x "$scratch/mocks/curl" "$scratch/mocks/cargo"
export ASSETS="$scratch" COMPILER="$compiler" PATH="$scratch/mocks:$PATH"
unset VITA_RELEASE VITA_STDLIB
prefix="$scratch/prefix with spaces"
VITA_REF=new VITA_INSTALL_ROOT="$prefix" sh "$source_root/install.sh"
cmp "$prefix/bin/vitac" "$compiler"
"$prefix/bin/vitafmt" --version
printf '%s\n' 'fn main(){print(42);}' > "$scratch/smoke.vita"
"$prefix/bin/vitafmt" --write "$scratch/smoke.vita"
"$prefix/bin/vitafmt" --check "$scratch/smoke.vita"
VITA_REF=old VITA_INSTALL_ROOT="$scratch/legacy" sh "$source_root/install.sh"
cmp "$scratch/legacy/bin/vitac" "$compiler"
test ! -e "$scratch/legacy/bin/vitafmt"
