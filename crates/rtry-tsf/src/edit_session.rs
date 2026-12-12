//! ITfEditSession 実装
//!
//! TSFではテキストの変更は EditSession 内でのみ許可される。
//! RequestEditSession() で登録し、TSFマネージャが DoEditSession() を呼び出す。
//!
//! SharedComposition (Arc<Mutex<>>) を通じて、EditSession内から
//! TryCodeTextServiceのcomposition状態を更新する。

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::UI::TextServices::*;

use crate::composition::SharedComposition;
use crate::text_service::SharedSession;

/// カーソルをレンジ末尾に移動するセレクションを設定
unsafe fn set_cursor_to_end(context: &ITfContext, ec: u32, range: &ITfRange) -> Result<()> {
    unsafe {
        let sel_range = range.Clone()?;
        sel_range.Collapse(ec, TF_ANCHOR_END)?;
        let selection = TF_SELECTION {
            range: std::mem::ManuallyDrop::new(Some(sel_range)),
            style: TF_SELECTIONSTYLE {
                ase: TF_AE_NONE,
                fInterimChar: false.into(),
            },
        };
        let _ = context.SetSelection(ec, &[selection]);
    }
    Ok(())
}

/// GetSelection でカーソル位置の ITfRange を取得する
unsafe fn get_selection_range(context: &ITfContext, ec: u32) -> Result<Option<ITfRange>> {
    unsafe {
        let mut sel = [TF_SELECTION::default()];
        let mut fetched = 0u32;
        context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut sel, &mut fetched)?;
        if fetched == 0 {
            return Ok(None);
        }
        let range = std::mem::ManuallyDrop::into_inner(sel[0].range.clone())
            .ok_or_else(|| Error::from_hresult(E_FAIL))?;
        Ok(Some(range))
    }
}

/// 文字列確定用のエディットセッション
#[implement(ITfEditSession)]
pub struct CommitEditSession {
    context: ITfContext,
    text: String,
    _client_id: u32,
    shared_comp: SharedComposition,
    composition_sink: ITfCompositionSink,
}

impl CommitEditSession {
    pub fn new(
        context: ITfContext,
        text: String,
        client_id: u32,
        shared_comp: SharedComposition,
        composition_sink: ITfCompositionSink,
    ) -> Self {
        CommitEditSession {
            context, text, _client_id: client_id, shared_comp, composition_sink,
        }
    }
}


impl ITfEditSession_Impl for CommitEditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        crate::caret_rect::update_caret_rect(ec, &self.context);
        unsafe {
            let composition = if let Some(comp) = self.shared_comp.take() {
                comp
            } else {
                // コンポジションがない場合は一時的に開始
                let insert_at_sel: ITfInsertAtSelection = self.context.cast()?;
                let range = insert_at_sel.InsertTextAtSelection(
                    ec,
                    TF_IAS_QUERYONLY,
                    &[],
                )?;
                let context_composition: ITfContextComposition = self.context.cast()?;
                context_composition.StartComposition(
                    ec,
                    &range,
                    &self.composition_sink,
                )?
            };

            // コンポジション範囲にテキストを設定して終了
            let range = composition.GetRange()?;
            let text_w: Vec<u16> = self.text.encode_utf16().collect();
            range.SetText(ec, TF_ST_CORRECTION, &text_w)?;
            // カーソルをテキスト末尾に移動
            set_cursor_to_end(&self.context, ec, &range)?;
            let _ = composition.EndComposition(ec);
        }
        crate::debug_log!("CommitEditSession: committed '{}'", self.text);
        Ok(())
    }
}

/// 合成文字列表示用のエディットセッション
#[implement(ITfEditSession)]
pub struct ComposingEditSession {
    context: ITfContext,
    text: String,
    _client_id: u32,
    shared_comp: SharedComposition,
    composition_sink: ITfCompositionSink,
}

impl ComposingEditSession {
    pub fn new(
        context: ITfContext,
        text: String,
        client_id: u32,
        shared_comp: SharedComposition,
        composition_sink: ITfCompositionSink,
    ) -> Self {
        ComposingEditSession {
            context, text, _client_id: client_id, shared_comp,
            composition_sink,
        }
    }
}

