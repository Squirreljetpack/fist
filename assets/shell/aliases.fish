function lessfilter
  fs :tool lessfilter $argv
end
function lz
  fs :tool liza $argv
end
function ds
  fs :tool diskspace $argv
end
function tra
  fs :tool trash $argv
end

function l
  if test (count $argv) -gt 0
    fs :tool lessfilter display $argv
  else
    fs :tool lessfilter display .
  end
end
function la
  if test (count $argv) -gt 0
    fs :tool lessfilter extended $argv
  else
    fs :tool lessfilter extended .
  end
end
function ll
  if test (count $argv) -gt 0
    fs :tool lessfilter info $argv
  else
    fs :tool lessfilter info .
  end
end

function n
  set -l editor (set -q EDITOR; and echo $EDITOR; or echo nano)
  set -l editor_cmd (string split " " -- $editor)[1]
  if not command -v "$editor_cmd" >/dev/null 2>&1
    set editor nano
  end

  if test (count $argv) -gt 0 -a -e "$argv[1]"
    fs :tool lessfilter edit $argv
  else
    eval $editor (string escape -- $argv)
  end
end

function o
  set -lx FS_VERBOSITY 5
  if test (count $argv) -gt 0
    fs :o $argv
  else
    fs :o .
  end
end
