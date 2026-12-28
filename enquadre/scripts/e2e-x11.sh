#!/usr/bin/env bash
# Runs the real program on a screen of its own and checks what it makes, pixel by pixel. Half a minute.
#
#   scripts/e2e-x11.sh [path of Enquadre]     without a path it builds and tests the debug version
#   KEEP=folder scripts/e2e-x11.sh            leaves screenshots, saved files and logs there
#
# Needs Xvfb, xdotool, xclip, ImageMagick and dbus-daemon. Settings and saves go to a temporary folder.
set -uo pipefail
cd "$(dirname "$0")/.."

for tool in Xvfb xdotool xclip convert compare display import dbus-daemon; do
  command -v "$tool" >/dev/null || { echo "Missing: $tool (Debian: xvfb xdotool xclip imagemagick dbus)"; exit 2; }
done
if [ $# -gt 0 ]; then
  app=$(realpath "$1")
else
  cargo build --locked -p enquadre || exit 1
  app=$PWD/target/debug/Enquadre
fi

work=$(mktemp -d)
pids=()
tray=
passed=0
failed=0

cleanup() {
  # What this script started, and what that started in turn: every one has the folder as its home.
  local pid
  for pid in $(pgrep -f -- "^$app( |\$)"); do
    grep -qsz "^HOME=$work\$" "/proc/$pid/environ" && kill "$pid"
  done
  [ ${#pids[@]} -eq 0 ] || kill "${pids[@]}" 2>/dev/null
  if [ -n "${KEEP:-}" ]; then mkdir -p "$KEEP" && cp -r "$work"/. "$KEEP"; fi
  rm -rf "$work"
}
trap cleanup EXIT

# ---- A session with nothing of the user's in it

mkfifo "$work/number"
Xvfb -displayfd 3 -screen 0 1280x800x24 -nolisten tcp 3>"$work/number" 2>/dev/null &
pids+=($!)
read -r number < "$work/number"
bus=$(dbus-daemon --session --fork --print-address=1 --print-pid=1)
pids+=("$(tail -1 <<<"$bus")")
export DISPLAY=:$number DBUS_SESSION_BUS_ADDRESS="$(head -1 <<<"$bus")" HOME=$work XDG_RUNTIME_DIR=$work/run
export XDG_CONFIG_HOME=$work/.config ENQUADRE_SETTINGS_DIR=$work/settings ENQUADRE_TRACE=1
unset WAYLAND_DISPLAY XDG_SESSION_TYPE XDG_DATA_HOME XDG_CACHE_HOME ENQUADRE_DEBUG_LOG
mkdir -p -m 700 "$XDG_RUNTIME_DIR" "$ENQUADRE_SETTINGS_DIR" "$work/shots"
settings=$ENQUADRE_SETTINGS_DIR/settings.txt

# Every pixel differs from its neighbors, so an area that is off by one shows.
convert -size 1280x800 plasma:navy-orange "PNG24:$work/desk.png"
convert -size 300x200 plasma:green-white "PNG24:$work/window.png"
display -window root "$work/desk.png"
display -geometry +100+150 -borderwidth 0 -title target "$work/window.png" &
pids+=($!)
xdotool search --sync --onlyvisible --name target >/dev/null
sleep 0.5
convert "$work/desk.png" "$work/window.png" -geometry +100+150 -composite "PNG24:$work/screen.png"

# ---- Helpers

ok() { passed=$((passed + 1)); echo "ok    $1"; }
bad() { failed=$((failed + 1)); echo "FAIL  $1${2:+: $2}"; }

# wait_for SECONDS COMMAND...: until it succeeds.
wait_for() {
  local end=$((SECONDS + $1)); shift
  until "$@"; do
    [ $SECONDS -lt $end ] || return 1
    sleep 0.03
  done
}

# defaults LINE...: the settings file, with these lines more.
defaults() {
  printf '%s\n' "folder $work/shots" 'ask-save off' 'confirm-discard off' 'sound off' 'onboarded on' 'check-updates off' "$@" > "$settings"
}

has() { grep -q -- "$2" "$1" 2>/dev/null; }
# A key can only be typed at a screen that shows and has the keyboard.
is_covered() { has "$log" window-shown && [ "$(xdotool getwindowfocus getwindowname 2>/dev/null)" = Enquadre ]; }
gone() { ! kill -0 "$1" 2>/dev/null; }
ends() { wait_for 8 gone "$1"; }

# capture ARGS...: starts one and waits for its screen.
capture() {
  log=$work/capture.log
  : > "$log"
  xdotool mousemove 1000 700
  echo -n none | xclip -selection clipboard
  rm -f "$work"/shots/*
  "$app" --capture "$@" 2>"$log" &
  running=$!
  wait_for 8 is_covered || { bad "the capture screen opens"; cat "$log"; }
}

drag() {
  xdotool mousemove "$1" "$2" mousedown 1
  local i
  for i in 1 2 3 4; do
    xdotool mousemove $(($1 + ($3 - $1) * i / 4)) $(($2 + ($4 - $2) * i / 4))
    sleep 0.02
  done
  xdotool mouseup 1
  sleep 0.1
}

picture() { import -window root "$work/$1.png"; }
part() { convert "$work/screen.png" -crop "$1" +repage "PNG24:$work/expected.png"; }
# xclip gives the text it holds under any name, so this looks inside.
copied_image() {
  xclip -selection clipboard -t image/png -o > "$work/copied.png" 2>/dev/null && [ "$(head -c 4 "$work/copied.png" | tail -c 3)" = PNG ]
}
copied_text() { [ "$(xclip -selection clipboard -o 2>/dev/null)" = "$1" ]; }
saved_file() {
  saved=$(ls "$work"/shots/*.png 2>/dev/null) && identify "$saved" >/dev/null 2>&1
}

# same WHAT FILE FILE
same() {
  local count
  count=$(compare -metric AE "$2" "$3" null: 2>&1)
  if [ "$count" = 0 ]; then ok "$1"; else bad "$1" "$count pixels differ, $(identify -format %wx%h "$2")"; fi
}
# is_part FILE AREA WHAT
is_part() { part "$2"; same "$3" "$1" "$work/expected.png"; }
copies() { if wait_for 8 copied_image; then is_part "$work/copied.png" "$1" "$2"; else bad "$2" "no image on the clipboard"; fi; }
saves() { if wait_for 8 saved_file; then is_part "$saved" "$1" "$2"; else bad "$2" "no file"; fi; }
check() { local what=$1; shift; if wait_for 6 "$@"; then ok "$what"; else bad "$what"; fi; }

# ---- Capture

defaults
capture
picture first
sleep 0.4
picture capture
same 'the capture screen is whole from its first frame' "$work/first.png" "$work/capture.png"
part 800x700+110+0
convert "$work/capture.png" -crop 800x700+110+0 +repage "PNG24:$work/area.png"
same 'and shows the screen as it was' "$work/area.png" "$work/expected.png"
drag 600 100 900 300
picture selected
xdotool key ctrl+c
copies 300x200+600+100 'a dragged area is copied exactly'
echo -n other | xclip -selection clipboard
check 'the process ends when another app copies' gone "$running"

capture
xdotool mousemove 250 250
sleep 0.1
xdotool click 1
sleep 0.1
xdotool key Return
copies 300x200+100+150 'a click selects the window under the pointer'

capture
drag 600 100 900 300
xdotool key Right key Right key Down
sleep 0.1
xdotool key ctrl+c
copies 300x200+602+101 'arrow keys move the selection by a pixel'

capture
sleep 0.1
xdotool key r
sleep 0.1
xdotool key ctrl+s
saves 300x200+602+101 'R selects the last area again, and Save writes it to the folder'

capture --copy
drag 500 400 777 555
copies 277x155+500+400 'quick copy ends with the drag'

capture --save
drag 500 400 777 555
saves 277x155+500+400 'quick save ends with the drag'

capture
xdotool mousemove 777 555
sleep 0.1
xdotool key c
color=$(convert "$work/screen.png" -crop 1x1+777+555 +repage txt:- | grep -oE '#[0-9A-F]{6}')
check 'C copies the color under the pointer' copied_text "$color"

capture
xdotool key Escape
ends "$running" && wait "$running" && copied_text none && ok 'Escape cancels' || bad 'Escape cancels'
capture
xdotool click 3
ends "$running" && wait "$running" && copied_text none && ok 'a right click cancels' || bad 'a right click cancels'

defaults 'after test -s {file} && echo done, see https://example.test/1'
capture
drag 600 100 900 300
xdotool key ctrl+c
check 'the link of the after-capture command is copied' copied_text https://example.test/1

defaults 'delay 1'
rm -f "$work/capture.log"
start=$(date +%s%N)
capture
[ $((($(date +%s%N) - start) / 1000000)) -ge 1000 ] && ok 'the delay is waited out' || bad 'the delay is waited out'
sleep 0.4
picture delayed
same 'the countdown is not in the picture' "$work/delayed.png" "$work/capture.png"
xdotool key Escape
ends "$running"

# ---- Editor

defaults
capture
drag 600 100 900 300
sleep 0.3
xdotool key ctrl+e
editor() { xdotool search --onlyvisible --name '^Enquadre$' 2>/dev/null | tail -1; }
shows_editor() { gone "$running" && [ -n "$(editor)" ]; }
wait_for 8 shows_editor || bad 'Edit opens the editor'
window=$(editor)
eval "$(xdotool getwindowgeometry --shell "$window")"
xdotool windowfocus "$window"
# The image is centered on the stage at 100 %.
left=$((X + WIDTH / 2 - 150))
top=$((Y + (136 + HEIGHT) / 2 - 100))
# On a busy machine the window is there before its first picture.
shows_area() {
  picture editor
  convert "$work/editor.png" -crop "298x198+$((left + 1))+$((top + 1))" +repage "PNG24:$work/stage.png"
  part 298x198+601+101
  [ "$(compare -metric AE "$work/expected.png" "$work/stage.png" null: 2>&1)" = 0 ]
}
wait_for 8 shows_area
sleep 0.5
is_part "$work/stage.png" 298x198+601+101 'Edit opens the editor, which shows the area as it is'

# on_image X Y X Y: a drag in the pixels of the 300 by 200 image.
on_image() { drag $((left + $1)) $((top + $2)) $((left + $3)) $((top + $4)); }
key() { xdotool key "$1"; sleep 0.2; }
# Waits for a copy of this size.
has_size() { copied_image && [ "$(identify -format %wx%h "$work/copied.png")" = "$1" ]; }
# is_same AREA AREA WHAT: this area of the copy is that area of the screen.
is_same() {
  convert "$work/copied.png" -crop "$1" +repage "PNG24:$work/area.png"
  is_part "$work/area.png" "$2" "$3"
}
reds() { convert "$1" -fill black +opaque '#ff3b30' -fill white -opaque '#ff3b30' -format '%[fx:w*h*mean]' info:; }

key 4
on_image 30 60 100 100
key 5
on_image 160 40 260 140
picture drawn
key ctrl+c
check 'the editor copies the whole image' has_size 300x200
both=$(reds "$work/copied.png")
key ctrl+z
echo -n none | xclip -selection clipboard
key ctrl+c
check 'the editor copies again after an undo' has_size 300x200
one=$(reds "$work/copied.png")
[ "${both%.*}" -gt $((${one%.*} + 1000)) ] && [ "${one%.*}" -gt 100 ] && ok 'the arrow and the rectangle are drawn' || bad 'the arrow and the rectangle are drawn' "$both and $one red pixels"
is_same 150x200+150+0 150x200+750+100 'undo leaves no trace of the rectangle'

key 8
on_image 299 199 250 150
key Return
sleep 0.3
picture cropped
key ctrl+c
cropped() { copied_image && read -r w h < <(identify -format '%w %h\n' "$work/copied.png") && [ "$w" -lt 260 ] && [ "$h" -lt 160 ] && [ "$w" -gt 240 ]; }
if wait_for 8 cropped; then is_same 100x140+140+0 100x140+740+100 "the crop keeps the pixels in it (${w}x$h)"; else bad 'crop'; fi

key 9
sleep 0.5
picture framed
rm -f "$work"/shots/*
key ctrl+s
if wait_for 8 saved_file && [ "$(identify -format %wx%h "$saved")" = "$((w + 48))x$((h + 48))" ]; then
  cp "$saved" "$work/copied.png"
  is_same 100x120+164+34 100x120+740+110 'the saved frame has the image in its middle'
else
  bad 'the saved frame has the image in its middle' "$(identify "$work"/shots/* 2>&1)"
fi
xdotool mousemove $((X + WIDTH - 23)) $((Y + 26)) click 1
closed() { [ -z "$(editor)" ]; }
check 'the editor closes' closed
# Another part of the program takes the copy over once the window is gone.
sleep 0.5
check 'its copy outlives the window' copied_image
echo -n other | xclip -selection clipboard

# ---- Tray and settings

defaults 'after echo https://example.test/tray'
start_tray() {
  log=$work/tray.log
  : > "$log"
  "$app" 2>"$log" &
  tray=$!
  wait_for 8 has "$log" tray-ready || bad 'the tray starts'
}
start_tray
"$app" 2>/dev/null &
second=$!
ends "$second" && ! gone "$tray" && ok 'a second tray leaves at once' || bad 'a second tray leaves at once'

xdotool mousemove 1000 700
xdotool key ctrl+shift+F9
check 'the shortcut opens the capture screen' is_covered
drag 600 100 900 300
xdotool key ctrl+c
check 'the tray copies and runs the command' copied_text https://example.test/tray
closed_screen() { ! xdotool search --onlyvisible --name '^Enquadre$' >/dev/null 2>&1; }
wait_for 8 closed_screen

kill "$tray"
ends "$tray"
defaults
sed -i '/^onboarded/d' "$settings"
start_tray
opened() { [ -n "$(editor)" ]; }
check 'the first start shows the welcome window' opened
sleep 0.6
picture welcome
window=$(editor)
eval "$(xdotool getwindowgeometry --shell "$window")"
xdotool windowfocus "$window"
# at X Y: a click there in the window.
at() { xdotool mousemove $((X + $1)) $((Y + $2)); sleep 0.05; xdotool click 1; sleep 0.2; }
autostart=$work/.config/autostart/enquadre.desktop
starts_here() { grep -qxF "Exec=\"$app\"" "$autostart"; }
check 'the first start turns on Start at login' starts_here
at 360 125
no_autostart() { [ ! -e "$autostart" ]; }
check 'its switch turns Start at login off again' no_autostart

at 285 85
xdotool key ctrl+alt+k
check 'pressed keys become the capture shortcut' has "$settings" '^hotkey .*K'
at 343 197
no_window() { ! opened; }
check 'Done closes the window' no_window
sleep 0.3
: > "$log"
xdotool mousemove 1000 700 key ctrl+shift+F9
sleep 0.7
has "$log" hotkey-received && bad 'the tray lets go of the old shortcut' || ok 'the tray lets go of the old shortcut'
xdotool key ctrl+alt+k
check 'the tray takes the new shortcut without a restart' is_covered
xdotool key Escape
wait_for 8 no_window

"$app" --settings 2>/dev/null &
running=$!
settings_window() { xdotool search --onlyvisible --name '^Enquadre settings$' 2>/dev/null; }
wait_for 8 settings_window >/dev/null
window=$(settings_window)
eval "$(xdotool getwindowgeometry --shell "$window")"
xdotool windowfocus "$window"
sleep 0.6
picture settings
at 852 61
check 'a switch in Settings is saved at once' has "$settings" '^ask-save on'
at 409 130
check 'so is a step of the delay' has "$settings" '^delay 1'
at 343 130
check 'and a step back' has "$settings" '^delay 0'
at 700 215
xdotool type --delay 20 'echo https://example.test/typed'
check 'and the after-capture command as it is typed' has "$settings" '^after echo https://example.test/typed$'
xdotool windowclose "$window" 2>/dev/null
kill "$running" 2>/dev/null
ends "$running"
: > "$log"
xdotool mousemove 1000 700 key ctrl+alt+k
wait_for 8 is_covered
drag 600 100 900 300
xdotool key ctrl+c
check 'the next capture of the running tray uses what was saved' copied_text https://example.test/typed

echo
echo "$passed passed, $failed failed in $SECONDS s"
[ "$failed" -eq 0 ]
