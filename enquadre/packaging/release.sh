#!/usr/bin/env bash
# Finishes a release: writes SHA256SUMS.txt for the packages in a folder, signs it for in-app updates
# and writes their latest.json, the file to put at the build's ENQUADRE_UPDATE_URL. Fills in the
# Homebrew cask and the Scoop manifest where their packages are there.
#   ENQUADRE_REPOSITORY_URL=<url> packaging/release.sh <version> <folder>
# Set MINISIGN_KEY to a minisign secret key file to sign. The matching public key is the build's
# ENQUADRE_UPDATE_PUBKEY. ENQUADRE_WEBSITE_URL defaults to the repository, ENQUADRE_RELEASES_URL to its
# releases. Needs python3 and, to sign, minisign.
set -euo pipefail
version=$1 folder=$2
repository=${ENQUADRE_REPOSITORY_URL:?set it to where the releases are, such as https://github.com/<owner>/<name>}
website=${ENQUADRE_WEBSITE_URL:-$repository}
releases=${ENQUADRE_RELEASES_URL:-$repository/releases}
here=$(cd "$(dirname "$0")" && pwd)
cd "$folder"

shopt -s nullglob
packages=("enquadre-$version-"*)
if [[ ${#packages[@]} == 0 ]]; then
  echo "No packages of version $version in $folder" >&2; exit 1
fi
rm -f SHA256SUMS.txt.minisig
sha256sum "${packages[@]}" > SHA256SUMS.txt

if [[ -n ${MINISIGN_KEY:-} ]]; then
  # The comment ties the signature to this version, so an old release can't pass for a new one.
  minisign -S -s "$MINISIGN_KEY" -m SHA256SUMS.txt -t "enquadre-release:v$version" -x SHA256SUMS.txt.minisig
fi

python3 -I - "$version" "$releases" "${packages[@]}" > latest.json <<'PYTHON'
import json, os, sys

version, releases, *packages = sys.argv[1:]
release = {
    "tag_name": f"v{version}",
    "html_url": f"{releases}/tag/v{version}",
    "assets": {name: {"url": f"{releases}/download/v{version}/{name}", "size": os.path.getsize(name)} for name in packages},
}
# Without a signature, updates open the release page.
if os.path.exists("SHA256SUMS.txt.minisig"):
    release["sha256sums"] = open("SHA256SUMS.txt").read()
    release["sha256sums_sig"] = open("SHA256SUMS.txt.minisig").read()
json.dump(release, sys.stdout, indent=2)
print()
PYTHON

# fill <template> <output> <placeholder> <package>...
fill() {
  local template=$here/$1 output=$2
  shift 2
  local edits=(-e "s|@VERSION@|$version|g" -e "s|@REPOSITORY_URL@|$repository|g" -e "s|@WEBSITE_URL@|$website|g")
  while [[ $# -gt 0 ]]; do
    [[ -f $2 ]] || { echo "No $2: skipping $output" >&2; return 0; }
    edits+=(-e "s|@$1@|$(sha256sum "$2" | cut -d ' ' -f 1)|g")
    shift 2
  done
  sed "${edits[@]}" "$template" > "$output"
}
fill homebrew/enquadre.rb.template enquadre.rb \
  SHA256_MACOS_ARM64 "enquadre-$version-macos-arm64.dmg" SHA256_MACOS_X64 "enquadre-$version-macos-x64.dmg"
fill scoop/enquadre.json.template enquadre.json \
  SHA256_WINDOWS_X64 "enquadre-$version-windows-x64-portable.zip" SHA256_WINDOWS_ARM64 "enquadre-$version-windows-arm64-portable.zip"
ls -l
