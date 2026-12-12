//! ITfTextInputProcessor 実装

use std::cell::{Cell, RefCell};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::UI::TextServices::*;

use rtry_core::session::Session;
use rtry_core::mazegaki::MazegakiDictionary;
use rtry_core::table::TryCodeTable;

use crate::composition::SharedComposition;
use crate::language_bar;

/// 入力セッションの共有スロット（EditSession からも参照する）。
///
/// ロックしたまま RequestEditSession を呼ばないこと（EditSession は同期実行されることがあり、
/// その中でロックを取るとデッドロックする）。
pub(crate) type SharedSession = Arc<Mutex<Option<Session>>>;

#[implement(ITfTextInputProcessor, ITfKeyEventSink, ITfCompositionSink)]
pub struct TryCodeTextService {
    pub(crate) thread_mgr: RefCell<Option<ITfThreadMgr>>,
    pub(crate) client_id: RefCell<u32>,
    pub(crate) session: SharedSession,
    pub(crate) composition: SharedComposition,
    pub(crate) is_open: Arc<AtomicBool>,
    langbar_button: RefCell<Option<ITfLangBarItemButton>>,
    langbar_inputmode: RefCell<Option<ITfLangBarItemButton>>,
    /// 画面に出している未確定文字列（変化したときだけ EditSession を起動するため）
    pub(crate) shown_preedit: RefCell<String>,
    /// 候補ウィンドウを表示中か
    pub(crate) candidates_shown: Cell<bool>,
}

impl TryCodeTextService {
    pub fn new() -> Self {
        crate::dll_add_ref();
        TryCodeTextService {
            thread_mgr: RefCell::new(None),
            client_id: RefCell::new(0),
            session: Arc::new(Mutex::new(None)),
            composition: SharedComposition::new(),
            is_open: Arc::new(AtomicBool::new(false)),
            langbar_button: RefCell::new(None),
            langbar_inputmode: RefCell::new(None),
            shown_preedit: RefCell::new(String::new()),
            candidates_shown: Cell::new(false),
        }
    }

    /// config.json を %ProgramData% → DLL ディレクトリの順で探して読み込み
    ///
    /// `%ProgramData%\rtry\config.json` (= `Config::config_path()`) は
    /// Microsoft 公式仕様で MSIX/UWP のファイル仮想化対象外なので、
    /// AppContainer (Claude Desktop App 等) 含む全プロセスから同一実体として見える。
    fn load_config() -> rtry_core::config::Config {
        let paths = [
            rtry_core::config::Config::config_path(),
            Self::dll_dir_path().map(|p| p.join("config.json")),
        ];
        for path in paths.into_iter().flatten() {
            if path.exists() {
                if let Ok(config) = rtry_core::config::Config::load_from(&path) {
                    crate::debug_log!("Loaded config from {:?}", path);
                    return config;
                }
            }
        }
        crate::debug_log!("No config.json found, using defaults");
        rtry_core::config::Config::default()
    }

    /// DLL のあるディレクトリのパス
    fn dll_dir_path() -> Option<std::path::PathBuf> {
        use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
        let mut buf = vec![0u16; 260];
        let len = unsafe { GetModuleFileNameW(Some(crate::dll_module()), &mut buf) } as usize;
        if len == 0 { return None; }
        let dll_path = String::from_utf16_lossy(&buf[..len]);
        std::path::PathBuf::from(dll_path).parent().map(|p| p.to_path_buf())
    }

    /// テーブルファイルと交ぜ書き辞書を探して入力セッションを初期化
    fn init_session(&self, config: &rtry_core::config::Config) {
        let paths = [
            Self::dll_dir_table_path(),
            Self::programdata_table_path(),
        ];

        for path in paths.into_iter().flatten() {
            if path.exists() {
                match TryCodeTable::load(&path) {
                    Ok(mut table) => {
                        crate::debug_log!("Loaded try-code table from {:?}", path);
                        crate::debug_log!("ext_prefix_key: {:?}", config.ext_prefix_key);
                        let key_layout = config.effective_key_layout();
                        crate::debug_log!("key_layout: {:?}", key_layout);
                        table.set_key_layout(key_layout);
                        crate::candidate_window::set_labels(&key_layout);
                        *self.session.lock().unwrap() = Some(Session::new(
                            Arc::new(table),
                            Self::load_mazegaki_dict(),
                            config.ext_prefix_key,
                        ));
                        return;
                    }
                    Err(e) => {
                        crate::debug_log!("Failed to load table from {:?}: {}", path, e);
                    }
                }
            }
        }

        crate::debug_log!("No try-code table file found, session not initialized");
    }

