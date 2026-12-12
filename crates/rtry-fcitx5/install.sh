#!/bin/sh
# アドオン本体・アドオン定義・データを Fcitx5 の探索パスに配置する。
# 使い方: install.sh <librtry_fcitx5.so> <インストール先 (例: /usr)>
#
# データは StandardPaths の PkgData (share/fcitx5) に置くので、
# ユーザー設定を無視する構成でも Fcitx5 から見つかる。
set -eu
lib=$1
prefix=$2
root=$(cd "$(dirname "$0")/../.." && pwd)

install -Dm755 "$lib" "$prefix/lib/fcitx5/rtry.so"
install -Dm644 "$root/crates/rtry-fcitx5/data/rtry-addon.conf" "$prefix/share/fcitx5/addon/rtry.conf"
install -Dm644 "$root/crates/rtry-fcitx5/data/rtry.conf" "$prefix/share/fcitx5/inputmethod/rtry.conf"
install -Dm644 -t "$prefix/share/fcitx5/rtry" "$root/data/try.tbl" "$root/data/mazegaki.dic"
