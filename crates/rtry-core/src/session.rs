//! フロントエンド非依存の入力セッション
//!
//! 入力コンテキスト 1 つ分の状態（打鍵の途中状態、前置型交ぜ書き変換の読みと候補、ストロークヘルプ）を
//! 持ち、キー入力を受けて確定文字列・未確定文字列・候補一覧・ヘルプを返す。
//! フロントエンド（Fcitx5 / TSF）はキーを [`Key`] に変換して [`Session::handle_key`] に
//! 渡し、結果を画面に反映するだけでよい。
//!
//! # 前置型交ぜ書き変換
//!
//! 1. `fj` で読みの入力を始める（未確定文字列に `△` が出る）
//! 2. 読みを打つ（直接入力できる漢字を混ぜてよい。活用語は活用形のまま打つ）
//! 3. Space で変換する（プレフィックスキーが Space でも、読みの入力中は 3 ストローク入力より変換を優先する）
//! 4. 候補を選ぶ（確定すると、その文字の打ち方をストロークヘルプとして表示する）
//!
//! 変換の開始キーと読みの扱い（全長固定）は tc2 と漢直Win の前置型に合わせている。

use std::sync::Arc;

use crate::engine::{Engine, EngineOutput, EngineState};
use crate::mazegaki::MazegakiDictionary;
use crate::table::{SpecialFunction, TryCodeTable};

/// 候補一覧の 1 ページあたりの候補数
pub const PAGE_SIZE: usize = 10;

/// 文字ヘルプ用に覚えておく確定文字列の最大文字数
const MAX_RECENT_CHARS: usize = 10;

/// 読みの入力中・変換中を示すマーク（未確定文字列の先頭に表示する）
const MAZEGAKI_MARK: &str = "△";

/// フロントエンドから渡すキー（押下のみ。修飾キー単体は渡さない）
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Key {
    /// 修飾なしの印字可能キー（Space は `Char(' ')`）
    Char(char),
    ShiftSpace,
    Backspace,
    Enter,
    Escape,
    Up,
    Down,
    PageUp,
    PageDown,
    /// 上記以外のキー（Ctrl/Alt/Shift 付きを含む）
    Other,
}

/// 未確定文字列
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Preedit<'a> {
    /// 先頭に表示するマーク（交ぜ書き変換中でなければ空）
    pub mark: &'static str,
    /// 読み、または選択中の候補
    pub text: &'a str,
    /// `text` が選択中の候補なら true（強調表示する）
    pub converting: bool,
}

/// 交ぜ書き変換の状態
#[derive(Clone)]
enum Mazegaki {
    Off,
    /// 読みの入力中
    Reading(String),
    /// 候補の選択中（`candidates` は空でない）
    Selecting {
        reading: String,
        candidates: Vec<String>,
        selected: usize,
    },
}

/// 入力セッション
#[derive(Clone)]
pub struct Session {
    engine: Engine,
    dict: Option<Arc<MazegakiDictionary>>,
    mazegaki: Mazegaki,
    /// 候補を選ぶキー（キー配列の 3 段目）
    labels: [char; PAGE_SIZE],
    /// フロントエンドがまだ取り出していない確定文字列
    commit: String,
    /// 最近確定した文字列（文字ヘルプで、カーソルの前の文字を取得できないときに使う）
    recent: String,
    /// 表示中のストロークヘルプ
    help: Option<String>,
    /// 直前の操作でヘルプを表示し直したか
    help_is_new: bool,
    /// 最後に表示したストロークヘルプ（再表示用）
    last_help: Option<String>,
    /// 文字ヘルプの要求があり、フロントエンドからカーソルの前の文字を待っている
    wants_char_help: bool,
}

impl Session {
    pub fn new(
        table: Arc<TryCodeTable>,
        dict: Option<Arc<MazegakiDictionary>>,
        ext_prefix_key: char,
    ) -> Self {
        let mut labels = [' '; PAGE_SIZE];
        labels.copy_from_slice(&table.key_layout_40()[20..30]);
        Session {
            engine: Engine::with_shared_table(table, ext_prefix_key),
            dict,
            mazegaki: Mazegaki::Off,
            labels,
            commit: String::new(),
            recent: String::new(),
            help: None,
            help_is_new: false,
            last_help: None,
            wants_char_help: false,
        }
    }