    fn dll_dir_table_path() -> Option<std::path::PathBuf> {
        Self::dll_dir_path().map(|p| p.join("try.tbl"))
    }

    fn programdata_table_path() -> Option<std::path::PathBuf> {
        rtry_core::config::Config::config_dir().map(|p| p.join("try.tbl"))
    }

    fn dll_dir_mazegaki_path() -> Option<std::path::PathBuf> {
        Self::dll_dir_path().map(|p| p.join("mazegaki.dic"))
    }

    fn programdata_mazegaki_path() -> Option<std::path::PathBuf> {
        rtry_core::config::Config::config_dir().map(|p| p.join("mazegaki.dic"))
    }

    /// 設定を反映
    fn apply_config(&self, config: &rtry_core::config::Config) {
        crate::ime_indicator::set_enabled(config.show_ime_indicator);
        crate::debug_log!("Config: show_ime_indicator={}", config.show_ime_indicator);
    }

    /// 交ぜ書き辞書を読み込む（無ければ交ぜ書き変換は無効）
    fn load_mazegaki_dict() -> Option<Arc<MazegakiDictionary>> {
        let paths = [
            Self::dll_dir_mazegaki_path(),
            Self::programdata_mazegaki_path(),
        ];

        let Some(path) = paths.into_iter().flatten().find(|p| p.exists()) else {
            crate::debug_log!("Mazegaki dictionary not found");
            return None;
        };

        match MazegakiDictionary::load(&path) {
            Ok(dict) => {
                crate::debug_log!("Loaded mazegaki dictionary: {} entries", dict.len());
                Some(Arc::new(dict))
            }
            Err(e) => {
                crate::debug_log!("Failed to load mazegaki dictionary: {}", e);
                None
            }
        }
    }

    /// 言語バーボタンのアイコン・テキストを更新通知
    pub(crate) fn notify_langbar_update(&self) {
        for button_ref in [&self.langbar_button, &self.langbar_inputmode] {
            if let Some(ref button) = *button_ref.borrow() {
                if let Ok(source) = button.cast::<ITfSource>() {
                    // LangBarButton は ITfSource を実装しており、内部で sink を管理している
                    // しかし外部から sink にアクセスする標準的な方法はないため、
                    // ITfLangBarItemMgr 経由で更新通知を行う
                    drop(source);
                }
            }
        }
        // ITfLangBarItemMgr を通じて全ボタンの更新を通知
        if let Some(ref thread_mgr) = *self.thread_mgr.borrow() {
            unsafe {
                if let Ok(langbar_mgr) = thread_mgr.cast::<ITfLangBarItemMgr>() {
                    // ボタンを一旦削除して再追加することで強制更新
                    // （ITfLangBarItemSink 経由の通知より確実）
                    for button_ref in [&self.langbar_button, &self.langbar_inputmode] {
                        if let Some(ref button) = *button_ref.borrow() {
                            if let Ok(item) = button.cast::<ITfLangBarItem>() {
                                let _ = langbar_mgr.RemoveItem(&item);
                                let _ = langbar_mgr.AddItem(&item);
                            }
                        }
                    }
                }
            }
        }
    }
}

impl Drop for TryCodeTextService {
    fn drop(&mut self) {
        crate::dll_release();
    }
}

