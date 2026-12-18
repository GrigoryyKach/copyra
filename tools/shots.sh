#!/bin/sh
# Renders the screenshots of the window itself (no screen capture, no input) on a hidden desktop, from demo data.
# Needs a build with `--features selftest` (the helper that creates the hidden desktop).
#   tools/shots.sh <exe> <out dir>
EXE="$1"; OUT="$2"; mkdir -p "$OUT"
TMP="$(mktemp -d)"
shot() { # name lang theme [VAR=value ...]
  name="$1"; lang="$2"; theme="$3"; shift 3
  rm -rf "$TMP/d"; mkdir -p "$TMP/d"
  env COPYRA_DATA_DIR="$(cygpath -w "$TMP/d")" COPYRA_SHOT="$(cygpath -w "$OUT/$name-$theme-$lang.png")" COPYRA_LANG=$lang COPYRA_THEME=$theme "$@" \
    "$EXE" --on-desktop shots --window --demo >/dev/null
}
for theme in dark light; do for lang in en ru uk; do
  shot history $lang $theme
  shot settings $lang $theme COPYRA_VIEW=settings
  shot settings-bottom $lang $theme COPYRA_VIEW=settings COPYRA_SCROLL=bottom
  shot settings-middle $lang $theme COPYRA_VIEW=settings COPYRA_SCROLL=middle
done; done
for combo in "dark en" "light ru" "dark uk"; do set -- $combo; theme=$1; lang=$2
  shot search $lang $theme COPYRA_QUERY=e
  shot saved $lang $theme COPYRA_TAB=saved
  shot save-dialog $lang $theme COPYRA_DIALOG=save
  shot first-run $lang $theme COPYRA_FIRST_RUN=1
  shot empty $lang $theme COPYRA_EMPTY=1
  shot paused $lang $theme COPYRA_PAUSED=1
  shot limit-dialog $lang $theme COPYRA_VIEW=settings COPYRA_SCROLL=middle COPYRA_DIALOG=limit
  shot clear-dialog $lang $theme COPYRA_VIEW=settings COPYRA_SCROLL=middle COPYRA_DIALOG=clear
  shot folder-delete $lang $theme COPYRA_TAB=saved COPYRA_DIALOG=folder_delete
done
rm -rf "$TMP"
