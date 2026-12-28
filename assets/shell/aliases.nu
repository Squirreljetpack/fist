def lessfilter [...args: string] { ^fs ":tool" lessfilter ...$args }
def lz [...args: string] { ^fs ":tool" liza ...$args }
def ds [...args: string] { ^fs ":tool" diskspace ...$args }
def tra [...args: string] { ^fs ":tool" trash ...$args }

def l [...args: string] {
    if ($args | is-empty) {
        ^fs ":tool" lessfilter display .
    } else {
        ^fs ":tool" lessfilter display ...$args
    }
}
def la [...args: string] {
    if ($args | is-empty) {
        ^fs ":tool" lessfilter extended .
    } else {
        ^fs ":tool" lessfilter extended ...$args
    }
}
def ll [...args: string] {
    if ($args | is-empty) {
        ^fs ":tool" lessfilter info .
    } else {
        ^fs ":tool" lessfilter info ...$args
    }
}

def n [...args: string] {
    let editor = ($env.EDITOR? | default "nano")
    if ($args | length) > 0 and ($args.0 | path exists) {
        ^fs ":tool" lessfilter edit ...$args
    } else {
        ^$editor ...$args
    }
}

def --env o [...args: string] {
    with-env { FS_VERBOSITY: "5" } {
        if ($args | is-empty) {
            ^fs ":o" .
        } else {
            ^fs ":o" ...$args
        }
    }
}
