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
apt-get install -y --no-install-recommends xvfb xauth xdotool python3-pil desktop-file-utils ffmpeg
desktop-file-validate /usr/share/applications/kgen-view.desktop
useradd -m viewer
runuser -u viewer -- env LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a bash -eu <<'DESKTOP'
cd "$HOME"
trap 'echo "::error::Desktop check failed at line $LINENO"' ERR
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
ffmpeg -nostdin -loglevel error -f lavfi -i color=blue:s=320x200:d=12 -c:v mpeg4 sample.mp4
timeout 30 kgen-view "$HOME/sample.mp4" >video.log 2>&1 &
viewer=$!
python3 - <<'PY'
from PIL import Image
import subprocess, time
for _ in range(25):
    subprocess.run(["scrot", "-o", "video.png"], check=True)
    with Image.open("video.png") as screen:
        colors = screen.convert("RGB").getcolors(1 << 20) or []
        if any(n > 10000 and r < 20 and g < 20 and b > 220 for n, (r,g,b) in colors):
            break
    time.sleep(0.35)
else:
    print("::error::" + open("video.log").read()[-1200:].replace("\n", " "))
    raise SystemExit("::error::No blue video frame was displayed")
PY
wait "$viewer"
timeout 15 /usr/lib/kgen-view/capture > capture-path 2>capture.log &
capture=$!
sleep 2
xdotool mousemove 40 40 mousedown 1 sleep 0.2 mousemove 200 160 sleep 0.2 mouseup 1
if ! wait "$capture"; then
    echo "::error::Capture failed $(tail -c 1000 capture.log | tr '\n' ' ')"
    exit 1
fi
python3 - <<'PY'
from PIL import Image
from pathlib import Path
path = Path(Path("capture-path").read_text().strip())
image = Image.open(path)
assert 159 <= image.width <= 161 and 119 <= image.height <= 121, image.size
PY
gio trash "$HOME/sample.png"
test ! -e "$HOME/sample.png"
test -e "$HOME/.local/share/Trash/files/sample.png"
DESKTOP
