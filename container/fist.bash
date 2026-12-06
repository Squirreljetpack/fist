# Interactive bash setup for the f:st container (sourced by /etc/bash/bashrc
# and /etc/profile.d/fist.sh).
[ -n "${__FIST_SHELL_READY:-}" ] && return 0
__FIST_SHELL_READY=1

if [ -z "${HOME:-}" ] || [ ! -w "${HOME}" ]; then
    export HOME=/tmp/fist-home
    mkdir -p "$HOME"
    chmod 700 "$HOME"
fi

if [ ! -d "$HOME/.config/fist" ] && [ -d /opt/fist/config ]; then
    mkdir -p "$HOME/.config"
    cp -RP /opt/fist/config "$HOME/.config/fist"
fi

if [ ! -d "$HOME/demo" ] && [ -d /opt/fist/demo ]; then
    cp -RP /opt/fist/demo "$HOME/demo"
fi

if [ -r /usr/share/bash-completion/completions/fs ]; then
    . /usr/share/bash-completion/completions/fs
fi

if [ -r /usr/local/share/fist/shell.bash ]; then
    . /usr/local/share/fist/shell.bash
fi
