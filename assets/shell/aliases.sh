#: sh,bash,zsh,dash,ksh,ash,posix
lessfilter() {
  fs :tool lessfilter "$@"
}
lz() {
  fs :tool liza "$@"
}
ds() {
  fs :tool diskspace "$@"
}
tra() {
  fs :tool trash "$@"
}

l()  { fs :tool lessfilter display  "${@:-.}"; }
la() { fs :tool lessfilter extended "${@:-.}"; }
ll() { fs :tool lessfilter info     "${@:-.}"; }

n() {
  __n__editor=${EDITOR:-nano}

  if ! command -v "${__n__editor%% *}" >/dev/null 2>&1; then
    __n__editor=nano
  fi

  if [ "$#" -gt 0 ] && [ -e "$1" ]; then
    fs :tool lessfilter edit "$@"
  else
    $__n__editor "$@"
    [ -s "$1" ] && fs :tool bump "$1"
  fi
}

o()  { FS_VERBOSITY=5 fs :o "${@:-.}"; }

#:

