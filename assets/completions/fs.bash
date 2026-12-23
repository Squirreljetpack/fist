_fs() {
    local i cur prev opts cmd
    COMPREPLY=()
    if [[ "${BASH_VERSINFO[0]}" -ge 4 ]]; then
        cur="$2"
    else
        cur="${COMP_WORDS[COMP_CWORD]}"
    fi
    prev="$3"
    cmd=""
    opts=""

    for i in "${COMP_WORDS[@]:0:COMP_CWORD}"
    do
        case "${cmd},${i}" in
            ",$1")
                cmd="fs"
                ;;
            fs,:)
                cmd="fs__subcmd__:rg"
                ;;
            fs,::)
                cmd="fs__subcmd__:fd"
                ;;
            fs,:c)
                cmd="fs__subcmd__:custom"
                ;;
            fs,:custom)
                cmd="fs__subcmd__:custom"
                ;;
            fs,:dir)
                cmd="fs__subcmd__:dir"
                ;;
            fs,:fd)
                cmd="fs__subcmd__:fd"
                ;;
            fs,:file)
                cmd="fs__subcmd__:file"
                ;;
            fs,:o)
                cmd="fs__subcmd__:open"
                ;;
            fs,:open)
                cmd="fs__subcmd__:open"
                ;;
            fs,:rg)
                cmd="fs__subcmd__:rg"
                ;;
            fs,:t)
                cmd="fs__subcmd__:tool"
                ;;
            fs,:tool)
                cmd="fs__subcmd__:tool"
                ;;
            fs__subcmd__:tool,action)
                cmd="fs__subcmd__:tool__subcmd__action"
                ;;
            fs__subcmd__:tool,bump)
                cmd="fs__subcmd__:tool__subcmd__bump"
                ;;
            fs__subcmd__:tool,check)
                cmd="fs__subcmd__:tool__subcmd__check"
                ;;
            fs__subcmd__:tool,diskspace)
                cmd="fs__subcmd__:tool__subcmd__diskspace"
                ;;
            fs__subcmd__:tool,info)
                cmd="fs__subcmd__:tool__subcmd__info"
                ;;
            fs__subcmd__:tool,lessfilter)
                cmd="fs__subcmd__:tool__subcmd__lessfilter"
                ;;
            fs__subcmd__:tool,links)
                cmd="fs__subcmd__:tool__subcmd__links"
                ;;
            fs__subcmd__:tool,liza)
                cmd="fs__subcmd__:tool__subcmd__liza"
                ;;
            fs__subcmd__:tool,mount)
                cmd="fs__subcmd__:tool__subcmd__mount"
                ;;
            fs__subcmd__:tool,shell)
                cmd="fs__subcmd__:tool__subcmd__shell"
                ;;
            fs__subcmd__:tool,showbinds)
                cmd="fs__subcmd__:tool__subcmd__showbinds"
                ;;
            fs__subcmd__:tool,trash)
                cmd="fs__subcmd__:tool__subcmd__trash"
                ;;
            fs__subcmd__:tool,types)
                cmd="fs__subcmd__:tool__subcmd__types"
                ;;
            *)
                ;;
        esac
    done

    case "${cmd}" in
        fs)
            opts="-q -v -h -H -i -I -u -U -F -f -t -V --config --mm-config --dump-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener --sort --follow --no-follow --cd --types --transform --list --help --version :open :o :file :dir :fd :: :custom :c :rg : :tool :t"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 1 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --sort)
                    COMPREPLY=($(compgen -W "name mtime atime size none" -- "${cur}"))
                    return 0
                    ;;
                --types)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                -t)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --transform)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:custom)
            opts="-q -v --cd --sort --transform --tail-sep --input-sep --store --watch --help --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 2 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --sort)
                    COMPREPLY=($(compgen -W "name mtime atime size none" -- "${cur}"))
                    return 0
                    ;;
                --transform)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --tail-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --input-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --store)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --watch)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:dir)
            opts="-l -q -v --sort --list --cd --initial-input --help --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 2 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --sort)
                    COMPREPLY=($(compgen -W "name mtime atime size none" -- "${cur}"))
                    return 0
                    ;;
                --list)
                    COMPREPLY=($(compgen -W "_ all" -- "${cur}"))
                    return 0
                    ;;
                -l)
                    COMPREPLY=($(compgen -W "_ all" -- "${cur}"))
                    return 0
                    ;;
                --initial-input)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:fd)
            opts="-h -H -i -I -u -U -F -f -t -q -v --sort --follow --no-follow --cd --types --transform --list --help --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 2 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --sort)
                    COMPREPLY=($(compgen -W "name mtime atime size none" -- "${cur}"))
                    return 0
                    ;;
                --types)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                -t)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --transform)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:file)
            opts="-l -q -v --sort --list --cd --query --help --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 2 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --sort)
                    COMPREPLY=($(compgen -W "name mtime atime size none" -- "${cur}"))
                    return 0
                    ;;
                --list)
                    COMPREPLY=($(compgen -W "_ all" -- "${cur}"))
                    return 0
                    ;;
                -l)
                    COMPREPLY=($(compgen -W "_ all" -- "${cur}"))
                    return 0
                    ;;
                --query)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:open)
            opts="-q -v --list --help --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 2 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:rg)
            opts="-h -H -i -I -u -U -F -f -p -c -s -S -A -B -C -1 -q -v --follow --no-follow --sort --path --ignore-case --case-sensitive --smart-case --after-context --before-context --context --one-line --fixed-strings --no-fixed-strings --preserve-whitespace --rebase --filtering --no-heading --list --query --no-read --help --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 2 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --sort)
                    COMPREPLY=($(compgen -W "name mtime atime size none" -- "${cur}"))
                    return 0
                    ;;
                --path)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                -p)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --after-context)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                -A)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --before-context)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                -B)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --context)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                -C)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --one-line)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --query)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool)
            opts="-q -v --help --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener liza shell lessfilter bump trash showbinds types diskspace links info mount check action"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 2 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool__subcmd__action)
            opts="-q -v --to --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 3 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --to)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool__subcmd__bump)
            opts="-q -v --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 3 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool__subcmd__check)
            opts="-q -v --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 3 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool__subcmd__diskspace)
            opts="-q -v --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 3 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool__subcmd__info)
            opts="-q -v --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 3 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool__subcmd__lessfilter)
            opts="-q -v --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 3 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool__subcmd__links)
            opts="-q -v --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 3 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool__subcmd__liza)
            opts="-q -v --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 3 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool__subcmd__mount)
            opts="-q -v --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 3 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool__subcmd__shell)
            opts="-q -v --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 3 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool__subcmd__showbinds)
            opts="-q -v --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 3 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool__subcmd__trash)
            opts="-q -v --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 3 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
        fs__subcmd__:tool__subcmd__types)
            opts="-q -v --config --mm-config --style --fullscreen --lock-prompt --alt-accept --ui-tier --output-sep --format --opener"
            if [[ ${cur} == -* || ${COMP_CWORD} -eq 3 ]] ; then
                COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
                return 0
            fi
            case "${prev}" in
                --config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --mm-config)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --style)
                    COMPREPLY=($(compgen -W "icons icon-colors colors none all auto" -- "${cur}"))
                    return 0
                    ;;
                --fullscreen)
                    COMPREPLY=($(compgen -W "true false" -- "${cur}"))
                    return 0
                    ;;
                --lock-prompt)
                    COMPREPLY=($(compgen -W "never auto always" -- "${cur}"))
                    return 0
                    ;;
                --ui-tier)
                    COMPREPLY=($(compgen -W "restricted basic standard locked full" -- "${cur}"))
                    return 0
                    ;;
                --output-sep)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --format)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                --opener)
                    COMPREPLY=($(compgen -f "${cur}"))
                    return 0
                    ;;
                *)
                    COMPREPLY=()
                    ;;
            esac
            COMPREPLY=( $(compgen -W "${opts}" -- "${cur}") )
            return 0
            ;;
    esac
}

if [[ "${BASH_VERSINFO[0]}" -eq 4 && "${BASH_VERSINFO[1]}" -ge 4 || "${BASH_VERSINFO[0]}" -gt 4 ]]; then
    complete -F _fs -o nosort -o bashdefault -o default fs
else
    complete -F _fs -o bashdefault -o default fs
fi
