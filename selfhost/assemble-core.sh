#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
printf '%s\n' '#stdlib::{io, file, process};'
for source in core/common.vita core/parser.vita core/checker.vita src/stage_runtime.vita core/emitter.vita core/main.vita; do
    cat "$root/$source"
    printf '\n'
done
