# Run only with --network none. Exercise the installed GUI without registering a host.
ARG UBUNTU
FROM ubuntu:${UBUNTU}
COPY *.deb /tmp/
RUN set -eu; \
    export DEBIAN_FRONTEND=noninteractive; \
    if ! apt-get -o APT::Update::Error-Mode=any update; then \
      sed -Ei 's#https?://([a-z.]*archive|ports|security)\.ubuntu\.com/(ubuntu-ports|ubuntu)/?#http://old-releases.ubuntu.com/ubuntu/#g' /etc/apt/sources.list.d/ubuntu.sources; \
      apt-get -o APT::Update::Error-Mode=any update; \
    fi; \
    apt-get install -y --no-install-recommends /tmp/*.deb; \
    ldd /usr/bin/airhand > /tmp/airhand-libs; \
    if grep 'not found' /tmp/airhand-libs; then exit 1; fi; \
    apt-get install -y --no-install-recommends xvfb xauth x11-utils dbus-x11 fonts-dejavu-core; \
    useradd --create-home tester
USER tester
WORKDIR /home/tester
CMD xvfb-run -a dbus-run-session -- sh -ec 'airhand & pid=$!; sleep 12; kill -0 "$pid"; xwininfo -root -tree | grep -i airhand; kill "$pid"'
