# rtry - Try-Code IME (Windows / Linux)

T-Code を拡張した Try-Code の IME。Rust で実装。Windows 版は TSF (Text Services Framework)、Linux 版は Fcitx5。

## ビルド・インストール (Windows)

```
cargo build --release   # rtry_tsf.dll と rtry-config.exe の両方（-p rtry-tsf だけだと設定画面が入らない）
uninstall.bat   # DLL 登録解除・削除（管理者権限）
install.bat     # DLL・データを C:\Program Files\rtry\ にコピー＆登録（管理者権限）
```

### DLL ロック問題
- ビルド前に `uninstall.bat` を実行し、IME を使用中のアプリを全て閉じる
- `tasklist /m rtry_tsf.dll` でロックしているプロセスを特定
- **別のパスにビルドするな**。ロックしているプロセスを特定して解消すること

## 開発ルール

### コミット
- コミットメッセージは日本語で書く

### コーディング
- KISS・DRY
- edition 2024、最新の crate バージョン
- コードを書いたら都度レビュー・リファクタリング

### 調査・デバッグ
- **推測でコードを書くな**。まずコードを読んで原因を追ってから修正する
- **推測で発言するな**。「〜のはず」「〜とは無関係」等の断定はログやコードで検証してから述べる
- **安易な解決策を採用するな**。類似プロダクトの実装やベストプラクティスを調べてから実装する
- **デバッグは上流から下流へ**: 関数が呼ばれているか → 引数は正しいか → ロジックは正しいか
- **前提を検証してから実装する**: 「呼ばれるはず」等の前提はログで検証してから次に進む
- **デバッグログは自分で読め**: `$TEMP/rtry_debug.log` を確認してから報告する。ユーザーに確認を委ねるな
- 「可能性がある」ではなく、確実に原因を特定してから修正する
- windows crate の API は `~/.cargo/registry/src/` 内のソースを grep して確認する

## 重要な罠

### Windows パス権限
- `C:\Program Files\` は管理者権限でしか書き込めない。バイナリとデフォルトデータの配置先
- 設定ファイル (config.json) は `%ProgramData%\rtry\` に置く。`install.bat` が Users グループに変更権限を付与しているので、rtry-config は管理者権限なしで保存できる
- ログは `%TEMP%\rtry_debug.log` に置く（AppContainer からも書き込み可）
- **`%APPDATA%` は使うな**: MSIX パッケージ (Claude Desktop App 等) では `%LOCALAPPDATA%\Packages\<PFN>\LocalCache\Roaming\` に仮想化されてプロセスごとに別実体になる。`SHGetKnownFolderPath` の `KF_FLAG_NO_PACKAGE_REDIRECTION` でも回避できない（パス取得 API のリダイレクトしか防げず、ファイルアクセスは別機構で再仮想化される）
- ProgramData は Microsoft 仕様で MSIX/UWP のファイル仮想化対象外なので、AppContainer 含む全プロセスから同一実体として見える
- 修正案を出す前にファイルの書き込み先が適切か（権限の制約・MSIX 仮想化）を検証する

### Edition 2024
- `ManuallyDrop` union フィールドへの書き込みに `(*field)` が必要
- `#[unsafe(no_mangle)]` が必要
- `unsafe fn` 本体内でも `unsafe {}` ブロックが必要

### windows crate 0.62
- COM メソッドの引数型は `Ref<'_, T>`（`Option<&T>` ではない）
- `RequestEditSession` は 3 引数（4 ではない）
- `ITfComposition::EndComposition` は `ec: u32` 引数が必要
- `TF_ANCHOR_END` が正しい定数名（`TfAnchor_TF_ANCHOR_END` ではない）
- VARIANT の読み書きは信頼性が低い。内部フラグ（`RefCell<bool>`）の方が確実

## Fcitx5 版 (Linux)

`crates/rtry-fcitx5`。Fcitx5 のアドオンは C++ のクラス継承が必須なので、C++ は薄い層 (`src/addon.cpp`) だけにして、ロジックは Rust に置く。

```
nix develop -c cargo test -p rtry-core -p rtry-fcitx5   # 単体テスト（cargo は PATH に無いので nix develop 経由）
nix build                                               # ビルド + 実際の Fcitx5 にロードする結合テスト
```

- 構成: `rtry-core::session::Session`（状態管理。Windows 版と共通）← `src/lib.rs`（C API、キーの変換）← `src/rtry.h` ← `src/addon.cpp`（Fcitx5 への反映だけ）
- 結合テスト: `tests/addon_test.cpp` を `tests/run.sh <インストール先>` で実行する。Fcitx5 付属のテスト用フロントエンドを使うので画面は不要
- ワークスペースの `default-members` から外してある。Linux では必ず `-p rtry-fcitx5`（または `-p rtry-core`）を付ける。`rtry-tsf` / `rtry-config` は Linux ではビルドできない（型検査は Windows ターゲットを指定すればできる。下の「Windows 版 (TSF) の反映」を参照）
- flake は git が追跡しているファイルしか見ない。新しいファイルは `git add` してから `nix build` する
- **C++ のシンボルは cdylib から公開されない**: Fcitx5 が探す `fcitx_addon_factory_instance_rtry` は Rust 側で定義して C++ の関数に転送する
- **リンク順**: `build.rs` は C++ をコンパイルした後に Fcitx5 のライブラリを指定する（逆だと `--as-needed` で依存が落ちる）
- データ (`try.tbl`, `mazegaki.dic`, 任意で `config.json`) は Fcitx5 の `StandardPaths` の `PkgData` (`share/fcitx5/rtry/`) から読む。アドオン定義と同じ探索経路なので、`ignoreUserConfig` でも見つかる
- Fcitx5 の API はインストール済みのヘッダ（`pkg-config --cflags Fcitx5Core` の場所）と、`nix build nixpkgs#fcitx5.src` で取れるソースで確認する
- オン/オフの切り替えと候補ウィンドウは Fcitx5 の機能を使う（アドオン側で持たない）

