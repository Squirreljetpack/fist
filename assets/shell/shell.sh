#: sh,bash,zsh,dash,ksh,ash,posix
$${Z_NAME}() {
  if [ "$#" -eq 1 ] && [ -d "$1" ]; then
    case "$1" in
      "." | "./") ;;
      *)
        cd "$1"
        return
      ;;
    esac
  fi

  __fist_target=
  if [ "$#" -eq 2 ] && [ -d "$1" ]; then
    case "$2" in
      "." | "./")
        __fist_target="$1"
        shift
      ;;
    esac
  fi

  unset __fist_last
  __fist_last=
  for __fist_arg do
    __fist_last="$__fist_arg"
  done

  __fist_results="$(
    if [ -n "$__fist_target" ]; then
      cd "$__fist_target" || exit 1
    fi
    case "$__fist_last" in
      ".") $${BINARY_PATH} :: $${Z_DOT_ARGS} --cd -- "$@" ;;
      "./") $${BINARY_PATH} :: $${Z_SLASH_ARGS} --cd -- "$@" ;;
      *)
        $${BINARY_PATH} :dir $${Z_DIR_ARGS} --cd --initial-input="$FS_INITIAL_INPUT" -- "$@"
        ;;
    esac
  )" || return

  [ -n "$__fist_results" ] || return 0

  if [ -d "$__fist_results" ]; then
    cd "$__fist_results" || return
  else
    echo "$__fist_results" && __fist_line="$(dirname "$__fist_results")" && [ -d "$__fist_line" ] && cd "$__fist_line" || return
  fi
}

$${NAV_NAME}() {
  # a miss exits 22 when `[history] refind` is not "Search": re-run `z` with
  # the arguments as the picker's input so the Folders pane still opens
  FS_VERBOSITY=1 $${Z_NAME} "$@" ./
  if [ $? -eq 22 ]; then
    FS_INITIAL_INPUT="$*" $${Z_NAME}
  fi
}

$${OPEN_NAME}() {
  # rotate the last word to the front so it can be inspected
  __fist_i=0
  while [ $((__fist_i+=1)) -lt $# ]; do
    set -- "$@" "$1"
    shift
  done

  case "${1-}" in
    # a trailing `.` word switches to the dirs table
    ".")
      shift
      $${BINARY_PATH} :dir $${OPEN_ARGS} --cd --opener="$${OPEN_CMD}" -- "$@"
    ;;
    *)
      # one more step restores the original order for the query
      set -- "$@" "$1"
      shift
      $${BINARY_PATH} :file $${OPEN_ARGS} --cd --opener="$${OPEN_CMD}" --query="$*"
    ;;
  esac
}
#:

#: zsh
__fist_jump_hook() {
  if ! (( ZSH_SUBSHELL > 0 )); then
    $${BINARY_PATH} :tool bump "$PWD"
  fi
}

if [[ ${precmd_functions[(Ie)__fist_jump_hook]:-} -eq 0 ]] && [[ ${chpwd_functions[(Ie)__fist_jump_hook]:-} -eq 0 ]]; then
    chpwd_functions+=(__fist_jump_hook)
fi

__fist_dir_widget() {
  emulate -L zsh
  local __fist_line __fist_dir

  $${BINARY_PATH} :: $${DIRW_ARGS} --cd -- . | {
    read -r __fist_line
    [ -n "$__fist_line" ] || { zle push-line && zle accept-line; return 1; }
    if [ -d "$__fist_line" ]; then
      cd "$__fist_line"
    elif [ -f "$__fist_line" ]; then
      read -r LBUFFER <<< "$LBUFFER"
      __fist_dir="$(dirname -- "$__fist_line")" && [ -d "$__fist_dir" ] && cd "$__fist_dir" &&
      LBUFFER="${LBUFFER% } '${__fist_line:t}' " ||
      { zle push-line && zle accept-line; return 1; }
    fi
    { zle push-line && zle accept-line; }
  }
}

__fist_file_widget() {
  emulate -L zsh
  setopt localoptions pipefail
  local __fist_results __fist_item

  __fist_results="$($${BINARY_PATH} --opener="$${FILEW_CMD}" '--output-sep=\0' :: $${FILEW_ARGS})" || { zle push-line && zle accept-line; return 1; }

  read -r LBUFFER <<< "$LBUFFER"
  for __fist_item in "${(@0)__fist_results}"; do
    if [ -n "$__fist_item" ]; then
      LBUFFER="${LBUFFER% } '$__fist_item' "
    fi
  done

  { zle push-line && zle accept-line; }
}

