function $${Z_NAME}
    if test (count $argv) -eq 1 -a -d "$argv[1]"
        switch "$argv[1]"
            case "." "./"
            case "*"
                cd "$argv[1]"
                return
        end
    end

    set -l __fist_target
    if test (count $argv) -eq 2 -a -d "$argv[1]"
        switch "$argv[2]"
            case "." "./"
                set __fist_target "$argv[1]"
                set -e argv[1]
        end
    end

    set -l __fist_last
    if test (count $argv) -gt 0
        set __fist_last "$argv[-1]"
    end

    set -l __fist_results
    if test -n "$__fist_target"
        pushd "$__fist_target" >/dev/null
        or return
    end
    switch "$__fist_last"
        case "."
            set __fist_results ($${BINARY_PATH} :: $${Z_DOT_ARGS} --cd -- $argv)
        case "./"
            set __fist_results ($${BINARY_PATH} :: $${Z_SLASH_ARGS} --cd -- $argv)
        case "*"
            set __fist_results ($${BINARY_PATH} :dir $${Z_DIR_ARGS} --cd --initial-input="$FS_INITIAL_INPUT" -- $argv)
    end
    set -l __fist_status $status
    if test -n "$__fist_target"
        popd >/dev/null
    end
    test $__fist_status -eq 0; or return $__fist_status
    test -n "$__fist_results"; or return 0

    if test -d "$__fist_results"
        cd "$__fist_results"; or return
    else
        echo "$__fist_results"
        set -l __fist_parent (dirname -- "$__fist_results")
        test -d "$__fist_parent"; and cd "$__fist_parent"; or return
    end
end

function $${NAV_NAME}
    set -lx FS_VERBOSITY 1
    $${Z_NAME} $argv ./
    if test $status -eq 22
        set -lx FS_INITIAL_INPUT "$argv"
        $${Z_NAME}
    end
end

function $${OPEN_NAME}
    set -l __fist_q (string join " " -- $argv)
    # a trailing `.` word switches to the dirs table
    switch "$__fist_q"
        case "." "* ."
            set -e argv[-1]
            $${BINARY_PATH} :dir $${OPEN_ARGS} --cd --opener="$${OPEN_CMD}" -- $argv
        case "*"
            $${BINARY_PATH} :file $${OPEN_ARGS} --cd --opener="$${OPEN_CMD}" --query="$__fist_q"
    end
end

function __fist_jump_hook --on-variable PWD
    if test "$SHLVL" -ge 1
        $${BINARY_PATH} :tool bump "$PWD"
    end
end

function __fist_dir_widget
    set -l __fist_line ($${BINARY_PATH} :: $${DIRW_ARGS} --cd -- .)
    test $status -eq 0; or begin; commandline -f repaint; return 1; end
    test -n "$__fist_line"; or begin; commandline -f repaint; return 1; end

    if test -d "$__fist_line"
        cd "$__fist_line"
    else if test -f "$__fist_line"
        set -l __fist_dir (dirname -- "$__fist_line")
        test -d "$__fist_dir"; and cd "$__fist_dir"
        set -l __fist_base (basename -- "$__fist_line")
        commandline -i " '$__fist_base' "
    end
    commandline -f repaint
end

function __fist_file_widget
    $${BINARY_PATH} --opener="$${FILEW_CMD}" '--output-sep=\0' :: $${FILEW_ARGS} | while read -z -l __fist_line
        test -n "$__fist_line"; and commandline -i " '$__fist_line' "
    end
    test $pipestatus[1] -eq 0; or begin; commandline -f repaint; return 1; end
    commandline -f repaint
end

function __fist_rg_widget
    $${BINARY_PATH} --opener="$${RGW_CMD}" '--output-sep=\0' :rg $${RGW_ARGS} | while read -z -l __fist_line
        test -n "$__fist_line"; and commandline -i " '$__fist_line' "
    end
    test $pipestatus[1] -eq 0; or begin; commandline -f repaint; return 1; end
    commandline -f repaint
end

test -n '$${DIRW_BIND}'; and bind '$${DIRW_BIND}' __fist_dir_widget
test -n '$${FILEW_BIND}'; and bind '$${FILEW_BIND}' __fist_file_widget
test -n '$${RGW_BIND}'; and bind '$${RGW_BIND}' __fist_rg_widget
