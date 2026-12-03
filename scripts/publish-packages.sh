#!/usr/bin/env bash
# Publish the official .gko packages built by build-packages.sh (CI, main).
#
#   scripts/publish-packages.sh <store-dir> <signing-public-key>
#
# <store-dir>/packages holds the .gko files and index.json. They go to:
#   * the rolling "packages" release (downloads), and
#   * the "store" branch, a browsable folder that is also the marketplace
#     the app reads: https://raw.githubusercontent.com/<repo>/store/index.json
# Needs GH_TOKEN, GITHUB_REPOSITORY and GITHUB_SHA.
set -euo pipefail
STORE="$1"
PUB="$2"
cd "$STORE"
cp packages/index.json index.json

NOTES="Official Gecko .gko packages from main (${GITHUB_SHA::7}), signed by key ${PUB}.
Install them from the Store in the app, or download a .gko here."
if gh release view packages --repo "$GITHUB_REPOSITORY" > /dev/null 2>&1; then
  gh release edit packages --repo "$GITHUB_REPOSITORY" --notes "$NOTES"
  for a in $(gh release view packages --repo "$GITHUB_REPOSITORY" --json assets -q '.assets[].name'); do
    gh release delete-asset packages "$a" --repo "$GITHUB_REPOSITORY" -y
  done
else
  gh release create packages --repo "$GITHUB_REPOSITORY" --prerelease --title "Gecko packages" --notes "$NOTES" --target "$GITHUB_SHA"
fi
gh release upload packages packages/* --repo "$GITHUB_REPOSITORY" --clobber

{
  echo "# Gecko packages"
  echo
  echo "Official \`.gko\` extensions for Gecko, built from \`main\` at ${GITHUB_SHA::7}."
  echo "Install them from **Store** in the app, or download a file below."
  echo
  echo "Signed by \`${PUB}\`."
  echo
  echo "| Package | Version | File |"
  echo "| --- | --- | --- |"
  python3 - <<'PY'
import json
for p in json.load(open("index.json"))["packages"]:
    print(f"| {p['name']} (`{p['id']}`) | {p['version']} | [{p['file']}](packages/{p['file']}) |")
PY
  echo
  echo "This branch is rewritten by CI on every build of main."
} > README.md

rm -rf .git
git init -q -b store
git add -A
git -c user.name=GhostKrampus -c user.email=302671401+GhostKrampus@users.noreply.github.com \
  commit -q -m "Packages from ${GITHUB_SHA::7}"
git push -q --force "https://x-access-token:${GH_TOKEN}@github.com/${GITHUB_REPOSITORY}.git" store
echo "published $(ls packages/*.gko | wc -l) packages"
