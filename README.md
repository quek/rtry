# rtry - Try-Code IME

Try-Code (T-Code拡張3打鍵入力方式) の IME。Rust で実装。Windows 版 (TSF) と Linux 版 (Fcitx5) があります。

## Windows: ビルド

```
cargo build --release
```

ビルド成果物: `target\release\rtry_tsf.dll`（IME 本体）、`target\release\rtry-config.exe`（設定画面）

## Windows: インストール

管理者権限で `install.bat` を実行します。DLL・データファイルが `C:\Program Files\rtry\` にコピーされ、DLL登録まで行われます。

初回インストール後、IMEを有効化してください:

1. 設定 → 時刻と言語 → 言語と地域
2. 日本語 → 言語オプション → キーボードの追加
3. 「Try-Code」を選択

`Win + Space` でIMEを切り替えられます。

## Windows: アンインストール

管理者権限で `uninstall.bat` を実行します。DLL登録解除とDLL削除が行われます。

設定ファイルが不要な場合は手動で削除してください:

```cmd
rmdir /s %ProgramData%\rtry
```

IMEの無効化:

1. 設定 → 時刻と言語 → 言語と地域
2. 日本語 → 言語オプション
3. 「Try-Code」の横の「...」→ 削除

## Linux (Fcitx5)

Fcitx5 のアドオン版が `crates/rtry-fcitx5` にあります(Fcitx5 5.1 以降)。オン/オフの切り替えと候補ウィンドウは Fcitx5 の機能を使います。

### NixOS

このリポジトリの flake がパッケージ `fcitx5-rtry` を提供します。Fcitx5 のアドオンは本体と同じ nixpkgs でビルドする必要があるので、`follows` を指定します。

```nix
# flake.nix
inputs.rtry = {
  url = "github:quek/rtry";
  inputs.nixpkgs.follows = "nixpkgs";
};

# configuration.nix (specialArgs で inputs を渡している場合)
i18n.inputMethod.fcitx5.addons = [
  inputs.rtry.packages.${pkgs.stdenv.hostPlatform.system}.default
];
# 入力メソッドの一覧に追加する（番号は既存の設定に合わせる）
i18n.inputMethod.fcitx5.settings.inputMethod."Groups/0/Items/2".Name = "rtry";
```

テーブルと辞書はパッケージ内(`share/fcitx5/rtry/`)から読むので、`fcitx5.ignoreUserConfig = true` でも動きます。

### NixOS 以外

Rust、C++20 コンパイラ、pkg-config、Fcitx5 の開発用ファイルが必要です。

```
cargo build --release -p rtry-fcitx5
sudo sh crates/rtry-fcitx5/install.sh target/release/librtry_fcitx5.so /usr
```

`install.sh` は `<インストール先>/lib/fcitx5` と `<インストール先>/share/fcitx5` に置きます。アドオンの置き場所が違うディストリビューション(`lib64` など)では調整してください(NixOS 以外では動作を確認していません)。

### 開発

```
nix develop                                   # ビルドに必要なものが揃ったシェル
cargo test -p rtry-core -p rtry-fcitx5        # 単体テスト
nix build                                     # ビルド + 実際の Fcitx5 にロードする結合テスト
```

### Windows 版との違い

入力の操作(直接入力・交ぜ書き変換・ストロークヘルプ)は Windows 版と同じです(状態管理を共有しています)。違うのは次の点です。

- オン/オフの切り替えと候補ウィンドウは Fcitx5 のものを使います。
- ストロークヘルプは候補ウィンドウの位置に出て、次の入力まで表示します(Windows 版は 5 秒でも消えます)。
- 設定画面はありません。`config.json` を `share/fcitx5/rtry/` に置くと読み込みます(無ければ既定値。変えたい項目だけ書けば足ります)。

## 使い方

Try-Code は2打鍵/3打鍵で直接漢字を入力する方式です。

- **2打鍵入力**: 2つのキーを順に打つと漢字が確定入力されます
- **3打鍵入力**: Space → キー1 → キー2 で拡張テーブルの漢字を入力
- **Space + Space**: スペースを入力
- **キー + Space**: そのキーをそのまま出力 (英字入力)
- **配列にないキー**(40 キー・プレフィックスキー・Space 以外。Enter や矢印も同じ): 打鍵の途中なら 1 打鍵目を取り消して、そのキーをアプリに渡す
- **IME オン/オフ**: Windows は Alt+` または 半角/全角キー。Linux は Fcitx5 の切り替えキー

