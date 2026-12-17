//! Fcitx5 アドオンの Rust 側
//!
//! C++ の薄い層 (addon.cpp) から呼ばれる C API (rtry.h) を公開する。
//! 入力の処理は rtry-core の [`Session`] が行い、ここは Fcitx5 のキーの変換と
//! C との受け渡しだけを担当する。

use std::ffi::{CStr, CString, OsStr, c_char, c_void};
use std::os::unix::ffi::OsStrExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use rtry_core::config::Config;
use rtry_core::mazegaki::MazegakiDictionary;
use rtry_core::session::{Key, PAGE_SIZE, Session};
use rtry_core::table::TryCodeTable;

/// 全入力コンテキストで共有するデータ
pub struct RtryData {
    table: Arc<TryCodeTable>,
    dict: Option<Arc<MazegakiDictionary>>,
    ext_prefix_key: char,
}

/// 入力コンテキスト 1 つ分の状態
pub struct RtrySession {
    session: Session,
    /// 直前の操作の結果（C 側に渡す文字列の実体）
    view: View,
    /// 候補のラベル（セッションの間は変わらない）
    labels: Vec<CString>,
}

/// 打鍵の途中を示す未確定文字列
const PENDING_STROKE_MARK: &str = "・";

/// セッションの状態を C の文字列にしたもの
#[derive(Default)]
struct View {
    commit: CString,
    preedit: CString,
    preedit_focus: CString,
    aux: CString,
    wants_char_help: bool,
    candidates: Vec<CString>,
    selected: usize,
}

impl View {
    fn new(session: &mut Session) -> Self {
        let commit = to_cstring(session.take_commit());
        let preedit = session.preedit();
        let (plain, focus) = if preedit.converting {
            (preedit.mark.to_string(), preedit.text)
        } else if preedit.text.is_empty() && session.has_pending_stroke() {
            // 打鍵の途中も未確定文字列を出す。出さないとアプリには何も届かず、
            // Google スプレッドシートのように未確定文字列で入力開始を検知するアプリで
            // セルの編集が始まらない（mozc は第 1 打鍵から未確定文字列を出す）
            (PENDING_STROKE_MARK.to_string(), "")
        } else {
            (format!("{}{}", preedit.mark, preedit.text), "")
        };
        let (candidates, selected) = session.candidates().unwrap_or_default();
        View {
            commit,
            preedit: to_cstring(plain),
            preedit_focus: to_cstring(focus),
            aux: to_cstring(session.help().unwrap_or_default()),
            wants_char_help: session.wants_char_help(),
            candidates: candidates.iter().map(|c| to_cstring(c.as_str())).collect(),
            selected,
        }
    }
}

impl RtrySession {
    /// セッションを操作し、結果を `view` に反映する。
    /// パニックは C++ 側に伝播させない（IME が落ちると全アプリの入力が止まる）
    fn update<T: Default>(&mut self, f: impl FnOnce(&mut Session) -> T) -> T {
        catch_unwind(AssertUnwindSafe(|| {
            let result = f(&mut self.session);
            self.view = View::new(&mut self.session);
            result
        }))
        .unwrap_or_default()
    }
}

/// 途中に NUL があればそこで切る（入力に NUL が入ることは無いが、パニックは避ける）
fn to_cstring(s: impl Into<Vec<u8>>) -> CString {
    let mut bytes = s.into();
    if let Some(nul) = bytes.iter().position(|&b| b == 0) {
        bytes.truncate(nul);
    }
    CString::new(bytes).unwrap_or_default()
}

unsafe extern "C" {
    /// addon.cpp で定義した AddonFactory を返す
    fn rtry_fcitx5_addon_factory() -> *mut c_void;
}

/// Fcitx5 がアドオンをロードするときに探すシンボル
#[unsafe(no_mangle)]
pub extern "C" fn fcitx_addon_factory_instance_rtry() -> *mut c_void {
    unsafe { rtry_fcitx5_addon_factory() }
}

/// # Safety
/// `ptr` は有効な NUL 終端文字列を指すこと
unsafe fn path_from_c<'a>(ptr: *const c_char) -> &'a Path {
    Path::new(OsStr::from_bytes(unsafe { CStr::from_ptr(ptr) }.to_bytes()))
}

fn load_data(table_path: &Path, dict_path: &Path, config_path: &Path) -> Result<RtryData, String> {
    let is_given = |path: &Path| !path.as_os_str().is_empty();

    // 設定と辞書は無くても動くので、読めなければ警告だけ出して続ける
    let config = if is_given(config_path) {
        Config::load_from(config_path).unwrap_or_else(|e| {
            eprintln!("rtry: {}: {e} (using defaults)", config_path.display());
            Config::default()
        })
    } else {
        Config::default()
    };
    let dict = if is_given(dict_path) {
        MazegakiDictionary::load(dict_path)
            .inspect_err(|e| eprintln!("rtry: {}: {e} (mazegaki disabled)", dict_path.display()))
            .ok()
    } else {
        eprintln!("rtry: rtry/mazegaki.dic not found (mazegaki disabled)");
        None
    };

    if !is_given(table_path) {
        return Err("rtry/try.tbl not found in the Fcitx5 data directories".to_string());
    }
    let mut table =
        TryCodeTable::load(table_path).map_err(|e| format!("{}: {e}", table_path.display()))?;
    table.set_key_layout(config.effective_key_layout());
    Ok(RtryData {
        table: Arc::new(table),
        dict: dict.map(Arc::new),
        ext_prefix_key: config.ext_prefix_key,
    })
}

