#!/bin/sh
# Starts fs in the demo tree. A directory argument becomes the working
# directory (so a bind mount can be browsed); anything else is passed through
# as a search pattern.
set -eu

# f:st needs a writable HOME for its config, state and cache. `--user` and
# `-e HOME=...` can point somewhere that does not exist or is owned by another
# uid, so fall back to a throwaway one.
if [ -z "${HOME:-}" ] || [ ! -w "${HOME}" ]; then
    HOME=/tmp/fist-home
    export HOME
    mkdir -p "$HOME"
    chmod 700 "$HOME"
fi

config="$HOME/.config/fist"
if [ ! -d "$config" ] && [ -d /opt/fist/config ]; then
    mkdir -p "$HOME/.config"
    cp -RP /opt/fist/config "$config"
fi

# The pristine tree stays in /opt; every run gets its own copy so writes,
# moves and deletes never affect the image or the next run.
demo="$HOME/demo"
if [ ! -d "$demo" ] && [ -d /opt/fist/demo ]; then
    cp -RP /opt/fist/demo "$demo"
fi

if [ "$#" -eq 0 ]; then
    cd "$demo"
    exec fs
fi

if [ "$#" -eq 1 ] && [ -d "$1" ]; then
    cd "$1"
    exec fs
fi

# Anything else is a pattern or a flag: run it against the demo tree.
cd "$demo"
exec fs "$@"