    /// キーを処理する。戻り値はキーを消費したかどうか
    /// （false ならフロントエンドはキーをアプリケーションに渡す）
    ///
    /// 処理後に [`Session::wants_char_help`] が true なら、フロントエンドは
    /// [`Session::show_char_help`] を呼ぶ。
    pub fn handle_key(&mut self, key: Key) -> bool {
        self.help_is_new = false;
        self.wants_char_help = false;
        let shown_help = self.help.take();
        let consumed = self.dispatch_key(key);
        // ヘルプは次の入力まで表示する。打鍵の途中（まだ何も入力されていない）なら消さない
        if self.help.is_none() && self.engine.has_pending_stroke() {
            self.help = shown_help;
        }
        consumed
    }

    fn dispatch_key(&mut self, key: Key) -> bool {
        if matches!(self.mazegaki, Mazegaki::Selecting { .. }) && self.handle_selecting(key) {
            return true;
        }
        match key {
            // 打鍵になるのは配列のキー・プレフィックスキー・スペースだけ。
            // それ以外の文字は Enter や矢印と同じ扱い（打鍵の途中なら取り消して、アプリに渡す）
            Key::Char(c) if c == ' ' || self.engine.is_stroke_key(c) => self.handle_char(c),
            _ => self.handle_control(key),
        }
    }

    /// [`Session::handle_key`] がこのキーを消費するかどうかを、状態を変えずに調べる
    ///
    /// TSF の `OnTestKeyDown` のように、処理の前に消費するかどうかだけを問われる場合に使う。
    /// 複製したセッションで実際に処理するので、`handle_key` と判定がずれることは無い。
    pub fn would_consume(&self, key: Key) -> bool {
        self.clone().handle_key(key)
    }

    /// 未確定文字列があるか（交ぜ書き変換の読みの入力中・候補の選択中）
    pub fn is_composing(&self) -> bool {
        !matches!(self.mazegaki, Mazegaki::Off)
    }

    /// 打鍵の途中（次の打鍵を待っている）なら、これまでに打ったキー（途中でなければ空）
    pub fn pending_strokes(&self) -> String {
        let table = self.engine.table();
        let keys = table.key_layout_40();
        let prefix = self.engine.ext_prefix_key();
        match *self.engine.state() {
            EngineState::Idle => String::new(),
            EngineState::FirstStroke(i) => keys[i].to_string(),
            EngineState::PrefixStroke => prefix.to_string(),
            EngineState::ExtFirstStroke(i) => format!("{prefix}{}", keys[i]),
        }
    }

    /// 3 ストローク入力のプレフィックスキー
    pub fn ext_prefix_key(&self) -> char {
        self.engine.ext_prefix_key()
    }

    /// 確定文字列を取り出す（取り出すと空になる）
    pub fn take_commit(&mut self) -> String {
        std::mem::take(&mut self.commit)
    }