/// # Safety
/// 引数はすべて有効な NUL 終端文字列を指すこと
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_data_load(
    table_path: *const c_char,
    dict_path: *const c_char,
    config_path: *const c_char,
) -> *mut RtryData {
    let (table_path, dict_path, config_path) =
        unsafe { (path_from_c(table_path), path_from_c(dict_path), path_from_c(config_path)) };
    catch_unwind(|| match load_data(table_path, dict_path, config_path) {
        Ok(data) => Box::into_raw(Box::new(data)),
        Err(e) => {
            eprintln!("rtry: {e}");
            std::ptr::null_mut()
        }
    })
    .unwrap_or(std::ptr::null_mut())
}

/// # Safety
/// `data` は `rtry_data_load` が返したポインタで、まだ解放されていないこと
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_data_free(data: *mut RtryData) {
    if !data.is_null() {
        drop(unsafe { Box::from_raw(data) });
    }
}

/// # Safety
/// `data` は `rtry_data_load` が返した有効なポインタであること
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_new(data: *const RtryData) -> *mut RtrySession {
    let data = unsafe { &*data };
    let session = Session::new(data.table.clone(), data.dict.clone(), data.ext_prefix_key);
    let labels = session
        .candidate_labels()
        .iter()
        .map(|label| to_cstring(format!("{label}. ")))
        .collect();
    Box::into_raw(Box::new(RtrySession {
        session,
        view: View::default(),
        labels,
    }))
}

/// # Safety
/// `session` は `rtry_session_new` が返したポインタで、まだ解放されていないこと
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_free(session: *mut RtrySession) {
    if !session.is_null() {
        drop(unsafe { Box::from_raw(session) });
    }
}

// 以下の関数の `session` は、どれも `rtry_session_new` が返した有効なポインタであること。

/// # Safety
/// 上記のとおり
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_key(
    session: *mut RtrySession,
    keysym: u32,
    states: u32,
) -> bool {
    unsafe { &mut *session }.update(|s| s.handle_key(to_key(keysym, states)))
}

/// # Safety
/// 上記のとおり
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_select(session: *mut RtrySession, index: usize) {
    unsafe { &mut *session }.update(|s| s.select_candidate(index));
}

/// # Safety
/// 上記のとおり
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_commit_preedit(session: *mut RtrySession) {
    unsafe { &mut *session }.update(Session::commit_preedit);
}

/// `text` の `cursor` 文字目の直前の文字のストロークヘルプを表示する
///
/// # Safety
/// 上記のとおり。`text` は有効な NUL 終端文字列を指すこと
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_char_help(
    session: *mut RtrySession,
    text: *const c_char,
    cursor: u32,
) {
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    let before_cursor = (cursor as usize).checked_sub(1).and_then(|i| text.chars().nth(i));
    unsafe { &mut *session }.update(|s| s.show_char_help(before_cursor));
}

/// # Safety
/// 上記のとおり
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_wants_char_help(session: *const RtrySession) -> bool {
    unsafe { &*session }.view.wants_char_help
}

/// # Safety
/// 上記のとおり
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_aux(session: *const RtrySession) -> *const c_char {
    unsafe { &*session }.view.aux.as_ptr()
}

/// # Safety
/// 上記のとおり
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_reset(session: *mut RtrySession) {
    unsafe { &mut *session }.update(Session::reset);
}

/// # Safety
/// 上記のとおり
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_commit(session: *const RtrySession) -> *const c_char {
    unsafe { &*session }.view.commit.as_ptr()
}

/// # Safety
/// 上記のとおり
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_preedit(session: *const RtrySession) -> *const c_char {
    unsafe { &*session }.view.preedit.as_ptr()
}

/// # Safety
/// 上記のとおり
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_preedit_focus(session: *const RtrySession) -> *const c_char {
    unsafe { &*session }.view.preedit_focus.as_ptr()
}

/// # Safety
/// 上記のとおり
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_candidate_count(session: *const RtrySession) -> usize {
    unsafe { &*session }.view.candidates.len()
}

/// 範囲外の `index` には空文字列を返す
///
/// # Safety
/// 上記のとおり
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_candidate(
    session: *const RtrySession,
    index: usize,
) -> *const c_char {
    c_str_at(&unsafe { &*session }.view.candidates, index)
}

/// # Safety
/// 上記のとおり
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_candidate_selected(session: *const RtrySession) -> usize {
    unsafe { &*session }.view.selected
}

