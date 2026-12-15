# syntax=docker/dockerfile:1

# Video thumbnails (`ffmpeg`, ~5 MB) are opt-in:
#
#   podman build --build-arg WITH_FFMPEG=1 -t fist .
#
# Optional tools can be dropped too, e.g. --build-arg WITH_GIT=0 or
# --build-arg WITH_MEDIAINFO=0.

ARG RUST_IMAGE=docker.io/library/rust:1-alpine3.23
ARG RUNTIME_IMAGE=docker.io/library/alpine:3.23
ARG DEBIAN_IMAGE=mcr.microsoft.com/devcontainers/base:trixie

# === fs ===
FROM ${RUST_IMAGE} AS fist-builder

ARG CARGO_PROFILE=dist

ENV CARGO_INCREMENTAL=0
WORKDIR /src

RUN apk add --no-cache build-base pkgconf

COPY .cargo .cargo
COPY Cargo.toml Cargo.lock build.rs ./
COPY build build
COPY src src
COPY assets assets
COPY fist-copy fist-copy
COPY fist-size fist-size
COPY fist-types fist-types

# `:tool shell` bakes the absolute path of the running binary into the snippet, so
# it is generated from the same path the runtime image installs (alpine `fs` is
# at /usr/local/bin/fs, not this stage's /out/bin/fs).
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    set -eu; \
    case "$CARGO_PROFILE" in \
        release) export CARGO_PROFILE_RELEASE_STRIP=symbols ;; \
        dist) ;; \
        *) echo "unknown CARGO_PROFILE: $CARGO_PROFILE" >&2; exit 1 ;; \
    esac; \
    cargo build --profile "$CARGO_PROFILE" -p fist; \
    install -Dm755 "target/$CARGO_PROFILE/fs" /out/bin/fs; \
    install -Dm644 assets/completions/fs.bash /out/completions/fs; \
    install -Dm644 assets/config/actions.toml /out/config/actions.toml; \
    install -Dm644 assets/actions/diff.toml /out/config/actions/diff.toml; \
    mkdir -p /out/share; \
    install -Dm755 "target/$CARGO_PROFILE/fs" /usr/local/bin/fs; \
    /usr/local/bin/fs :tool shell --shell bash --aliases > /out/share/shell.bash

# =============================================================================
# Companion binaries and the disposable demo fixture
# =============================================================================
FROM ${RUNTIME_IMAGE} AS tools

# buildx supplies this; the builder's own arch is the fallback for engines that
# don't. Packaging is amd64-only until matchmaker publishes an aarch64-musl build.
ARG TARGETARCH
ARG WITH_FFMPEG=0

ARG MATCHMAKER_VERSION=v0.2.3
ARG FFMPEG_VERSION=7.1.1
ARG FFMPEG_SHA256=733984395e0dbbe5c046abda2dc49a5544e7e0e1e2366bba849222ae9e3a03b1

# ffmpeg/git/sqlite/zip here synthesize the demo tree and stay out of runtime.
RUN apk add --no-cache \
        build-base \
        ca-certificates \
        curl \
        ffmpeg \
        git \
        sqlite \
        tar \
        xz \
        zip

RUN set -eu; \
    case "${TARGETARCH:-$(apk --print-arch)}" in \
        amd64 | x86_64) mm_target=x86_64-unknown-linux-musl ;; \
        *) echo "no matchmaker build for ${TARGETARCH:-$(apk --print-arch)} (only amd64); build with --platform=linux/amd64" >&2; exit 1 ;; \
    esac; \
    mkdir -p /tmp/mm /dist/bin /dist/licenses/ffmpeg \
 && curl -fsSL "https://github.com/Squirreljetpack/matchmaker/releases/download/${MATCHMAKER_VERSION}/matchmaker-cli-${mm_target}.tar.xz" \
    | tar -xJ -C /tmp/mm --strip-components=1 \
 && install -m 755 /tmp/mm/mm /dist/bin/mm

# Minimal static LGPL ffmpeg for the preview pane's video_thumb action
RUN set -eu; \
    if [ "$WITH_FFMPEG" != 1 ]; then \
        echo "skipping ffmpeg"; exit 0; \
    fi; \
    curl -fsSL "https://ffmpeg.org/releases/ffmpeg-${FFMPEG_VERSION}.tar.xz" -o /tmp/ffmpeg.tar.xz; \
    echo "${FFMPEG_SHA256}  /tmp/ffmpeg.tar.xz" | sha256sum -c -; \
    mkdir -p /tmp/ffmpeg; \
    tar -xJf /tmp/ffmpeg.tar.xz -C /tmp/ffmpeg --strip-components=1; \
    cd /tmp/ffmpeg; \
    ./configure \
        --disable-everything --disable-doc --disable-debug \
        --disable-autodetect --disable-network --disable-x86asm \
        --enable-ffmpeg --disable-ffprobe --disable-ffplay \
        --enable-protocol=file \
        --enable-demuxer=mov,matroska,avi,flv,mpegts,mpegps,mpegvideo,m4v,asf,ogg,image2 \
        --enable-decoder=h264,hevc,vp8,vp9,av1,mpeg1video,mpeg2video,mpeg4,mjpeg,theora,wmv1,wmv2,vc1,prores,h263,flv,msmpeg4v3,vp6,rv30,rv40 \
        --enable-encoder=mjpeg \
        --enable-muxer=image2 \
        --enable-filter=scale,format,crop,transpose \
        --enable-parser=h264,hevc,vp8,vp9,av1,mpeg4video,mpegvideo,vc1; \
    make -j"$(nproc)"; \
    strip ffmpeg; \
    install -m 755 ffmpeg /dist/bin/ffmpeg; \
    cp COPYING.LGPLv2.1 /dist/licenses/ffmpeg/