__fist_rg_widget() {
  emulate -L zsh
  setopt localoptions pipefail
  local __fist_results __fist_item

  __fist_results="$($${BINARY_PATH} --opener="$${RGW_CMD}" '--output-sep=\0' :rg $${RGW_ARGS})" || { zle push-line && zle accept-line; return 1; }

  read -r LBUFFER <<< "$LBUFFER"
  for __fist_item in "${(@0)__fist_results}"; do
    if [ -n "$__fist_item" ]; then
      LBUFFER="${LBUFFER% } '$__fist_item' "
    fi
  done

  { zle push-line && zle accept-line; }
}

zle -N __fist_dir_widget
zle -N __fist_file_widget
zle -N __fist_rg_widget

[[ -n '$${DIRW_BIND}' ]] && bindkey -M main '$${DIRW_BIND}' __fist_dir_widget
[[ -n '$${FILEW_BIND}' ]] && bindkey -M main '$${FILEW_BIND}' __fist_file_widget
[[ -n '$${RGW_BIND}' ]] && bindkey -M main '$${RGW_BIND}' __fist_rg_widget
#:

#: bash
__fist_last_pwd="$PWD"
__fist_jump_hook() {
  if [[ "$PWD" != "$__fist_last_pwd" ]]; then
    __fist_last_pwd="$PWD"
    if [[ "${BASH_SUBSHELL:-0}" -eq 0 ]]; then
      $${BINARY_PATH} :tool bump "$PWD"
    fi
  fi
}

[[ "$PROMPT_COMMAND" != *__fist_jump_hook* ]] && PROMPT_COMMAND="${PROMPT_COMMAND:+$PROMPT_COMMAND; }__fist_jump_hook"

__fist_dir_widget() {
  local __fist_line __fist_dir
  __fist_line="$($${BINARY_PATH} :: $${DIRW_ARGS} --cd -- .)" || return 1
  [[ -n "$__fist_line" ]] || return 1

  if [[ -d "$__fist_line" ]]; then
    cd "$__fist_line" || return 1
    # bash has no widget that accepts a line (zsh uses `zle push-line &&
    # zle accept-line`), so readline would redraw the stale prompt. Aborting
    # an empty pending line makes it draw a fresh prompt for the new
    # directory; a line with text is left untouched.
    [[ -n "$READLINE_LINE" ]] || kill -INT $$
  elif [[ -f "$__fist_line" ]]; then
    __fist_dir="$(dirname -- "$__fist_line")" && [[ -d "$__fist_dir" ]] && cd "$__fist_dir" && {
      local __fist_base="$(basename -- "$__fist_line")"
      if [[ -n "$READLINE_LINE" ]]; then
        READLINE_LINE="${READLINE_LINE% } '$__fist_base' "
      else
        READLINE_LINE="'$__fist_base' "
      fi
      READLINE_POINT=${#READLINE_LINE}
    }
  fi
}

__fist_file_widget() {
  local __fist_line
  while IFS= read -r -d '' __fist_line; do
    if [[ -n "$__fist_line" ]]; then
      if [[ -n "$READLINE_LINE" ]]; then
        READLINE_LINE="${READLINE_LINE% } '$__fist_line' "
      else
        READLINE_LINE="'$__fist_line' "
      fi
    fi
  done < <($${BINARY_PATH} --opener="$${FILEW_CMD}" '--output-sep=\0' :: $${FILEW_ARGS}) || return 1
  READLINE_POINT=${#READLINE_LINE}
}

__fist_rg_widget() {
  local __fist_line
  while IFS= read -r -d '' __fist_line; do
    if [[ -n "$__fist_line" ]]; then
      if [[ -n "$READLINE_LINE" ]]; then
        READLINE_LINE="${READLINE_LINE% } '$__fist_line' "
      else
        READLINE_LINE="'$__fist_line' "
      fi
    fi
  done < <($${BINARY_PATH} --opener="$${RGW_CMD}" '--output-sep=\0' :rg $${RGW_ARGS}) || return 1
  READLINE_POINT=${#READLINE_LINE}
}

[[ -n '$${DIRW_BIND}' ]] && bind -x '"$${DIRW_BIND}": __fist_dir_widget'
[[ -n '$${FILEW_BIND}' ]] && bind -x '"$${FILEW_BIND}": __fist_file_widget'
[[ -n '$${RGW_BIND}' ]] && bind -x '"$${RGW_BIND}": __fist_rg_widget'
#:
