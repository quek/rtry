// Rust 側 (lib.rs) が公開する C API。C++ の薄い層 (addon.cpp) から呼ぶ。
// 文字列はすべて UTF-8 の NUL 終端。
#pragma once

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/// 全入力コンテキストで共有するデータ（テーブル・交ぜ書き辞書・設定）
typedef struct RtryData RtryData;
/// 入力コンテキスト 1 つ分の状態
typedef struct RtrySession RtrySession;

/// データを読み込む。dict_path と config_path は空文字列でもよい
/// （辞書が無ければ交ぜ書き変換が無効になり、設定が無ければ既定値を使う）。
/// テーブルを読めなければ NULL を返す（理由は標準エラーに出す）。
RtryData *rtry_data_load(const char *table_path, const char *dict_path,
                         const char *config_path);
void rtry_data_free(RtryData *data);

RtrySession *rtry_session_new(const RtryData *data);
void rtry_session_free(RtrySession *session);

// --- 操作 ---

/// キー押下を処理する。keysym と states は fcitx::Key の sym() と states() の値。
/// キーを消費したら true を返す。
bool rtry_session_key(RtrySession *session, uint32_t keysym, uint32_t states);
/// 候補を位置（全候補の中での番号）で指定して確定する。
void rtry_session_select(RtrySession *session, size_t index);
/// 未確定文字列をそのまま確定する。
void rtry_session_commit_preedit(RtrySession *session);
/// カーソルの前の文字のストロークヘルプを表示する。
/// rtry_session_key の後で rtry_session_wants_char_help が true のときに呼ぶ。
/// text はカーソルの周辺の文字列、cursor はその中でのカーソル位置（文字数）。
/// 周辺の文字列を取得できなければ text を空文字列にする。
void rtry_session_char_help(RtrySession *session, const char *text, uint32_t cursor);
/// 打鍵の途中状態と未確定文字列を破棄する。
void rtry_session_reset(RtrySession *session);

// --- 直前の操作の結果 ---
// 返すポインタは、同じセッションで次に操作の関数を呼ぶまで有効。

/// 直前のキーが文字ヘルプの要求だったら true
bool rtry_session_wants_char_help(const RtrySession *session);
/// 直前の操作で確定した文字列（無ければ空文字列）
const char *rtry_session_commit(const RtrySession *session);
/// 未確定文字列のうち下線で表示する部分
const char *rtry_session_preedit(const RtrySession *session);
/// 未確定文字列のうち強調して表示する部分（選択中の候補）。下線部分の後ろに続く
const char *rtry_session_preedit_focus(const RtrySession *session);
/// 補助テキスト（ストロークヘルプ）。無ければ空文字列
const char *rtry_session_aux(const RtrySession *session);
/// 候補の数（候補の選択中でなければ 0）
size_t rtry_session_candidate_count(const RtrySession *session);
const char *rtry_session_candidate(const RtrySession *session, size_t index);
/// 選択中の候補の位置
size_t rtry_session_candidate_selected(const RtrySession *session);

/// 候補一覧の 1 ページあたりの候補数
size_t rtry_page_size(void);
/// ページ内の index 番目 (index < rtry_page_size()) の候補に付けるラベル
const char *rtry_session_candidate_label(const RtrySession *session, size_t index);

#ifdef __cplusplus
}
#endif
