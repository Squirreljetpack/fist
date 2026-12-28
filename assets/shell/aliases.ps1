function lessfilter { fs ':tool' lessfilter @args }
function lz { fs ':tool' liza @args }
function ds { fs ':tool' diskspace @args }
function tra { fs ':tool' trash @args }

function l {
    if ($args.Count -gt 0) {
        fs ':tool' lessfilter display @args
    } else {
        fs ':tool' lessfilter display .
    }
}
function la {
    if ($args.Count -gt 0) {
        fs ':tool' lessfilter extended @args
    } else {
        fs ':tool' lessfilter extended .
    }
}
function ll {
    if ($args.Count -gt 0) {
        fs ':tool' lessfilter info @args
    } else {
        fs ':tool' lessfilter info .
    }
}

function n {
    $__fist_editor = if ($env:EDITOR) { $env:EDITOR } else { 'code' }
    if ($args.Count -gt 0 -and (Test-Path -LiteralPath $args[0])) {
        fs ':tool' lessfilter edit @args
    } else {
        & $__fist_editor @args
        if ($args.Count -gt 0 -and (Test-Path -LiteralPath $args[0] -PathType Leaf)) {
            fs ':tool' bump $args[0]
        }
    }
}

function o {
    $__fist_prev = $env:FS_VERBOSITY
    try {
        $env:FS_VERBOSITY = '5'
        if ($args.Count -gt 0) {
            fs ':o' @args
        } else {
            fs ':o' .
        }
    } finally {
        $env:FS_VERBOSITY = $__fist_prev
    }
}
