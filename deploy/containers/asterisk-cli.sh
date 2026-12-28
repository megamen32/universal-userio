#!/bin/sh
# Use the matching loader and libraries from the independently verified CLI closure.
unset LD_LIBRARY_PATH LD_PRELOAD LD_AUDIT
exec /opt/userio-migration-deps/asterisk-libs/ld-linux-x86-64.so.2 \
  --inhibit-cache --library-path /opt/userio-migration-deps/asterisk-libs \
  /opt/userio-migration-deps/asterisk "$@"
