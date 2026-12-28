def --env $${Z_NAME} [...args: string] {
    let __fist_count = ($args | length)
    if $__fist_count == 1 and ($args.0 | path exists) and (($args.0 | path type) == "dir") {
        if $args.0 != "." and $args.0 != "./" {
            cd $args.0
            return
        }
    }

    let __fist_target = (
        if $__fist_count == 2
            and ($args.0 | path exists)
            and (($args.0 | path type) == "dir")
            and ($args.1 == "." or $args.1 == "./") { $args.0 } else { "" }
    )
    let __fist_args = if $__fist_target == "" { $args } else { $args | skip 1 }
    let __fist_last = if ($__fist_args | length) > 0 { $__fist_args | last } else { "" }
    let __fist_run = (
        do {
            if $__fist_target != "" { cd $__fist_target }
            if $__fist_last == "." {
                ^$${BINARY_PATH} "::" $${Z_DOT_ARGS} --cd -- ...$__fist_args
            } else if $__fist_last == "./" {
                ^$${BINARY_PATH} "::" $${Z_SLASH_ARGS} --cd -- ...$__fist_args
            } else {
                let init_input = ($env.FS_INITIAL_INPUT? | default "")
                ^$${BINARY_PATH} ":dir" $${Z_DIR_ARGS} --cd $"--initial-input=($init_input)" -- ...$__fist_args
            }
        } | complete
    )
    let __fist_err = ($__fist_run.stderr | str trim)
    if ($__fist_err | is-not-empty) { print -e $__fist_err }
    $env.LAST_EXIT_CODE = $__fist_run.exit_code
    if $__fist_run.exit_code != 0 {
        return
    }

    let __fist_line = ($__fist_run.stdout | str trim)
    if ($__fist_line | is-empty) {
        return
    }

    if ($__fist_line | path exists) and (($__fist_line | path type) == "dir") {
        cd $__fist_line
    } else {
        print $__fist_line
        let __fist_parent = ($__fist_line | path dirname)
        if ($__fist_parent | path exists) and (($__fist_parent | path type) == "dir") {
            cd $__fist_parent
        }
    }
}

def --env $${NAV_NAME} [...args: string] {
    let __fist_verbosity = $env.FS_VERBOSITY?
    let __fist_initial = $env.FS_INITIAL_INPUT?
    $env.FS_VERBOSITY = "1"
    $env.FS_INITIAL_INPUT = ($args | str join " ")
    $${Z_NAME} ...$args ./
    if ($env.LAST_EXIT_CODE? | default 0) == 22 {
        $${Z_NAME}
    }
    if $__fist_initial == null { hide-env FS_INITIAL_INPUT } else { $env.FS_INITIAL_INPUT = $__fist_initial }
    if $__fist_verbosity == null { hide-env FS_VERBOSITY } else { $env.FS_VERBOSITY = $__fist_verbosity }
}

def $${OPEN_NAME} [...args: string] {
    let __fist_q = ($args | str join " ")
    # a trailing `.` word switches to the dirs table
    if $__fist_q == "." or ($__fist_q ends-with " .") {
        let __fist_rest = ($args | slice 0..<-1)
        ^$${BINARY_PATH} ":dir" $${OPEN_ARGS} "--cd" $"--opener=$${OPEN_CMD}" -- ...$__fist_rest
    } else {
        ^$${BINARY_PATH} ":file" $${OPEN_ARGS} "--cd" $"--opener=$${OPEN_CMD}" $"--query=($__fist_q)"
    }
}

export-env {
    $env.config = (
        $env.config?
        | default {}
        | upsert hooks { default {} }
        | upsert hooks.env_change { default {} }
        | upsert hooks.env_change.PWD { default [] }
    )
    let __fist_hooked = (
        $env.config.hooks.env_change.PWD | any { try { get __fist_hook } catch { false } }
    )
    if not $__fist_hooked {
        $env.config.hooks.env_change.PWD = ($env.config.hooks.env_change.PWD | append {
            __fist_hook: true,
            code: {|_, __fist_dir| ^$${BINARY_PATH} ":tool" bump $__fist_dir }
        })
    }
}

def --env __fist_dir_widget [] {
    let __fist_line = (^$${BINARY_PATH} "::" $${DIRW_ARGS} --cd -- . | str trim)
    if ($__fist_line | is-empty) {
        return
    }
    if ($__fist_line | path exists) and (($__fist_line | path type) == "dir") {
        cd $__fist_line
    } else if ($__fist_line | path exists) and (($__fist_line | path type) == "file") {
        let __fist_parent = ($__fist_line | path dirname)
        if ($__fist_parent | path exists) and (($__fist_parent | path type) == "dir") {
            cd $__fist_parent
        }
        let __fist_base = ($__fist_line | path basename)
        commandline edit --insert $" '($__fist_base)' "
    }
}

def --env __fist_file_widget [] {
    let __fist_results = (^$${BINARY_PATH} $"--opener=$${FILEW_CMD}" '--output-sep=\0' "::" $${FILEW_ARGS} | str trim)
    if ($__fist_results | is-empty) {
        return
    }
    for __fist_item in ($__fist_results | split row (char nul)) {
        if not ($__fist_item | is-empty) {
            commandline edit --insert $" '($__fist_item)' "
        }
    }
}

def --env __fist_rg_widget [] {
    let __fist_results = (^$${BINARY_PATH} $"--opener=$${RGW_CMD}" '--output-sep=\0' ":rg" $${RGW_ARGS} | str trim)
    if ($__fist_results | is-empty) {
        return
    }
    for __fist_item in ($__fist_results | split row (char nul)) {
        if not ($__fist_item | is-empty) {
            commandline edit --insert $" '($__fist_item)' "
        }
    }
}

$${NU_KEYBINDINGS_BLOCK}
