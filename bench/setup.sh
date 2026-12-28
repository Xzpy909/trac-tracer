#!/bin/bash
# Installs the test tools on Ubuntu 24.04 (as root): Opus 1.6.1, PEAQ, Zimtohrli and ViSQOL. Usage: bench/setup.sh WORKDIR
set -euo pipefail
W=$(realpath -m "${1:?work folder}")
mkdir -p "$W/tools/peaq" "$W/tools/opus"
apt-get update -qq
apt-get install -y -qq ffmpeg opus-tools zstd curl unzip python3-venv build-essential autoconf automake libtool pkg-config gtk-doc-tools \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev gstreamer1.0-plugins-good gstreamer1.0-plugins-base

# Opus: the current library under Ubuntu's opusenc
cd "$W/tools/opus"
curl -sSfL -o o.conda https://conda.anaconda.org/conda-forge/linux-64/libopus-1.6.1-h280c20c_0.conda
unzip -qo o.conda && tar -I zstd -xf pkg-*.tar.zst
LD_LIBRARY_PATH="$W/tools/opus/lib" opusenc --version | head -1

# PEAQ, printing the values that the 2f-model needs. Not a certified PEAQ.
cd "$W/tools/peaq"
curl -sSfL https://codeload.github.com/HSU-ANT/gstpeaq/tar.gz/7397e49 | tar xz --strip-components=1
sed -i 's/"console_output", FALSE, NULL/"console_output", TRUE, NULL/' src/peaq.c
NOCONFIGURE=1 ./autogen.sh >/dev/null 2>&1 || true
./configure --disable-gtk-doc >/dev/null
make -s -j4 -C src >/dev/null 2>&1
test -x src/peaq

python3 -m venv "$W/venv"
"$W/venv/bin/pip" install -q zimtohrli==0.2.1.post1 visqol-python==3.8.0 numba==0.68.1 numpy scipy soundfile
echo "ready: $W/venv/bin/python bench/clips.py $W"
