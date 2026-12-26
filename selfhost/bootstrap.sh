#!/bin/sh
# Bootstrap the scalar compiler core, then reproduce it from its own source.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
output=${1:-"$root/../target/selfhost"}
if [ "$#" -gt 1 ]; then
    printf 'Usage: %s [output-directory]\n' "$0" >&2
    exit 2
fi
compiler=${VITAC:-vitac}
previous=${VITA_BOOTSTRAP_CORE:-}
clang=${CLANG:-clang}
opt=${OPT:-opt}
mkdir -p "$output"
output=$(CDPATH= cd -- "$output" && pwd)
work=$(mktemp -d "$output/.bootstrap.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
trap 'exit 1' HUP INT TERM

"$root/assemble-core.sh" > "$work/core.vita"
if [ -n "$previous" ]; then
    # An already reproduced Vita core can seed the next compiler generation.
    previous=$(command -v "$previous")
    PATH= "$previous" emit-llvm "$work/core.vita" > "$work/seed.ll"
    "$opt" -passes=verify -disable-output "$work/seed.ll"
    "$clang" -O2 -pthread --target=x86_64-unknown-linux-gnu -x ir - -o "$work/vitac-stage2" < "$work/seed.ll"
else
    "$compiler" -O2 "$root/src/compiler_main.vita" -o "$work/vitac-stage1"
    "$work/vitac-stage1" -O2 "$work/core.vita" -o "$work/vitac-stage2"
fi
PATH= "$work/vitac-stage2" emit-llvm "$work/core.vita" > "$work/stage2.ll"
"$opt" -passes=verify -disable-output "$work/stage2.ll"
"$clang" -O2 -pthread --target=x86_64-unknown-linux-gnu -x ir - -o "$work/vitac-stage3" < "$work/stage2.ll"
PATH= "$work/vitac-stage3" emit-llvm "$work/core.vita" > "$work/stage3.ll"
"$opt" -passes=verify -disable-output "$work/stage3.ll"
cmp "$work/stage2.ll" "$work/stage3.ll"
"$clang" -O2 -pthread --target=x86_64-unknown-linux-gnu -x ir - -o "$work/vitac-stage4" < "$work/stage3.ll"
cmp "$work/vitac-stage3" "$work/vitac-stage4"

# Only publish the results after the reproduced compiler is verified.
if [ -z "$previous" ]; then
    mv -f "$work/vitac-stage1" "$output/vitac-stage1"
fi
for file in core.vita vitac-stage2 vitac-stage3 vitac-stage4 stage2.ll stage3.ll; do
    mv -f "$work/$file" "$output/$file"
done
printf 'Self-hosted compiler fixed point verified in %s\n' "$output"
