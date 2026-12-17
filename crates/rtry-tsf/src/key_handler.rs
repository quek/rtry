//! ITfKeyEventSink 実装
//!
//! キーイベントを rtry-core の Session に渡し、結果（確定文字列・未確定文字列・
//! 候補一覧・ストロークヘルプ）を EditSession とウィンドウに反映する。
//! 入力の状態と処理はすべて Session にあり、Fcitx5 版と共通。

use std::sync::atomic::Ordering;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::TextServices::*;

use rtry_core::session::{Key, Session};

use crate::edit_session;
use crate::text_service::TryCodeTextService_Impl;

fn is_key_down(vk: VIRTUAL_KEY) -> bool {
    unsafe { GetKeyState(vk.0 as i32) < 0 }
}

/// IMEオン/オフトグルキーか判定 (Alt+` または 半角/全角)
fn is_toggle_key(wparam: WPARAM) -> bool {
    let vk = wparam.0 as u32;
    (vk == VK_OEM_3.0 as u32 && is_key_down(VK_MENU)) || vk == VK_KANJI.0 as u32
}

/// 単体では入力にならないキーか判定（Shift/Ctrl/Alt/Win と CapsLock/NumLock/ScrollLock）
fn is_modifier_vk(wparam: WPARAM) -> bool {
    matches!(wparam.0 as u32, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0x90 | 0x91 | 0xA0..=0xA5)
}

/// 仮想キーコード (WPARAM) を T-Code 40キー配列の文字に変換
fn vk_to_char(wparam: WPARAM) -> Option<char> {
    let vk = wparam.0 as u32;
    match vk {
        0x20 => Some(' '),
        0x30..=0x39 => Some((b'0' + (vk - 0x30) as u8) as char),
        0x41..=0x5A => Some((b'a' + (vk - 0x41) as u8) as char),
        0xBA => Some(';'), // VK_OEM_1
        0xBD => Some('-'), // VK_OEM_MINUS
        0xBC => Some(','),
        0xBE => Some('.'),
        0xBF => Some('/'),
        _ => None,
    }
}

/// 仮想キーコードを文字に変換（MapVirtualKeyW によるフォールバック）
/// T-Code 40キー配列外のキーをプレフィックスキーとして使う場合に使用
fn vk_to_any_char(wparam: WPARAM) -> Option<char> {
    vk_to_char(wparam).or_else(|| {
        let vk = wparam.0 as u32;
        let mapped = unsafe { MapVirtualKeyW(vk, MAP_VIRTUAL_KEY_TYPE(2)) };
        if mapped > 0 {
            char::from_u32(mapped)
        } else {
            None
        }
    })
}

/// キーイベントを Session に渡すキーに変換する（修飾キー単体は渡さないこと）
fn to_key(wparam: WPARAM, prefix_key: char) -> Key {
    // Ctrl/Alt 付きは打鍵にしない（C-c, C-v 等）
    if is_key_down(VK_CONTROL) || is_key_down(VK_MENU) {
        return Key::Other;
    }
    let shift = is_key_down(VK_SHIFT);
    match wparam.0 as u32 {
        0x08 => Key::Backspace,
        0x0D => Key::Enter,
        0x1B => Key::Escape,
        0x26 => Key::Up,
        0x28 => Key::Down,
        0x21 => Key::PageUp,
        0x22 => Key::PageDown,
        // Shift 付きは直接入力（大文字・記号）として扱うので打鍵にしない
        _ if shift => Key::Other,
        // T-Code 40キーまたはプレフィックスキー
        _ => vk_to_char(wparam)
            .or_else(|| vk_to_any_char(wparam).filter(|&c| c == prefix_key))
            .map_or(Key::Other, Key::Char),
    }
}

/// キー処理後の Session の状態（画面に反映する内容）
#[derive(Default)]
struct Update {
    commit: String,
    /// 未確定文字列（マークを含む）
    preedit: String,
    /// 候補一覧（候補と打ち方を並べた行）、選択位置、選択を強調表示するか
    candidates: Option<(Vec<String>, usize, bool)>,
    help: Option<String>,
    help_is_new: bool,
    wants_char_help: bool,
}

impl Update {
    fn take(session: &mut Session) -> Self {
        let preedit = session.preedit();
        Update {
            preedit: format!("{}{}", preedit.mark, preedit.text),
            candidates: session
                .candidates()
                .map(|c| (c.lines.into_iter().map(str::to_string).collect(), c.selected, c.highlight)),
            help: session.help().map(str::to_string),
            help_is_new: session.help_is_new(),
            wants_char_help: session.wants_char_help(),
            commit: session.take_commit(),
        }
    }
}