impl ITfTextInputProcessor_Impl for TryCodeTextService_Impl {
    fn Activate(&self, ptim: Ref<'_, ITfThreadMgr>, tid: u32) -> Result<()> {
        let thread_mgr = ptim.clone().ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;

        *self.client_id.borrow_mut() = tid;
        *self.thread_mgr.borrow_mut() = Some(thread_mgr.clone());

        crate::debug_log!("Activate called, tid={}", tid);
        let config = TryCodeTextService::load_config();
        self.init_session(&config);
        self.apply_config(&config);

        // キーイベントシンクの登録
        unsafe {
            let keystroke_mgr: ITfKeystrokeMgr = thread_mgr.cast()?;
            let this_unknown: IUnknown = self.to_interface();
            let this: ITfKeyEventSink = this_unknown.cast()?;
            keystroke_mgr.AdviseKeyEventSink(tid, &this, true)?;
            crate::debug_log!("AdviseKeyEventSink succeeded");
        }

        // ITfFunctionProvider の登録（Windows設定画面からの設定起動用）
        unsafe {
            let source: ITfSourceSingle = thread_mgr.cast()?;
            let provider = crate::function_provider::TryCodeFunctionProvider;
            let provider_unknown: IUnknown = provider.into();
            let _ = source.AdviseSingleSink(
                tid,
                &ITfFunctionProvider::IID,
                &provider_unknown,
            );
        }

        // IME off で起動（Alt+` で ON に切り替え）

        // 言語バーボタンの追加（独自GUID + GUID_LBI_INPUTMODE の2つ）
        match language_bar::add_langbar_buttons(&thread_mgr, self.is_open.clone()) {
            Ok((button, inputmode)) => {
                *self.langbar_button.borrow_mut() = Some(button);
                *self.langbar_inputmode.borrow_mut() = Some(inputmode);
            }
            Err(_) => {}
        }

        Ok(())
    }

    fn Deactivate(&self) -> Result<()> {
        self.composition.clear();
        *self.session.lock().unwrap() = None;
        self.clear_windows();
        crate::ime_indicator::dismiss();

        // 言語バーボタンの削除
        if let Some(ref thread_mgr) = *self.thread_mgr.borrow() {
            if let Some(ref button) = *self.langbar_button.borrow() {
                let _ = language_bar::remove_langbar_button(thread_mgr, button);
            }
            if let Some(ref button) = *self.langbar_inputmode.borrow() {
                let _ = language_bar::remove_langbar_button(thread_mgr, button);
            }
        }
        *self.langbar_button.borrow_mut() = None;
        *self.langbar_inputmode.borrow_mut() = None;

        // ITfFunctionProvider の解除
        if let Some(ref thread_mgr) = *self.thread_mgr.borrow() {
            unsafe {
                if let Ok(source) = thread_mgr.cast::<ITfSourceSingle>() {
                    let tid = *self.client_id.borrow();
                    let _ = source.UnadviseSingleSink(tid, &ITfFunctionProvider::IID);
                }
            }
        }

        // キーイベントシンクの解除
        if let Some(ref thread_mgr) = *self.thread_mgr.borrow() {
            unsafe {
                let keystroke_mgr: ITfKeystrokeMgr = thread_mgr.cast()?;
                let tid = *self.client_id.borrow();
                let _ = keystroke_mgr.UnadviseKeyEventSink(tid);
            }
        }

        *self.thread_mgr.borrow_mut() = None;
        *self.client_id.borrow_mut() = 0;

        Ok(())
    }
}

impl ITfCompositionSink_Impl for TryCodeTextService_Impl {
    fn OnCompositionTerminated(
        &self,
        ecwrite: u32,
        pcomposition: Ref<'_, ITfComposition>,
    ) -> Result<()> {
        self.composition.clear();
        // アプリ側が入力中のコンポジションを終了した場合（クリックでの移動など）は、
        // 読み・候補を破棄して、本文に残る未確定文字列（△ と読み・候補）も消す
        // （CorvusSKK・tsf-tutcode と同じ扱い）。自分で終了した場合は Session は既に
        // 未確定文字列を持っていないので、何もしない（確定直後のヘルプを消さない）。
        let was_composing = match self.session.try_lock() {
            Ok(mut guard) => match guard.as_mut() {
                Some(session) if session.is_composing() => {
                    session.reset();
                    true
                }
                _ => false,
            },
            Err(_) => false,
        };
        if was_composing {
            if let Some(composition) = pcomposition.as_ref() {
                unsafe {
                    if let Ok(range) = composition.GetRange() {
                        let _ = range.SetText(ecwrite, 0, &[]);
                    }
                }
            }
            self.clear_windows();
        }
        Ok(())
    }
}
