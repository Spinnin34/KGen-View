#!/bin/bash
set -euo pipefail
trap 'echo "::error::Installation or runtime check failed at line $LINENO"' ERR
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y --no-install-recommends /package/KGenView-Debian-amd64.deb
for file in /usr/bin/kgen-view /usr/lib/kgen-view/libpdfium.so; do
    libs=$(ldd "$file")
    echo "$libs"
    if grep -q 'not found' <<< "$libs"; then exit 1; fi
done
apt-get install -y --no-install-recommends xvfb xauth xdotool python3-pil desktop-file-utils
desktop-file-validate /usr/share/applications/kgen-view.desktop
useradd -m viewer
runuser -u viewer -- env LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a bash -eu <<'DESKTOP'
cd "$HOME"
python3 - <<'PY'
from PIL import Image
import zipfile
image = Image.new("RGB", (320, 200), "blue")
image.save("sample.png")
image.save("sample.pdf")
with zipfile.ZipFile("sample.cbz", "w") as archive:
    archive.write("sample.png")
PY
for file in sample.png sample.pdf sample.cbz; do
    kgen-view "$HOME/$file" &
    pid=$!
    if ! timeout 30 xdotool search --sync --onlyvisible --name "$file"; then
        echo "::error::No visible window for $file"
        exit 1
    fi
    kill "$pid"
    wait "$pid" || test "$?" = 143
    echo "Opened $file"
done
DESKTOP
