# Debian runtime with the fist binaries, config and demo tree from the
# published image; Alpine's musl base has no SSH server setup that Codespaces
# knows how to start, while Debian works with the standard sshd feature.
FROM ghcr.io/squirreljetpack/fist:latest AS fist
FROM mcr.microsoft.com/devcontainers/base:trixie

USER root
RUN apt-get update \
 && apt-get install -y --no-install-recommends \
      bat ca-certificates eza fd-find file git mediainfo nano ripgrep sqlite3 \
 && rm -rf /var/lib/apt/lists/* \
 && ln -sf /usr/bin/fdfind /usr/local/bin/fd \
 && ln -sf /usr/bin/batcat /usr/local/bin/bat

COPY --from=fist /usr/local/bin/fs /usr/local/bin/fs
COPY --from=fist /usr/local/bin/mm /usr/local/bin/mm
COPY --from=fist /usr/local/bin/mm-pager /usr/local/bin/mm-pager
COPY --from=fist /usr/local/bin/xdg-open /usr/local/bin/xdg-open
COPY --from=fist /opt/fist /opt/fist
COPY --from=fist /usr/local/share/fist /usr/local/share/fist
COPY --from=fist /usr/share/bash-completion/completions/fs /usr/share/bash-completion/completions/fs
COPY --from=fist /etc/bash/fist.sh /etc/bash/fist.sh
COPY --from=fist /etc/profile.d/fist.sh /etc/profile.d/fist.sh
RUN chmod 644 /etc/bash/fist.sh

USER vscode
ENV LANG=C.UTF-8 \
    LC_ALL=C.UTF-8 \
    PAGER=mm-pager \
    EDITOR=nano \
    VISUAL=nano \
    FS_EDITOR=nano
