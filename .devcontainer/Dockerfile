FROM ghcr.io/squirreljetpack/fist:latest

USER root
RUN apk add --no-cache openssh-server \
 && ssh-keygen -A \
 && mkdir -p /var/run/sshd
USER demo