    /// 未確定文字列
    pub fn preedit(&self) -> Preedit<'_> {
        match &self.mazegaki {
            Mazegaki::Off => Preedit::default(),
            Mazegaki::Reading(reading) => Preedit {
                mark: MAZEGAKI_MARK,
                text: reading,
                converting: false,
            },
            Mazegaki::Selecting { candidates, selected, .. } => Preedit {
                mark: MAZEGAKI_MARK,
                text: &candidates[*selected],
                converting: true,
            },
        }
    }

    /// 候補一覧と選択中の候補の位置（候補の選択中でなければ None）
    pub fn candidates(&self) -> Option<(&[String], usize)> {
        match &self.mazegaki {
            Mazegaki::Selecting { candidates, selected, .. } => Some((candidates, *selected)),
            _ => None,
        }
    }

    /// 候補を選ぶキー（ページ内の位置順）
    pub fn candidate_labels(&self) -> &[char; PAGE_SIZE] {
        &self.labels
    }

    /// 候補を位置で指定して確定する（マウスでの選択用）
    pub fn select_candidate(&mut self, index: usize) {
        if let Mazegaki::Selecting { candidates, selected, .. } = &mut self.mazegaki
            && index < candidates.len()
        {
            *selected = index;
            self.commit_preedit();
        }
    }

    /// 未確定文字列をそのまま確定する（入力メソッドの切り替え時など）
    ///
    /// 候補を確定したときは、次から直接入力できるようにその打ち方を表示する。
    pub fn commit_preedit(&mut self) {
        self.engine.reset();
        let Preedit { text, converting, .. } = self.preedit();
        let text = text.to_string();
        if converting {
            self.show_help(self.engine.table().stroke_help(&text));
        }
        self.commit_text(&text);
        self.mazegaki = Mazegaki::Off;
    }

    /// 打鍵の途中状態と未確定文字列を破棄する（フォーカス移動時など）
    pub fn reset(&mut self) {
        self.engine.reset();
        self.mazegaki = Mazegaki::Off;
        self.recent.clear();
        self.help = None;
        self.wants_char_help = false;
    }

    /// 表示するストロークヘルプ（無ければ None）
    pub fn help(&self) -> Option<&str> {
        self.help.as_deref()
    }

    /// 直前の操作（キー、または [`Session::show_char_help`]）がヘルプを表示し直したか
    ///
    /// ヘルプを時間で自動的に閉じるフロントエンドが、閉じた後に同じ内容を
    /// 出し直すべきかどうかを判断するのに使う。
    pub fn help_is_new(&self) -> bool {
        self.help_is_new
    }

    /// 直前のキーが文字ヘルプの要求で、カーソルの前の文字を待っているか
    pub fn wants_char_help(&self) -> bool {
        self.wants_char_help
    }

    /// カーソルの前の文字の打ち方を表示する。
    /// フロントエンドが文字を取得できなければ `None` を渡す（最後に確定した文字を使う）
    pub fn show_char_help(&mut self, before_cursor: Option<char>) {
        self.wants_char_help = false;
        if let Some(ch) = before_cursor.or(self.recent.chars().next_back()) {
            self.show_help(self.engine.table().stroke_help(ch.encode_utf8(&mut [0; 4])));
        }
    }

    fn show_help(&mut self, help: String) {
        if !help.is_empty() {
            self.last_help = Some(help.clone());
            self.help = Some(help);
            self.help_is_new = true;
        }
    }

    fn commit_text(&mut self, s: &str) {
        self.commit.push_str(s);
        self.recent.push_str(s);
        let excess = self.recent.chars().count().saturating_sub(MAX_RECENT_CHARS);
        if let Some((start, _)) = self.recent.char_indices().nth(excess) {
            self.recent.drain(..start);
        }
    }

    fn handle_char(&mut self, c: char) -> bool {
        // 読みの入力中の Space は変換の開始。読みの入力中に 3 ストローク入力はまず使わないので、
        // プレフィックスキーが Space でも変換を優先する（打鍵の途中なら「キー + Space」のまま）
        if c == ' ' && matches!(self.mazegaki, Mazegaki::Reading(_)) && !self.engine.has_pending_stroke() {
            self.convert();
            return true;
        }
        match self.engine.process_key(c) {
            EngineOutput::Commit(s) => {
                self.input(&s);
                true
            }
            // プレフィックスキーでない Space
            EngineOutput::PassThrough => false,
            EngineOutput::SpecialAction(func) => {
                self.handle_special(func);
                true
            }
            EngineOutput::Composing(_) | EngineOutput::Clear | EngineOutput::Consumed => true,
        }
    }

    /// 入力された文字列を、読みの入力中なら読みに加え、それ以外は確定する
    fn input(&mut self, s: &str) {
        match &mut self.mazegaki {
            Mazegaki::Reading(reading) => reading.push_str(s),
            _ => self.commit_text(s),
        }
    }

    fn handle_special(&mut self, func: SpecialFunction) {
        match func {
            SpecialFunction::MazegakiConvert => {
                if matches!(self.mazegaki, Mazegaki::Off) && self.dict.is_some() {
                    self.mazegaki = Mazegaki::Reading(String::new());
                }
            }
            SpecialFunction::Cancel => self.mazegaki = Mazegaki::Off,
            // 読みの入力中は読みの最後の文字、それ以外はカーソルの前の文字を対象にする
            SpecialFunction::CharHelp(true) => match &self.mazegaki {
                Mazegaki::Reading(reading) if !reading.is_empty() => {
                    let last = reading.chars().next_back();
                    self.show_char_help(last);
                }
                _ => self.wants_char_help = true,
            },
            SpecialFunction::CharHelp(false) => {
                if let Some(help) = self.last_help.clone() {
                    self.show_help(help);
                }
            }
            _ => {}
        }
    }

    /// 文字にならないキーの処理（候補の選択中を除く）
    fn handle_control(&mut self, key: Key) -> bool {
        let had_pending_stroke = self.engine.has_pending_stroke();
        self.engine.reset();
        // 打鍵の途中の BS は、その打鍵を取り消すだけ
        if had_pending_stroke && key == Key::Backspace {
            return true;
        }
        let Mazegaki::Reading(reading) = &mut self.mazegaki else {
            // アプリが 1 文字消すので、覚えている確定文字列も合わせる
            if key == Key::Backspace {
                self.recent.pop();
            }
            return false;
        };
        match key {
            Key::Backspace => {
                // 読みが空なら読みの入力をやめる
                if reading.pop().is_none() {
                    self.mazegaki = Mazegaki::Off;
                }
                true
            }
            Key::Enter => {
                self.commit_preedit();
                true
            }
            Key::Escape => {
                self.mazegaki = Mazegaki::Off;
                true
            }
            // 読みをそのまま確定して、キーはアプリに渡す
            _ => {
                self.commit_preedit();
                false
            }
        }
    }

    /// 読みを変換して候補の選択に移る。候補が無ければ読みの入力を続ける
    fn convert(&mut self) {
        let (Mazegaki::Reading(reading), Some(dict)) = (&mut self.mazegaki, &self.dict) else {
            return;
        };
        if let Some(candidates) = dict.find_whole_match(reading) {
            self.mazegaki = Mazegaki::Selecting {
                reading: std::mem::take(reading),
                candidates,
                selected: 0,
            };
        }
    }

    /// 候補の選択中のキー処理。
    /// false を返したときは候補を確定済みで、キーは通常どおり処理する
    fn handle_selecting(&mut self, key: Key) -> bool {
        let Mazegaki::Selecting { reading, candidates, selected } = &mut self.mazegaki else {
            return false;
        };
        let len = candidates.len();
        let page_start = *selected / PAGE_SIZE * PAGE_SIZE;
        match key {
            Key::Char(' ') | Key::Down => *selected = (*selected + 1) % len,
            Key::ShiftSpace | Key::Up => *selected = (*selected + len - 1) % len,
            // 次のページの先頭（最後のページからは最初のページへ）
            Key::PageDown => {
                *selected = if page_start + PAGE_SIZE < len { page_start + PAGE_SIZE } else { 0 };
            }
            // 前のページの先頭（最初のページからは最後のページへ）
            Key::PageUp => {
                *selected = page_start.checked_sub(PAGE_SIZE).unwrap_or((len - 1) / PAGE_SIZE * PAGE_SIZE);
            }
            Key::Enter => self.commit_preedit(),
            // 読みの入力に戻る
            Key::Escape | Key::Backspace => {
                self.mazegaki = Mazegaki::Reading(std::mem::take(reading));
            }
            Key::Char(c) if self.labels.contains(&c) => {
                let offset = self.labels.iter().position(|&l| l == c).unwrap_or(0);
                // 候補の無い位置のキーなら、選択中の候補を確定する
                if page_start + offset < len {
                    *selected = page_start + offset;
                }
                self.commit_preedit();
            }
            _ => {
                self.commit_preedit();
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/try.tbl");

    const DICT: &str = "\
きしゃ /記者/汽車/貴社/
記しゃ /記者/
あきらめ― /諦め/
こう /高/校/項/甲/光/公/工/交/功/効/口/向/幸/
";

    fn session() -> Session {
        let table = TryCodeTable::load(TABLE_PATH).expect("failed to load try.tbl");
        let dict = MazegakiDictionary::parse(DICT);
        Session::new(Arc::new(table), Some(Arc::new(dict)), ' ')
    }

    /// 文字列を入力するキー列を返す（テーブルに無い文字があれば panic）
    fn strokes(table: &TryCodeTable, text: &str) -> String {
        use crate::table::StrokeSequence;
        let keys = table.key_layout_40();
        text.chars()
            .map(|ch| match table.reverse_lookup(&ch.to_string()).first() {
                Some(StrokeSequence::TwoStroke(i, j)) => format!("{}{}", keys[*i], keys[*j]),
                Some(StrokeSequence::ThreeStroke(i, j)) => format!(" {}{}", keys[*i], keys[*j]),
                None => panic!("no stroke for {ch}"),
            })
            .collect()
    }

    /// キー列を打って、消費されたかどうかの列と確定文字列を返す
    fn type_keys(s: &mut Session, keys: &str) -> (Vec<bool>, String) {
        let consumed = keys.chars().map(|c| s.handle_key(Key::Char(c))).collect();
        (consumed, s.take_commit())
    }

    /// 文字列を打鍵して入力する。確定文字列を返す
    fn type_text(s: &mut Session, text: &str) -> String {
        let keys = strokes(&s.engine.table(), text);
        let (consumed, commit) = type_keys(s, &keys);
        assert!(consumed.iter().all(|&c| c), "all strokes for {text:?} must be consumed");
        commit
    }

    /// 読みを入力して変換を開始する（fj → 読み → Space）
    fn convert(s: &mut Session, reading: &str) {
        type_keys(s, "fj");
        assert_eq!(type_text(s, reading), "", "読みは確定されない");
        assert_eq!(type_keys(s, " "), (vec![true], String::new()));
    }

    fn preedit(s: &Session) -> (String, bool) {
        let p = s.preedit();
        (format!("{}{}", p.mark, p.text), p.converting)
    }

    // --- 直接入力 ---

    #[test]
    fn two_stroke_commits_on_second_key() {
        let mut s = session();
        // 1 → q = ヲ (table.rs の test_known_characters と同じ位置)
        assert_eq!(type_keys(&mut s, "1q"), (vec![true, true], "ヲ".to_string()));
    }

    #[test]
    fn three_stroke_with_space_prefix() {
        let mut s = session();
        // try.tbl の rtry 拡張: SPC 00 = ○
        assert_eq!(type_keys(&mut s, " 00"), (vec![true, true, true], "○".to_string()));
    }

    #[test]
    fn space_space_commits_space() {
        let mut s = session();
        assert_eq!(type_keys(&mut s, "  "), (vec![true, true], " ".to_string()));
    }

    #[test]
    fn key_outside_table_passes_through() {
        let mut s = session();
        assert_eq!(type_keys(&mut s, "-"), (vec![false], String::new()));
    }

    #[test]
    fn backspace_cancels_pending_stroke_only() {
        let mut s = session();
        assert!(s.handle_key(Key::Char('1')));
        assert!(s.handle_key(Key::Backspace), "打鍵の途中の BS は消費する");
        assert!(!s.handle_key(Key::Backspace), "待機中の BS はアプリに渡す");
        // 取り消し後は新しい打鍵として扱われる
        assert_eq!(type_keys(&mut s, "1q").1, "ヲ");
    }

    #[test]
    fn other_key_resets_pending_stroke_and_passes_through() {
        let mut s = session();
        assert!(s.handle_key(Key::Char('1')));
        assert!(!s.handle_key(Key::Other));
        assert_eq!(type_keys(&mut s, "1q").1, "ヲ");
    }

    #[test]
    fn key_outside_layout_cancels_pending_stroke_and_passes_through() {
        let mut s = session();
        // 1 打鍵目は捨てて、配列にないキーはアプリに渡す
        assert_eq!(type_keys(&mut s, "h-"), (vec![true, false], String::new()));
        // 打鍵の途中ではなくなっている
        assert_eq!(type_keys(&mut s, "hr"), (vec![true, true], "き".to_string()));
    }

    #[test]
    fn key_then_space_commits_key_with_any_prefix_key() {
        let mut s = session();
        assert_eq!(type_keys(&mut s, "1 "), (vec![true, true], "1".to_string()));

        // プレフィックスキーが Space 以外でも、キー + Space とキー + プレフィックスキーはそのキーの文字
        let table = TryCodeTable::load(TABLE_PATH).expect("failed to load try.tbl");
        let dict = MazegakiDictionary::parse(DICT);
        let mut s = Session::new(Arc::new(table), Some(Arc::new(dict)), '-');
        assert_eq!(type_keys(&mut s, "1 "), (vec![true, true], "1".to_string()));
        assert_eq!(type_keys(&mut s, "1-"), (vec![true, true], "1".to_string()));
        // 待機中のスペースはアプリに渡し、読みの入力中のスペースは変換を始める
        assert_eq!(type_keys(&mut s, " "), (vec![false], String::new()));
        type_keys(&mut s, "fj");
        type_text(&mut s, "きしゃ");
        assert_eq!(type_keys(&mut s, " "), (vec![true], String::new()));
        assert!(s.candidates().is_some());
    }

    // --- 前置型交ぜ書き変換 ---

    #[test]
    fn reading_is_held_as_preedit() {
        let mut s = session();
        assert_eq!(type_keys(&mut s, "fj"), (vec![true, true], String::new()));
        assert_eq!(preedit(&s), ("△".to_string(), false));
        assert_eq!(type_text(&mut s, "きしゃ"), "");
        assert_eq!(preedit(&s), ("△きしゃ".to_string(), false));
        assert!(s.candidates().is_none());
    }

    #[test]
    fn space_converts_and_enter_commits() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        assert_eq!(preedit(&s), ("△記者".to_string(), true));
        let (candidates, selected) = s.candidates().unwrap();
        assert_eq!(candidates, ["記者", "汽車", "貴社"]);
        assert_eq!(selected, 0);

        assert!(s.handle_key(Key::Enter));
        assert_eq!(s.take_commit(), "記者");
        assert_eq!(preedit(&s), (String::new(), false));
        assert!(s.candidates().is_none());
    }

    #[test]
    fn reading_may_contain_kanji() {
        let mut s = session();
        convert(&mut s, "記しゃ");
        assert_eq!(s.candidates().unwrap().0, ["記者"]);
    }

    #[test]
    fn inflected_word_is_converted_as_typed() {
        let mut s = session();
        convert(&mut s, "あきらめない");
        assert_eq!(s.candidates().unwrap().0, ["諦めない"]);
    }

    #[test]
    fn only_the_whole_reading_is_converted() {
        let mut s = session();
        // 末尾の「きしゃ」だけには一致させない（前置型は読みの範囲が決まっている）
        convert(&mut s, "のきしゃ");
        assert!(s.candidates().is_none());
        assert_eq!(preedit(&s), ("△のきしゃ".to_string(), false), "候補が無ければ読みの入力を続ける");
        assert!(s.handle_key(Key::Char(' ')));
        assert_eq!(preedit(&s), ("△のきしゃ".to_string(), false), "Space は読みに加えない");
    }

    #[test]
    fn space_in_reading_converts_even_if_it_is_prefix_key() {
        let mut s = session(); // プレフィックスキーは Space
        type_keys(&mut s, "fj");
        type_text(&mut s, "きしゃ");
        // 3 ストローク入力のプレフィックスにはならず、Space 1 回で変換する
        assert_eq!(type_keys(&mut s, " "), (vec![true], String::new()));
        assert_eq!(s.candidates().unwrap().0, ["記者", "汽車", "貴社"]);
        assert_eq!(preedit(&s), ("△記者".to_string(), true));
    }

    #[test]
    fn key_then_space_in_reading_adds_key() {
        let mut s = session();
        type_keys(&mut s, "fj");
        type_text(&mut s, "きしゃ");
        // 打鍵の途中の Space は変換ではなく「キー + Space」（そのキーの文字）
        assert_eq!(type_keys(&mut s, "a "), (vec![true, true], String::new()));
        assert_eq!(preedit(&s), ("△きしゃa".to_string(), false));
        assert!(s.candidates().is_none());
    }

    #[test]
    fn space_and_arrows_move_selection() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        let selected = |s: &Session| s.candidates().unwrap().1;
        assert!(s.handle_key(Key::Char(' ')));
        assert_eq!(selected(&s), 1);
        assert!(s.handle_key(Key::Down));
        assert_eq!(selected(&s), 2);
        assert!(s.handle_key(Key::Down));
        assert_eq!(selected(&s), 0, "最後の次は最初");
        assert!(s.handle_key(Key::Up));
        assert_eq!(selected(&s), 2);
        assert!(s.handle_key(Key::ShiftSpace));
        assert_eq!(selected(&s), 1);
        assert_eq!(preedit(&s), ("△汽車".to_string(), true));
    }

    #[test]
    fn page_keys_move_between_pages() {
        let mut s = session();
        convert(&mut s, "こう"); // 13 候補 = 2 ページ
        let selected = |s: &Session| s.candidates().unwrap().1;
        assert!(s.handle_key(Key::PageDown));
        assert_eq!(selected(&s), 10);
        assert!(s.handle_key(Key::PageDown));
        assert_eq!(selected(&s), 0);
        assert!(s.handle_key(Key::PageUp));
        assert_eq!(selected(&s), 10);
        assert!(s.handle_key(Key::PageUp));
        assert_eq!(selected(&s), 0);
    }

    #[test]
    fn label_key_selects_within_current_page() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        assert!(s.handle_key(Key::Char('s'))); // a s d ... の 2 番目
        assert_eq!(s.take_commit(), "汽車");

        convert(&mut s, "こう");
        assert!(s.handle_key(Key::PageDown));
        assert!(s.handle_key(Key::Char('d'))); // 2 ページ目の 3 番目 = 13 番目
        assert_eq!(s.take_commit(), "幸");
    }

    #[test]
    fn other_stroke_commits_candidate_and_starts_next_input() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        // 1 はラベルではないので、候補を確定してから 1q の第 1 打鍵になる
        assert_eq!(type_keys(&mut s, "1q"), (vec![true, true], "記者ヲ".to_string()));
    }

    #[test]
    fn other_key_commits_candidate_and_passes_through() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        assert!(!s.handle_key(Key::Other));
        assert_eq!(s.take_commit(), "記者");
    }

    #[test]
    fn escape_returns_to_reading_then_discards() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        assert!(s.handle_key(Key::Escape));
        assert_eq!(preedit(&s), ("△きしゃ".to_string(), false));
        assert!(s.handle_key(Key::Escape));
        assert_eq!(preedit(&s), (String::new(), false));
        assert_eq!(s.take_commit(), "");
        assert!(!s.handle_key(Key::Escape), "変換中でなければアプリに渡す");
    }

    #[test]
    fn backspace_edits_reading() {
        let mut s = session();
        type_keys(&mut s, "fj");
        type_text(&mut s, "きし");
        assert!(s.handle_key(Key::Backspace));
        assert_eq!(preedit(&s), ("△き".to_string(), false));
        assert!(s.handle_key(Key::Backspace));
        assert_eq!(preedit(&s), ("△".to_string(), false));
        assert!(s.handle_key(Key::Backspace), "読みが空なら読みの入力をやめる");
        assert_eq!(preedit(&s), (String::new(), false));
        assert!(!s.handle_key(Key::Backspace));
    }

    #[test]
    fn enter_commits_reading_as_is() {
        let mut s = session();
        type_keys(&mut s, "fj");
        type_text(&mut s, "きしゃ");
        assert!(s.handle_key(Key::Enter));
        assert_eq!(s.take_commit(), "きしゃ");
        assert_eq!(preedit(&s), (String::new(), false));
    }

    #[test]
    fn other_key_commits_reading_and_passes_through() {
        let mut s = session();
        type_keys(&mut s, "fj");
        type_text(&mut s, "きしゃ");
        assert!(!s.handle_key(Key::Other));
        assert_eq!(s.take_commit(), "きしゃ");
    }

    #[test]
    fn key_outside_layout_commits_reading_and_passes_through() {
        let mut s = session();
        type_keys(&mut s, "fj");
        type_text(&mut s, "きしゃ");
        assert_eq!(type_keys(&mut s, "-"), (vec![false], "きしゃ".to_string()));
        assert_eq!(preedit(&s), (String::new(), false));
    }

    #[test]
    fn cancel_stroke_discards_reading() {
        let mut s = session();
        type_keys(&mut s, "fj");
        type_text(&mut s, "きしゃ");
        type_keys(&mut s, "66"); // try.tbl の 66 = @! (中止)
        assert_eq!(preedit(&s), (String::new(), false));
        assert_eq!(s.take_commit(), "");
    }

    #[test]
    fn select_candidate_commits_by_index() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        s.select_candidate(2);
        assert_eq!(s.take_commit(), "貴社");
        s.select_candidate(0); // 選択中でなければ何もしない
        assert_eq!(s.take_commit(), "");
    }

    #[test]
    fn reset_discards_everything() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        s.reset();
        assert_eq!(preedit(&s), (String::new(), false));
        assert_eq!(s.take_commit(), "");
    }

    #[test]
    fn mazegaki_is_disabled_without_dictionary() {
        let table = TryCodeTable::load(TABLE_PATH).unwrap();
        let mut s = Session::new(Arc::new(table), None, ' ');
        assert_eq!(type_keys(&mut s, "fj"), (vec![true, true], String::new()));
        assert_eq!(preedit(&s), (String::new(), false));
    }

    // --- ストロークヘルプ ---

    #[test]
    fn char_help_shows_stroke_of_char_before_cursor() {
        let mut s = session();
        type_keys(&mut s, "55"); // try.tbl の 55 = @H (文字ヘルプ)
        assert!(s.wants_char_help());
        assert_eq!(s.help(), None);
        s.show_char_help(Some('ヲ'));
        assert!(!s.wants_char_help());
        assert_eq!(s.help(), Some("ヲ:1 → q"));
    }

    #[test]
    fn char_help_falls_back_to_last_committed_char() {
        let mut s = session();
        type_keys(&mut s, "55");
        s.show_char_help(None);
        assert_eq!(s.help(), None, "まだ何も確定していなければ表示しない");

        type_keys(&mut s, "1q55");
        s.show_char_help(None);
        assert_eq!(s.help(), Some("ヲ:1 → q"));
    }

    #[test]
    fn char_help_in_reading_uses_last_char_of_reading() {
        let mut s = session();
        type_keys(&mut s, "fj1q55");
        assert!(!s.wants_char_help());
        assert_eq!(s.help(), Some("ヲ:1 → q"));
        assert_eq!(preedit(&s), ("△ヲ".to_string(), false));
    }

    #[test]
    fn help_is_shown_until_next_input() {
        let mut s = session();
        type_keys(&mut s, "55");
        s.show_char_help(Some('ヲ'));
        type_keys(&mut s, "1");
        assert_eq!(s.help(), Some("ヲ:1 → q"), "打鍵の途中では消さない");
        type_keys(&mut s, "q");
        assert_eq!(s.help(), None);

        type_keys(&mut s, "55");
        s.show_char_help(Some('ヲ'));
        s.handle_key(Key::Other);
        assert_eq!(s.help(), None);
    }

    #[test]
    fn last_help_can_be_shown_again() {
        let mut s = session();
        type_keys(&mut s, "44"); // try.tbl の 44 = @h (ヘルプの再表示)
        assert_eq!(s.help(), None);
        type_keys(&mut s, "55");
        s.show_char_help(Some('ヲ'));
        type_keys(&mut s, "1q");
        assert_eq!(s.help(), None);
        type_keys(&mut s, "44");
        assert_eq!(s.help(), Some("ヲ:1 → q"));
    }

    #[test]
    fn committing_candidate_shows_its_strokes() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        assert!(s.handle_key(Key::Enter));
        assert_eq!(s.help(), Some("記:y → i  者:i → r"));

        // 読みをそのまま確定したときは表示しない
        type_keys(&mut s, "fj");
        type_text(&mut s, "きしゃ");
        assert_eq!(s.help(), None);
        assert!(s.handle_key(Key::Enter));
        assert_eq!(s.help(), None);
    }

    #[test]
    fn char_help_fallback_follows_backspace() {
        let mut s = session();
        type_keys(&mut s, "1q");
        type_text(&mut s, "記");
        assert!(!s.handle_key(Key::Backspace)); // アプリが「記」を消す
        type_keys(&mut s, "55");
        s.show_char_help(None);
        assert_eq!(s.help(), Some("ヲ:1 → q"));
    }

    // --- 消費するかどうかの事前判定 ---

    #[test]
    fn would_consume_matches_handle_key_without_changing_state() {
        let mut s = session();
        // 待機中 → 打鍵の途中 → 読みの入力中 → 候補の選択中、の各状態で確認する
        let steps = [
            // 待機中、打鍵の途中
            Key::Char('-'),
            Key::Backspace,
            Key::Char('1'),
            Key::Backspace,
            // 読みの入力中（読みが空のときの Space、打鍵の途中の Space、BS を含む）
            Key::Char('f'),
            Key::Char('j'),
            Key::Char(' '),
            Key::Char('h'),
            Key::Char('r'),
            Key::Char('j'),
            Key::Char('s'),
            Key::Char('t'),
            Key::Char('t'),
            Key::Char('a'),
            Key::Char(' '),
            Key::Backspace,
            // Space で変換して候補の選択中へ。Escape で読みの入力に戻る
            Key::Char(' '),
            Key::Char(' '),
            Key::Down,
            Key::Escape,
            // 配列にないキーは読みを確定してアプリに渡す
            Key::Char('-'),
            // 候補の選択中の Other は候補を確定してアプリに渡す
            Key::Char('f'),
            Key::Char('j'),
            Key::Char('h'),
            Key::Char('r'),
            Key::Char('j'),
            Key::Char('s'),
            Key::Char('t'),
            Key::Char('t'),
            Key::Char(' '),
            Key::Other,
            Key::Escape,
        ];
        // (読みの入力中か, 候補の選択中か, 打鍵の途中か)
        let state = |s: &Session| (s.is_composing(), s.candidates().is_some(), s.engine.has_pending_stroke());
        let mut visited = Vec::new();
        for key in steps {
            visited.push(state(&s));
            let before = (preedit(&s), s.candidates().map(|(c, i)| (c.to_vec(), i)));
            let expected = s.would_consume(key);
            let after = (preedit(&s), s.candidates().map(|(c, i)| (c.to_vec(), i)));
            assert_eq!(before, after, "would_consume({key:?}) must not change state");
            assert_eq!(s.take_commit(), "", "would_consume({key:?}) must not commit");
            assert_eq!(s.handle_key(key), expected, "key: {key:?}");
            s.take_commit();
        }
        // 手順の途中で読みの入力が終わって、以降を待機中のまま確認していないこと
        for expected in [
            (false, false, false),
            (false, false, true),
            (true, false, false),
            (true, false, true),
            (true, true, false),
        ] {
            assert!(visited.contains(&expected), "state {expected:?} is not covered");
        }
    }

    #[test]
    fn is_composing_while_reading_or_selecting() {
        let mut s = session();
        assert!(!s.is_composing());
        type_keys(&mut s, "fj");
        assert!(s.is_composing());
        type_text(&mut s, "きしゃ");
        type_keys(&mut s, " ");
        assert!(s.is_composing());
        s.handle_key(Key::Enter);
        assert!(!s.is_composing());
    }

    #[test]
    fn help_is_new_only_when_shown_again() {
        let mut s = session();
        type_keys(&mut s, "55");
        assert!(!s.help_is_new());
        s.show_char_help(Some('ヲ'));
        assert!(s.help_is_new());
        type_keys(&mut s, "4");
        assert!(!s.help_is_new(), "打鍵の途中で残っているだけなら新規ではない");
        assert_eq!(s.help(), Some("ヲ:1 → q"));
        type_keys(&mut s, "4");
        assert!(s.help_is_new(), "44 での再表示は新規");
    }
}
