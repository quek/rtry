#!/bin/sh
# 実際の Fcitx5 にアドオンをロードして動作を確認する（画面は不要）。
# 使い方: run.sh <install.sh のインストール先>
# 必要なもの: $CXX、pkg-config、Fcitx5 の開発用ファイル（nix develop で揃う）
set -eu
prefix=$1
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# shellcheck disable=SC2046
${CXX:-c++} -std=c++20 "$here/addon_test.cpp" -o "$work/addon_test" \
    $(pkg-config --cflags --libs Fcitx5Core Fcitx5Module)
"$work/addon_test" "$prefix" "$here/data"