COPY container/demo.sh /tmp/demo.sh
COPY container/demo /tmp/demo
RUN sh /tmp/demo.sh /opt/fist/demo \
 && chmod -R a+rX /opt/fist/demo

# =============================================================================
# GitHub Codespaces runtime
# =============================================================================
FROM ${DEBIAN_IMAGE} AS codespaces

LABEL org.opencontainers.image.title="fist" \
      org.opencontainers.image.description="f:st demo sandbox for GitHub Codespaces" \
      org.opencontainers.image.source="https://github.com/Squirreljetpack/fist" \
      org.opencontainers.image.licenses="AGPL-3.0-only"

ENV LANG=C.UTF-8 \
    LC_ALL=C.UTF-8 \
    PAGER=mm-pager \
    EDITOR=nano \
    VISUAL=nano \
    FS_EDITOR=nano

RUN set -eu; \
    apt-get update; \
    apt-get install -y --no-install-recommends \
        bash \
        bat \
        ca-certificates \
        eza \
        fd-find \
        file \
        git \
        mediainfo \
        nano \
        ripgrep \
        sqlite3; \
    rm -rf /var/lib/apt/lists/*; \
    ln -sf /usr/bin/fdfind /usr/local/bin/fd; \
    ln -sf /usr/bin/batcat /usr/local/bin/bat

COPY --from=fist-builder /out/bin/fs /usr/local/bin/fs
COPY --from=fist-builder /out/completions/fs /usr/share/bash-completion/completions/fs
COPY --from=fist-builder /out/share/shell.bash /usr/local/share/fist/shell.bash
COPY --from=fist-builder /out/config /opt/fist/config
COPY --from=tools /dist/bin/ /usr/local/bin/
COPY --from=tools /dist/licenses/ /usr/local/share/licenses/
COPY --from=tools /opt/fist/demo /opt/fist/demo
COPY container/mm-pager /usr/local/bin/mm-pager
COPY container/xdg-open /usr/local/bin/xdg-open
COPY container/demo.sh /usr/local/share/fist/demo.sh
COPY container/demo /usr/local/share/fist/demo
COPY container/fist.bash /etc/bash/fist.sh

RUN chmod 755 /usr/local/bin/mm-pager /usr/local/bin/xdg-open /usr/local/share/fist/demo.sh \
 && chmod 644 /etc/bash/fist.sh \
 && printf '%s\n' '[ -n "${BASH_VERSION:-}" ] && case $- in *i*) [ -r /etc/bash/fist.sh ] && . /etc/bash/fist.sh ;; esac' > /etc/profile.d/fist.sh \
 && printf '%s\n' 'case $- in *i*) [ -r /etc/bash/fist.sh ] && . /etc/bash/fist.sh ;; esac' >> /etc/bash.bashrc

USER vscode
WORKDIR /home/vscode

# =============================================================================
# Runtime
# =============================================================================
FROM ${RUNTIME_IMAGE} AS runtime

ARG WITH_GIT=1
ARG WITH_MEDIAINFO=1

LABEL org.opencontainers.image.title="fist" \
      org.opencontainers.image.description="f:st demo sandbox: a fast, extensible terminal file manager" \
      org.opencontainers.image.source="https://github.com/Squirreljetpack/fist" \
      org.opencontainers.image.licenses="AGPL-3.0-only"

ENV LANG=C.UTF-8 \
    LC_ALL=C.UTF-8 \
    HOME=/home/demo \
    SHELL=/bin/bash \
    PAGER=mm-pager \
    EDITOR=nano \
    VISUAL=nano \
    FS_EDITOR=nano

RUN set -eu; \
    packages="bash bat ca-certificates eza fd file nano ripgrep sqlite"; \
    if [ "$WITH_GIT" = 1 ]; then packages="$packages git"; fi; \
    if [ "$WITH_MEDIAINFO" = 1 ]; then packages="$packages mediainfo"; fi; \
    apk add --no-cache $packages

COPY --from=fist-builder /out/bin/fs /usr/local/bin/fs
COPY --from=fist-builder /out/completions/fs /usr/share/bash-completion/completions/fs
COPY --from=fist-builder /out/share/shell.bash /usr/local/share/fist/shell.bash
COPY --from=fist-builder /out/config /opt/fist/config
COPY --from=tools /dist/bin/ /usr/local/bin/
COPY --from=tools /dist/licenses/ /usr/local/share/licenses/
COPY --from=tools /opt/fist/demo /opt/fist/demo

COPY container/entrypoint.sh /usr/local/bin/fist-entrypoint
COPY container/mm-pager /usr/local/bin/mm-pager
COPY container/xdg-open /usr/local/bin/xdg-open
COPY container/demo.sh /usr/local/share/fist/demo.sh
COPY container/demo /usr/local/share/fist/demo
COPY container/fist.bash /etc/bash/fist.sh

RUN chmod 755 /usr/local/bin/fist-entrypoint /usr/local/bin/mm-pager /usr/local/bin/xdg-open /usr/local/share/fist/demo.sh \
 && chmod 644 /etc/bash/fist.sh \
 && printf '%s\n' '[ -n "${BASH_VERSION:-}" ] && case $- in *i*) [ -r /etc/bash/fist.sh ] && . /etc/bash/fist.sh ;; esac' > /etc/profile.d/fist.sh \
 && adduser -D -u 1000 -s /bin/bash demo \
 && chown -R demo:demo /home/demo

USER demo
WORKDIR /home/demo
ENTRYPOINT ["/usr/local/bin/fist-entrypoint"]
