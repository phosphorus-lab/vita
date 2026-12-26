#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
printf '%s\n' '#stdlib::{io, file, process};'
for source in core/common.vita core/parser.vita core/checker.vita core/module_loader.vita core/methods.vita core/generics.vita src/stage_runtime.vita core/cell_runtime.vita core/aggregate_runtime.vita core/emitter.vita core/main.vita; do
    cat "$root/$source"
    printf '\n'
done