## 入力の状態管理（Windows 版・Fcitx5 版で共通）

`rtry-core::session::Session` が打鍵・交ぜ書き変換・ストロークヘルプの状態を持つ。フロントエンドはキーを `session::Key` に変換して `handle_key` に渡し、結果（確定文字列・未確定文字列・候補一覧・ヘルプ）を画面に反映するだけにする。**操作感を変える修正は Session に入れる**（片方のフロントエンドだけに入れない）。

- 打鍵になるのは配列の 40 キー・プレフィックスキー・Space だけ。それ以外の文字キーは Enter や矢印と同じ扱い（打鍵の途中なら取り消し、読みの入力中なら読みを確定して、アプリに渡す）。`Session::dispatch_key` の 1 か所で振り分けているので、フロントエンドのキー変換の違いに左右されない

### 前置型交ぜ書き変換
- `fj` → 読み（未確定文字列 `△よみ`）→ `Space` で変換。tc2 と漢直Win の前置型に合わせている
- 読みの入力中の Space は、プレフィックスキーが Space でも 3 ストローク入力より変換を優先する（`Session::handle_char`）。打鍵の途中なら「キー + Space」（そのキーの文字）のまま
- 読みは全長固定で `MazegakiDictionary::find_whole_match` を使う（末尾だけの一致や読み長さ変更は無い）
- 候補は確定せずに打たせる（打ち方を憶えるため）。候補一覧の行に 1 字ごとのキー列を出し（`記者 yi ir`。3 ストロークのプレフィックスの Space は `␣`）、打った字と合う候補が 1 つになり、それを打ち終えたら確定する（打ち終えた候補があっても、ほかに合う候補が残っていれば待つ。「簡單」の「單」のように打ち方の無い字があると短く打ち終えるため）。打っている途中も候補一覧（並び・表示・ページ）は変えない（見ている打ち方の位置が動かないように）。ラベルでの選択・クリックでの確定・Space での候補送りは無い（Space は 3 ストローク入力のプレフィックス）
  - 読みと共通する前後の部分と、打ち方の無い字（辞書の候補の 7% に含まれる。人名用漢字など）は打たない。打つ字が残っていない候補だけ Enter で確定できる。未確定文字列と Enter の対象は `Selection::current` の 1 か所で決める: ↑↓ などで選んだ候補（↑↓ は打った字と合わない候補を飛ばし、打って合わなくなったら選択を解く）、選んでいなければ打ち終えた最初の候補か打った字と合う最初の候補。何も打たず選んでもいなければ無し（読みを出し、Enter では確定しない）。選択は選ぶまで強調表示しない
  - 確定した候補の打ち方は `44`（直前のヘルプの再表示）で出せる
  - 候補の選択中に配列外のキーを押したり、Fcitx5 で入力メソッドを切り替えたりしたとき（`Session::commit_preedit`）は、候補ではなく読みを確定する。Windows 版の IME オフ（`toggle`）は以前から `Session::reset` で読みごと破棄する
- 活用語対応: `―`マーカー付きエントリ（例: `あきらめ― /諦め/`）。末尾1〜4文字のひらがなを活用語尾として切り離し、語幹+―で辞書検索
- `data/mazegaki.dic`: tc2辞書 + SKK-JISYO.L をマージした辞書（184,013件）。`scripts/merge_mazegaki.py` で再マージ
- `try.tbl` の実際の定義は `66` = 中止 (`@!`)、`99` = ヒストリ入力 (`@q`)。ファイル先頭のコメントは逆になっている

### Windows 版 (TSF) の反映
- `key_handler.rs`: `OnTestKeyDown` は `Session::would_consume`（複製したセッションで実際に処理する）で判定するので、`OnKeyDown` と食い違わない
- 未確定文字列がある間は `OnTestKeyDown` は常に TRUE を返し、`OnKeyDown` で処理してから消費しなかったキーは FALSE で渡す
- アプリに渡るキー（`OnTestKeyDown` が FALSE）は `OnKeyDown` が呼ばれないので、`OnTestKeyDown` の中で Session に伝える
- `Session` のロックを持ったまま `RequestEditSession` を呼ばない（同期実行されることがあり、EditSession 内のロックとデッドロックする）
- アプリ側がコンポジションを終了したとき（`OnCompositionTerminated`）は読み・候補を破棄し、`ecWrite` で未確定文字列を消す（CorvusSKK・tsf-tutcode と同じ）
- Windows ターゲットの型検査は Linux でもできる: rustup で `x86_64-pc-windows-msvc` ターゲットを入れて `cargo check -p rtry-tsf -p rtry-config --target x86_64-pc-windows-msvc`（リンクはできないので `check` まで）

## 未実装機能
- 後置型交ぜ書き変換（18-98）。以前の Windows 版の `fj` 後置型は前置型に置き換えた
- 部首合成（`@b`）
- ヒストリ入力（`@q`）
- インストーラ
