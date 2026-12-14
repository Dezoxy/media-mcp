#!/bin/sh
set -eu
docker run --rm --network none --read-only --tmpfs /tmp --cap-drop ALL \
    --cap-add CHOWN --cap-add FOWNER --cap-add FSETID --cap-add DAC_OVERRIDE \
    --cap-add SETUID --cap-add SETGID -v "$PWD:/src:ro" -w /src \
    python:3.14-slim-bookworm@sha256:b295aff0442bf828c71e01c8e6f4eab2076635fd84acc31099132efda6baffb7 \
    python3 -B -m unittest tests.test_automatic tests.test_writer_guard tests.test_link_candidates