impl ITfKeyEventSink_Impl for TryCodeTextService_Impl {
    fn OnSetFocus(&self, _fforeground: BOOL) -> Result<()> {
        Ok(())
    }

    /// OnKeyDown を呼んでもらう必要があるかを返す。
    ///
    /// アプリは通常、ここが TRUE を返したときだけ OnKeyDown を呼ぶ（呼ばずに直接
    /// OnKeyDown を呼ぶアプリもある）。判定は Session::would_consume が実際の処理と
    /// 同じコードで行うので、OnKeyDown と食い違うことは無い。
    fn OnTestKeyDown(
        &self,
        _pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        // トグルキーは常に消費
        if is_toggle_key(wparam) {
            return Ok(TRUE);
        }
        if !self.is_open.load(Ordering::Relaxed) || is_modifier_vk(wparam) {
            return Ok(FALSE);
        }

        let mut guard = self.session.lock().unwrap();
        let Some(session) = guard.as_mut() else {
            return Ok(FALSE);
        };
        let key = to_key(wparam, session.ext_prefix_key());
        // 未確定文字列がある間は、消費しないキーでも確定などの処理が要るので OnKeyDown に回す
        // （OnKeyDown が FALSE を返せば、キーはアプリに渡る）
        if session.is_composing() || session.would_consume(key) {
            return Ok(TRUE);
        }
        // アプリに渡るキーは OnKeyDown が呼ばれないので、ここで Session に伝える
        // （打鍵の途中の取り消し、文字ヘルプ用に覚えている確定文字列の BS での同期、ヘルプの消去）
        session.handle_key(key);
        let update = Update::take(session);
        drop(guard);
        self.apply_windows(&update);
        Ok(FALSE)
    }

    fn OnTestKeyUp(
        &self,
        _pic: Ref<'_, ITfContext>,
        _wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        Ok(FALSE)
    }

    fn OnKeyDown(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        // IMEオン/オフトグル
        if is_toggle_key(wparam) {
            self.toggle(pic.clone());
            return Ok(TRUE);
        }
        // 注: 一部のアプリ（Windows 11 メモ帳等）は OnTestKeyDown を呼ばず
        // OnKeyDown を直接呼ぶため、ここでも同じ判定が必要
        if !self.is_open.load(Ordering::Relaxed) || is_modifier_vk(wparam) {
            return Ok(FALSE);
        }

        crate::ime_indicator::update_position();

        let context = pic.clone().ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;

        // EditSession の中から Session を参照することがあるので、ロックは反映の前に手放す
        let (consumed, update) = {
            let mut guard = self.session.lock().unwrap();
            let Some(session) = guard.as_mut() else {
                return Ok(FALSE);
            };
            let key = to_key(wparam, session.ext_prefix_key());
            let consumed = session.handle_key(key);
            crate::debug_log!("OnKeyDown: key={:?} consumed={}", key, consumed);
            (consumed, Update::take(session))
        };
        self.apply(&context, &update)?;
        Ok(consumed.into())
    }

    fn OnKeyUp(
        &self,
        _pic: Ref<'_, ITfContext>,
        _wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<BOOL> {
        Ok(FALSE)
    }

    fn OnPreservedKey(
        &self,
        _pic: Ref<'_, ITfContext>,
        _rguid: *const GUID,
    ) -> Result<BOOL> {
        Ok(FALSE)
    }
}

impl TryCodeTextService_Impl {
    /// IME のオン/オフを切り替える
    fn toggle(&self, context: Option<ITfContext>) {
        let was_open = self.is_open.load(Ordering::Relaxed);
        self.is_open.store(!was_open, Ordering::Relaxed);
        crate::debug_log!("IME toggled: {} -> {}", was_open, !was_open);
        // 言語バーアイコンを更新
        self.notify_langbar_update();
        if was_open {
            // オフにするときは入力中の状態を破棄し、表示も消す
            if let Some(session) = self.session.lock().unwrap().as_mut() {
                session.reset();
            }
            match context {
                Some(ref context) => {
                    let _ = self.apply(context, &Update::default());
                }
                None => self.clear_windows(),
            }
            crate::ime_indicator::dismiss();
        } else {
            crate::ime_indicator::show();
            // EditSession 経由で GetTextExt → インジケーター表示
            if let Some(ref context) = context {
                let _ = self.do_show_indicator(context);
            }
        }
    }