impl ITfEditSession_Impl for ComposingEditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        crate::caret_rect::update_caret_rect(ec, &self.context);
        unsafe {
            if let Some(composition) = self.shared_comp.get() {
                // 既存のコンポジションを更新
                let range = composition.GetRange()?;
                let text_w: Vec<u16> = self.text.encode_utf16().collect();
                range.SetText(ec, TF_ST_CORRECTION, &text_w)?;
                // カーソルをコンポジション末尾に移動
                set_cursor_to_end(&self.context, ec, &range)?;
                crate::debug_log!("ComposingEditSession: updated to '{}'", self.text);
            } else {
                // 新しいコンポジションを開始
                let insert_at_sel: ITfInsertAtSelection = self.context.cast()?;
                let range = insert_at_sel.InsertTextAtSelection(
                    ec,
                    TF_IAS_QUERYONLY,
                    &[],
                )?;

                let context_composition: ITfContextComposition = self.context.cast()?;
                let composition = context_composition.StartComposition(
                    ec,
                    &range,
                    &self.composition_sink,
                )?;

                // テキストを設定
                let comp_range = composition.GetRange()?;
                let text_w: Vec<u16> = self.text.encode_utf16().collect();
                comp_range.SetText(ec, TF_ST_CORRECTION, &text_w)?;

                // カーソルをコンポジション末尾に移動
                set_cursor_to_end(&self.context, ec, &comp_range)?;

                // SharedCompositionに保存 → 次回のEditSessionで参照可能
                self.shared_comp.set(composition);

                crate::debug_log!("ComposingEditSession: started with '{}'", self.text);
            }
        }
        Ok(())
    }
}

/// コンポジション終了用のエディットセッション
#[implement(ITfEditSession)]
pub struct EndCompositionEditSession {
    context: ITfContext,
    _client_id: u32,
    shared_comp: SharedComposition,
}

impl EndCompositionEditSession {
    pub fn new(
        context: ITfContext,
        client_id: u32,
        shared_comp: SharedComposition,
    ) -> Self {
        EndCompositionEditSession { context, _client_id: client_id, shared_comp }
    }
}

impl ITfEditSession_Impl for EndCompositionEditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        crate::caret_rect::update_caret_rect(ec, &self.context);
        unsafe {
            if let Some(composition) = self.shared_comp.take() {
                let range = composition.GetRange()?;
                range.SetText(ec, TF_ST_CORRECTION, &[])?;
                let _ = composition.EndComposition(ec);
                crate::debug_log!("EndCompositionEditSession: ended composition");
            }
        }
        Ok(())
    }
}

/// 文字ヘルプ用のエディットセッション（読み取り専用）
///
/// カーソルの前の文字を読み取り、その打ち方を Session に表示させる。
#[implement(ITfEditSession)]
pub struct CharHelpEditSession {
    context: ITfContext,
    session: SharedSession,
}

impl CharHelpEditSession {
    pub fn new(context: ITfContext, session: SharedSession) -> Self {
        CharHelpEditSession { context, session }
    }
}

impl ITfEditSession_Impl for CharHelpEditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        crate::caret_rect::update_caret_rect(ec, &self.context);
        let before_cursor = unsafe {
            // カーソル位置を取得
            let Some(range) = get_selection_range(&self.context, ec)? else {
                crate::debug_log!("CharHelp: no selection");
                return Ok(());
            };

            // カーソル位置を起点にレンジを作成（1文字前に拡張）
            let read_range = range.Clone()?;
            read_range.Collapse(ec, TF_ANCHOR_START)?;
            let mut actual = 0i32;
            read_range.ShiftStart(ec, -1, &mut actual, std::ptr::null())?;

            // テキストを読み取り
            let mut buf = [0u16; 4]; // UTF-16 で最大2ユニット + 余裕
            let mut cch = 0u32;
            read_range.GetText(ec, 0, &mut buf, &mut cch)?;

            if cch > 0 {
                let text = String::from_utf16_lossy(&buf[..cch as usize]);
                let Some(ch) = text.trim().chars().next_back() else {
                    crate::debug_log!("CharHelp: character before cursor is blank");
                    return Ok(());
                };
                Some(ch)
            } else {
                // CUAS 環境では読み取れない。Session が覚えている最後の確定文字を使う
                crate::debug_log!("CharHelp: GetText returned 0 chars, using last committed char");
                None
            }
        };

        let (help, help_is_new) = {
            let mut guard = self.session.lock().unwrap();
            let Some(session) = guard.as_mut() else {
                return Ok(());
            };
            session.show_char_help(before_cursor);
            (session.help().map(str::to_string), session.help_is_new())
        };
        crate::stroke_help::update(help.as_deref(), help_is_new);
        Ok(())
    }
}

/// IMEインジケーター表示用のエディットセッション（読み取り専用）
///
/// IME ON トグル時に GetTextExt でカーソル位置を取得し、
/// インジケーターウィンドウを表示する。
#[implement(ITfEditSession)]
pub struct IndicatorEditSession {
    context: ITfContext,
}

impl IndicatorEditSession {
    pub fn new(context: ITfContext) -> Self {
        IndicatorEditSession { context }
    }
}

impl ITfEditSession_Impl for IndicatorEditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        crate::caret_rect::update_caret_rect(ec, &self.context);
        crate::ime_indicator::update_position();
        Ok(())
    }
}