#[unsafe(no_mangle)]
pub extern "C" fn rtry_page_size() -> usize {
    PAGE_SIZE
}

/// 範囲外の `index` には空文字列を返す
///
/// # Safety
/// 上記のとおり
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rtry_session_candidate_label(
    session: *const RtrySession,
    index: usize,
) -> *const c_char {
    c_str_at(&unsafe { &*session }.labels, index)
}

fn c_str_at(strings: &[CString], index: usize) -> *const c_char {
    strings.get(index).map_or(c"".as_ptr(), |s| s.as_ptr())
}

// --- キーの変換 ---
// keysym は X11 のキーシンボル (fcitx-utils/keysymgen.h の FcitxKey_*)、
// states は fcitx::KeyState のビット (fcitx-utils/keysym.h)。

const STATE_SHIFT: u32 = 1 << 0;
/// Ctrl, Alt, Hyper, Super, Super2, Hyper2, Meta
const STATE_COMMAND_MASK: u32 = 1 << 2 | 1 << 3 | 1 << 5 | 1 << 6 | 1 << 26 | 1 << 27 | 1 << 28;

const KEYSYM_SPACE: u32 = 0x20;
const KEYSYM_BACKSPACE: u32 = 0xff08;
const KEYSYM_RETURN: u32 = 0xff0d;
const KEYSYM_ESCAPE: u32 = 0xff1b;
const KEYSYM_UP: u32 = 0xff52;
const KEYSYM_DOWN: u32 = 0xff54;
const KEYSYM_PAGE_UP: u32 = 0xff55;
const KEYSYM_PAGE_DOWN: u32 = 0xff56;
const KEYSYM_KP_ENTER: u32 = 0xff8d;

fn to_key(keysym: u32, states: u32) -> Key {
    if states & STATE_COMMAND_MASK != 0 {
        return Key::Other;
    }
    let shift = states & STATE_SHIFT != 0;
    match keysym {
        KEYSYM_SPACE if shift => Key::ShiftSpace,
        // 印字可能な ASCII はキーシンボルが文字コードと一致する。
        // Shift 付きは直接入力（大文字・記号）として扱うので打鍵にしない。
        // CapsLock で大文字になっている場合は打鍵として扱う。
        0x20..=0x7e if !shift => Key::Char((keysym as u8 as char).to_ascii_lowercase()),
        KEYSYM_BACKSPACE => Key::Backspace,
        KEYSYM_RETURN | KEYSYM_KP_ENTER => Key::Enter,
        KEYSYM_ESCAPE => Key::Escape,
        KEYSYM_UP => Key::Up,
        KEYSYM_DOWN => Key::Down,
        KEYSYM_PAGE_UP => Key::PageUp,
        KEYSYM_PAGE_DOWN => Key::PageDown,
        _ => Key::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_keys_are_strokes() {
        assert_eq!(to_key('a' as u32, 0), Key::Char('a'));
        assert_eq!(to_key(' ' as u32, 0), Key::Char(' '));
        assert_eq!(to_key(';' as u32, 0), Key::Char(';'));
        // NumLock (1 << 4) は無視する
        assert_eq!(to_key('a' as u32, 1 << 4), Key::Char('a'));
        // CapsLock (1 << 1) で大文字になっていても同じキーとして扱う
        assert_eq!(to_key('A' as u32, 1 << 1), Key::Char('a'));
    }

    #[test]
    fn modified_keys_are_not_strokes() {
        assert_eq!(to_key('A' as u32, STATE_SHIFT), Key::Other);
        assert_eq!(to_key(KEYSYM_SPACE, STATE_SHIFT), Key::ShiftSpace);
        assert_eq!(to_key('c' as u32, 1 << 2), Key::Other); // Ctrl+c
        assert_eq!(to_key('x' as u32, 1 << 3), Key::Other); // Alt+x
        assert_eq!(to_key('l' as u32, 1 << 6), Key::Other); // Super+l
        assert_eq!(to_key(KEYSYM_RETURN, 1 << 2), Key::Other); // Ctrl+Return
    }

    #[test]
    fn special_keys() {
        assert_eq!(to_key(KEYSYM_BACKSPACE, 0), Key::Backspace);
        assert_eq!(to_key(KEYSYM_RETURN, 0), Key::Enter);
        assert_eq!(to_key(KEYSYM_KP_ENTER, 0), Key::Enter);
        assert_eq!(to_key(KEYSYM_ESCAPE, 0), Key::Escape);
        assert_eq!(to_key(KEYSYM_UP, 0), Key::Up);
        assert_eq!(to_key(KEYSYM_DOWN, 0), Key::Down);
        assert_eq!(to_key(KEYSYM_PAGE_UP, 0), Key::PageUp);
        assert_eq!(to_key(KEYSYM_PAGE_DOWN, 0), Key::PageDown);
        assert_eq!(to_key(0xff09, 0), Key::Other); // Tab
        assert_eq!(to_key(0xffb1, 0), Key::Other); // KP_1 はテンキーなので打鍵にしない
    }
}