    /// Session の状態を画面に反映する
    fn apply(&self, context: &ITfContext, update: &Update) -> Result<()> {
        if !update.commit.is_empty() {
            // 確定はコンポジションがあればそれを置き換えて終了する
            self.do_commit(context, &update.commit)?;
            self.shown_preedit.borrow_mut().clear();
        }
        let preedit_changed = update.preedit != *self.shown_preedit.borrow();
        if preedit_changed {
            if update.preedit.is_empty() {
                self.do_end_composition(context)?;
            } else {
                self.do_composing(context, &update.preedit)?;
            }
            self.shown_preedit.borrow_mut().clone_from(&update.preedit);
        }

        // 候補ウィンドウとヘルプは、上の EditSession が更新したカーソル位置に出す
        self.apply_windows(update);

        if update.wants_char_help {
            self.do_char_help(context)?;
        }
        Ok(())
    }

    /// 候補ウィンドウとストロークヘルプを Session の状態に合わせる
    fn apply_windows(&self, update: &Update) {
        let was_shown = self.candidates_shown.replace(update.candidates.is_some());
        match (&update.candidates, was_shown) {
            (Some((candidates, selected, highlight)), false) => {
                crate::candidate_window::show_candidates(candidates, *selected, *highlight);
            }
            (Some((_, selected, highlight)), true) => {
                crate::candidate_window::update_selected(*selected, *highlight);
            }
            (None, true) => crate::candidate_window::dismiss(),
            (None, false) => {}
        }
        crate::stroke_help::update(update.help.as_deref(), update.help_is_new);
    }

    /// アプリ側でコンポジションが終了されたときなど、表示を Session のリセットに合わせる
    pub(crate) fn clear_windows(&self) {
        self.shown_preedit.borrow_mut().clear();
        self.apply_windows(&Update::default());
    }

    /// テキストを確定出力する
    fn do_commit(&self, context: &ITfContext, text: &str) -> Result<()> {
        let tid = *self.client_id.borrow();
        let this_unknown: IUnknown = self.to_interface();
        let comp_sink: ITfCompositionSink = this_unknown.cast()?;
        let session = edit_session::CommitEditSession::new(
            context.clone(),
            text.to_string(),
            tid,
            self.composition.clone(),
            comp_sink,
        );
        let session: ITfEditSession = session.into();
        unsafe {
            let _ = context.RequestEditSession(tid, &session, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE)?;
        }
        Ok(())
    }

    /// 合成文字列を表示する
    fn do_composing(&self, context: &ITfContext, text: &str) -> Result<()> {
        let tid = *self.client_id.borrow();

        let this_unknown: IUnknown = self.to_interface();
        let comp_sink: ITfCompositionSink = this_unknown.cast()?;

        let session = edit_session::ComposingEditSession::new(
            context.clone(),
            text.to_string(),
            tid,
            self.composition.clone(),
            comp_sink,
        );
        let session: ITfEditSession = session.into();
        unsafe {
            let _ = context.RequestEditSession(tid, &session, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE)?;
        }
        Ok(())
    }

    /// カーソルの前の文字のストロークヘルプを表示する
    fn do_char_help(&self, context: &ITfContext) -> Result<()> {
        let tid = *self.client_id.borrow();
        let session = edit_session::CharHelpEditSession::new(context.clone(), self.session.clone());
        let session: ITfEditSession = session.into();
        unsafe {
            let hr = context.RequestEditSession(tid, &session, TF_ES_ASYNCDONTCARE | TF_ES_READ)?;
            crate::debug_log!("CharHelp: RequestEditSession returned hr={:?}", hr);
        }
        Ok(())
    }

    /// コンポジションを終了する
    fn do_end_composition(&self, context: &ITfContext) -> Result<()> {
        let tid = *self.client_id.borrow();
        let session = edit_session::EndCompositionEditSession::new(
            context.clone(),
            tid,
            self.composition.clone(),
        );
        let session: ITfEditSession = session.into();
        unsafe {
            let _ = context.RequestEditSession(tid, &session, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE)?;
        }
        Ok(())
    }

    /// IMEインジケーターを表示する（EditSession 経由で位置取得）
    fn do_show_indicator(&self, context: &ITfContext) -> Result<()> {
        let tid = *self.client_id.borrow();
        let session = edit_session::IndicatorEditSession::new(context.clone());
        let session: ITfEditSession = session.into();
        unsafe {
            let _ = context.RequestEditSession(tid, &session, TF_ES_ASYNCDONTCARE | TF_ES_READ)?;
        }
        Ok(())
    }
}
