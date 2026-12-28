#!/usr/bin/env bash
# Packages the release binary as enquadre-<version>-linux-<arch>.tar.xz, .AppImage and .flatpak,
# all from the same staged files, after `cargo build -p enquadre --profile dist`.
#   packaging/linux/package.sh <version> <amd64|arm64> [tar.xz|AppImage|flatpak]...
# The tarball needs xz 5.4+, the AppImage curl, the Flatpak flatpak with
# org.freedesktop.Platform//25.08. desktop-file-validate and appstreamcli check the metadata if they
# are installed. Set ENQUADRE_APP_ID as in the build; ENQUADRE_WEBSITE_URL and ENQUADRE_REPOSITORY_URL
# go into the metadata.
set -euo pipefail
version=$1 label=$2
shift 2
formats=" ${*:-tar.xz AppImage flatpak} "
root=$(cd "$(dirname "$0")/../.." && pwd)
app_id=${ENQUADRE_APP_ID:-local.enquadre.Enquadre}
runtime=org.freedesktop.Platform
runtime_branch=25.08
# Pinned AppImage tools, checked by SHA-256.
appimagetool_version=1.9.1
appimage_runtime_version=20251108
host=$(uname -m)
case "$host" in
  x86_64) tool_sha=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 ;;
  aarch64) tool_sha=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158 ;;
  *) echo "Unsupported packaging host: $host" >&2; exit 1 ;;
esac
case "$label" in
  amd64)
    arch=x86_64
    filter=--x86
    runtime_sha=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
  arm64)
    arch=aarch64
    filter=--arm64
    runtime_sha=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444
    ;;
  *) echo "Unsupported package architecture: $label" >&2; exit 1 ;;
esac
binary=$root/target/dist/Enquadre
if [[ $host != "$arch" ]]; then
  binary=$root/target/$arch-unknown-linux-gnu/dist/Enquadre
fi

if ! grep -qaF "$app_id" "$binary"; then
  echo "$binary was built with another ENQUADRE_APP_ID than $app_id" >&2; exit 1
fi

name=enquadre-$version-linux-$label
temp=$(mktemp -d)
trap 'rm -r "$temp"' EXIT
out=$temp/out
mkdir "$out"

# Stage: the binary, its license, and the desktop entry, icon and AppStream data under share/.
stage=$temp/$name
install -Dm755 "$binary" "$stage/Enquadre"
install -Dm644 "$root/LICENSE" "$stage/LICENSE"
mkdir -p "$stage/share/applications" "$stage/share/metainfo"
# Lines about an address that isn't set are left out.
fill=(-e "s|@APP_ID@|$app_id|g")
for url in ENQUADRE_WEBSITE_URL ENQUADRE_REPOSITORY_URL; do
  if [[ -n ${!url:-} ]]; then fill+=(-e "s|@${url#ENQUADRE_}@|${!url}|g"); else fill+=(-e "/@${url#ENQUADRE_}@/d"); fi
done
sed "${fill[@]}" "$root/packaging/linux/enquadre.desktop" > "$stage/share/applications/$app_id.desktop"
sed "${fill[@]}" "$root/packaging/linux/enquadre.metainfo.xml" > "$stage/share/metainfo/$app_id.metainfo.xml"
install -Dm644 "$root/assets/logo/enquadre-256.png" "$stage/share/icons/hicolor/256x256/apps/$app_id.png"
check() {
  if command -v "$1" > /dev/null; then "$@"; else echo "$1 is not installed: metadata not checked" >&2; fi
}
check desktop-file-validate "$stage/share/applications/$app_id.desktop"
check appstreamcli validate --no-net "$stage/share/metainfo/$app_id.metainfo.xml"

if [[ $formats == *" tar.xz "* ]]; then
  tar --owner=0 --group=0 -cf - -C "$temp" "$name" | xz -T1 "$filter" --lzma2=preset=9e,dict=16MiB > "$out/$name.tar.xz"
fi

if [[ $formats == *" AppImage "* ]]; then
  download() {
    curl --fail --location --silent --show-error "$1" --output "$2"
    printf '%s  %s\n' "$3" "$2" | sha256sum --check
  }
  cd "$temp"
  download "https://github.com/AppImage/appimagetool/releases/download/$appimagetool_version/appimagetool-$host.AppImage" appimagetool "$tool_sha"
  download "https://github.com/AppImage/type2-runtime/releases/download/$appimage_runtime_version/runtime-$arch" appimage-runtime "$runtime_sha"
  chmod +x appimagetool
  appdir=Enquadre.AppDir
  mkdir -p "$appdir/usr"
  cp "$stage/Enquadre" "$stage/LICENSE" "$appdir/"
  cp -a "$stage/share" "$appdir/usr/"
  ln -s Enquadre "$appdir/AppRun"
  ln -s "usr/share/applications/$app_id.desktop" "$appdir/$app_id.desktop"
  ln -s "usr/share/icons/hicolor/256x256/apps/$app_id.png" "$appdir/$app_id.png"
  ln -s "$app_id.png" "$appdir/.DirIcon"
  # AppStream was validated above; appimagetool only recognizes the older .appdata.xml name.
  # Keep fast Zstandard reads when the AppImage runs. Spend more time compressing at release.
  ARCH=$arch APPIMAGE_EXTRACT_AND_RUN=1 ./appimagetool --no-appstream --comp zstd \
    --mksquashfs-opt=-b --mksquashfs-opt=1M \
    --mksquashfs-opt=-Xcompression-level --mksquashfs-opt=19 \
    --runtime-file appimage-runtime "$appdir" "$out/$name.AppImage"
fi

if [[ $formats == *" flatpak "* ]]; then
  cd "$temp"
  # The binary is already built, so the platform serves as both SDK and runtime. Permissions:
  # the tray (StatusNotifierItem), notifications, Show in folder, the screenshot portal through
  # Wayland and X11, Start at login (autostart), and saving to Pictures.
  flatpak build-init --arch="$arch" flatpak-app "$app_id" "$runtime" "$runtime" "$runtime_branch"
  install -Dm755 "$stage/Enquadre" flatpak-app/files/bin/Enquadre
  cp -a "$stage/share/." flatpak-app/files/share/
  install -Dm644 "$stage/LICENSE" "flatpak-app/files/share/licenses/$app_id/LICENSE"
  flatpak build-finish --command=Enquadre --share=ipc --socket=wayland --socket=fallback-x11 --socket=pulseaudio --device=dri \
    --talk-name=org.kde.StatusNotifierWatcher --talk-name=org.freedesktop.Notifications \
    --talk-name=org.freedesktop.FileManager1 --filesystem=xdg-pictures \
    --filesystem=xdg-config/autostart:create flatpak-app
  flatpak build-export flatpak-repo flatpak-app stable
  flatpak build-bundle --arch="$arch" --runtime-repo=https://flathub.org/repo/flathub.flatpakrepo \
    flatpak-repo "$out/$name.flatpak" "$app_id" stable
fi

mkdir -p "$root/dist/linux"
mv "$out/$name."* "$root/dist/linux/"
ls -l "$root/dist/linux/$name."*