### 交ぜ書き変換

T-Codeストロークで直接入力できない漢字を、読みから変換します(前置型)。

1. `fj` を押す → 読みの入力を開始(未確定文字列に `△` が出る)
2. 読みを入力(例: `△きしゃ`)。直接入力した漢字を混ぜられ、活用語は活用形のまま打ちます(例: 「あきらめない」→「諦めない」)
3. `Space` で変換 → 候補ウィンドウが表示される。候補が無ければ読みの入力のまま。読みの入力中は Space が 3 打鍵入力のプレフィックスにならないので、3 打鍵の文字は読みに使えません

読みの全体が変換の対象です(読みの長さの変更はありません)。

読みの入力中のキー操作:

- **BackSpace**: 1 文字削除(読みが空なら読みの入力をやめる)
- **Enter**: 読みのまま確定
- **Escape** / `66`: 中止(読みを捨てる)
- それ以外のキー(矢印など): 読みのまま確定して、そのキーをアプリに渡す

候補の選択中のキー操作:

- **Space** / **↓**: 次の候補、**Shift-Space** / **↑**: 前の候補
- **PageDown** / **PageUp**: 次/前のページ
- **a〜;（3段目キー）**: ショートカットで候補を選択して確定
- **Enter**: 現在の候補で確定
- **Escape** / **BackSpace**: 読みの入力に戻る
- それ以外のキー: 現在の候補で確定して、そのキーを通常どおり処理

### ストロークヘルプ

文字のストローク（打鍵手順）を表示します。次の入力で消えます。

- `55`（キー5を2回）: カーソル直前の文字の打ち方を表示。読みの入力中は読みの最後の文字、アプリから取得できないとき(端末など)は最後に入力した文字が対象
- `44`（キー4を2回）: 直前のストロークヘルプを再表示
- 交ぜ書き変換で確定した文字の打ち方も表示します

## 注意事項

- DLLの再ビルド前に `regsvr32 /u` で登録解除するか、IMEを使用中のアプリを閉じてください
- 登録・解除は管理者権限が必要です

## トラブルシューティング

### Chrome / Edge でだけ IME がオンにならない（ESET）

ESET の「すべてのブラウザーを保護」（セーフバンキングとブラウジング）が有効だと、ブラウザーに `rtry_tsf.dll` がロードされず、IME がオンになりません。ESET の許可リストに DLL を追加すると、保護を有効にしたまま使えます（ESET Smart Security Premium 20 で確認）。

1. ESET のメイン画面で `F5` を押して詳細設定を開く
2. 保護 → ブラウザーの保護 → ブラウザーの保護許可リスト → 編集
3. 「追加」で `C:\Program Files\rtry\rtry_tsf.dll` を指定
4. ブラウザーを再起動

「すべてのブラウザーを保護」や「キーボード保護」をオフにする必要はありません。ブロックされたファイルは ESET の ログファイル → ブラウザーの保護 に記録され、そこから右クリックで許可リストに追加することもできます。

### 設定画面が開かない

`C:\Program Files\rtry\rtry-config.exe` があるか確認してください。無い場合は `cargo build --release`（`-p rtry-tsf` を付けない）でビルドし直し、`install.bat` を実行します。起動に失敗した場合は `%TEMP%\rtry_debug.log` に `launch_config: ShellExecuteW failed` が記録されます。
