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
//! 4. 候補一覧に出る打ち方（例: `記者 yi ir`）を見て、入れたい候補の字を打つ。
//!    打った字と合う候補が 1 つに決まって打ち終えたら確定する。打っている途中も候補一覧は変えない
//!    （見ている打ち方の位置が動かないように）。確定した候補の打ち方は `44` で表示できる
//!
//! 変換して確定するのではなく打たせるのは、打ち方を憶えるため。読みと共通する前後の部分
//! （直接入力した字や活用語尾）と、打ち方の無い字は打たなくてよい。打つ字が無い候補と、
//! 打ち終えても候補が 1 つに決まらないときは、↑↓ で選んで Enter で確定する。
//!
//! 変換の開始キーと読みの扱い（全長固定）は tc2 と漢直Win の前置型に合わせている。

use std::ops::Range;
use std::sync::Arc;

use crate::engine::{Engine, EngineOutput, EngineState};
use crate::mazegaki::MazegakiDictionary;
use crate::table::{SpecialFunction, TryCodeTable};

/// 候補一覧の 1 ページあたりの候補数
pub const PAGE_SIZE: usize = 10;

/// 文字ヘルプ用に覚えておく確定文字列の最大文字数
const MAX_RECENT_CHARS: usize = 10;

/// 読みの入力中・候補の選択中を示すマーク（未確定文字列の先頭に表示する）
const MAZEGAKI_MARK: &str = "△";

/// フロントエンドから渡すキー（押下のみ。修飾キー単体は渡さない）
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Key {
    /// 修飾なしの印字可能キー（Space は `Char(' ')`）
    Char(char),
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
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Preedit {
    /// 先頭に表示するマーク（交ぜ書き変換中でなければ空）
    pub mark: &'static str,
    /// 読み、または候補の選択中に打ち終えた部分
    pub text: String,
}

/// 候補一覧（表示用）
#[derive(Debug, Clone, PartialEq)]
pub struct Candidates<'a> {
    /// 候補と打ち方を並べた行（例: `記者 yi ir`）
    pub lines: Vec<&'a str>,
    /// 選択中の候補の位置（表示するページもこれで決める）
    pub selected: usize,
    /// 選択中の候補を強調表示するか（↑↓ などで候補を選んだときだけ）
    pub highlight: bool,
}

/// 交ぜ書き変換の状態
#[derive(Clone)]
enum Mazegaki {
    Off,
    /// 読みの入力中
    Reading(String),
    /// 候補の選択中
    Selecting(Selection),
}

/// 変換の候補
struct Candidate {
    text: String,
    /// 打つ範囲（読みと共通する前後の部分を除いた、`text` の中の文字の位置）
    body: Range<usize>,
    /// 打つ字と、その字の終わりの位置（`text` の中での文字数）。
    /// 打つ範囲のうち、打ち方の無い字は含まない
    keys: Vec<(char, usize)>,
    /// 候補一覧に出す行（候補と、打つ範囲の字ごとのキー列。例: `記者 yi ir`）。
    /// 打っている途中でも変えない（見ている打ち方の位置が動かないように）
    line: String,
}

impl Candidate {
    /// `prefix` は 3 ストローク入力のプレフィックスキーの表示
    fn new(text: String, reading: &str, table: &TryCodeTable, prefix: char) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let reading: Vec<char> = reading.chars().collect();
        let common_prefix = chars.iter().zip(&reading).take_while(|(a, b)| a == b).count();
        let common_suffix = chars
            .iter()
            .rev()
            .zip(reading.iter().rev())
            .take(chars.len().min(reading.len()) - common_prefix)
            .take_while(|(a, b)| a == b)
            .count();
        let body: Range<usize> = common_prefix..chars.len() - common_suffix;

        let layout = table.key_layout_40();
        let mut keys = Vec::new();
        let mut line = text.clone();
        for i in body.clone() {
            let strokes = table.reverse_lookup(chars[i].encode_utf8(&mut [0; 4]));
            line.push(' ');
            if strokes.is_empty() {
                line.push('?');
                continue;
            }
            keys.push((chars[i], i + 1));
            let strokes: Vec<String> = strokes.iter().map(|s| s.to_keys(layout, prefix)).collect();
            line.push_str(&strokes.join("/"));
        }
        Candidate { text, body, keys, line }
    }

    /// 打つ範囲の打ち方（確定した後に `44` で表示する）
    fn help(&self, table: &TryCodeTable) -> String {
        let body: String = self.text.chars().take(self.body.end).skip(self.body.start).collect();
        table.stroke_help(&body)
    }

    /// 打った字の並び `typed` が、この候補の打つ字の先頭と合うか
    fn matches(&self, typed: &[char]) -> bool {
        typed.len() <= self.keys.len() && self.keys.iter().zip(typed).all(|((k, _), t)| k == t)
    }
}

/// 候補の選択中の状態
#[derive(Clone)]
struct Selection {
    reading: String,
    /// 候補（打っている途中でも絞り込まない。並びも表示も変えない）。
    /// 変換した後は変わらないので、`Session::would_consume` での複製が安く済むように共有する
    candidates: Arc<[Candidate]>,
    /// 打った字（どれかの候補の打つ字の先頭と合う）
    typed: Vec<char>,
    /// 選択中の候補の位置
    selected: usize,
    /// ↑↓ などで候補を選んだか。選ぶまでは選択を強調表示せず、
    /// Enter では打った字と合う最初の候補（未確定文字列に出ているもの）を確定する
    chosen: bool,
}

impl Selection {
    /// 未確定文字列に出し、Enter で確定する候補の位置。
    /// ↑↓ などで選んでいればその候補（選んだ候補は必ず打った字と合う）。
    /// 選んでいなければ打ち終えた最初の候補、無ければ打った字と合う最初の候補。
    /// 何も打たず選んでもいなければ None（未確定文字列は読みのまま、Enter では確定しない）
    fn current(&self) -> Option<usize> {
        if self.chosen {
            return Some(self.selected);
        }
        if self.typed.is_empty() {
            return None;
        }
        self.candidates
            .iter()
            .position(|c| self.is_completed(c))
            .or_else(|| self.candidates.iter().position(|c| c.matches(&self.typed)))
    }

    /// `from` から `step` ずつ進めて、最初に打った字と合う候補の位置（`from` 自身も含む。一巡する）
    fn find_matching(&self, from: usize, step: isize) -> usize {
        let len = self.candidates.len() as isize;
        (0..len)
            .map(|n| (from as isize + n * step).rem_euclid(len) as usize)
            .find(|&i| self.candidates[i].matches(&self.typed))
            .unwrap_or(from)
    }

    /// 打つ字を打ち終えたか
    fn is_completed(&self, candidate: &Candidate) -> bool {
        candidate.matches(&self.typed) && candidate.keys.len() == self.typed.len()
    }
}

/// 入力セッション
#[derive(Clone)]
pub struct Session {
    engine: Engine,
    dict: Option<Arc<MazegakiDictionary>>,
    mazegaki: Mazegaki,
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
        Session {
            engine: Engine::with_shared_table(table, ext_prefix_key),
            dict,
            mazegaki: Mazegaki::Off,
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
    pub fn preedit(&self) -> Preedit {
        let text = match &self.mazegaki {
            Mazegaki::Off => return Preedit::default(),
            Mazegaki::Reading(reading) => reading.clone(),
            // Enter で確定する候補なら（打ち終えていれば）全体、打ち途中なら打ち終えた部分。
            // 対象が無いか、まだ何も打っていなければ読み
            Mazegaki::Selecting(sel) => match sel.current().map(|i| &sel.candidates[i]) {
                Some(candidate) if sel.is_completed(candidate) => candidate.text.clone(),
                Some(candidate) if !sel.typed.is_empty() => {
                    candidate.text.chars().take(candidate.keys[sel.typed.len() - 1].1).collect()
                }
                _ => sel.reading.clone(),
            },
        };
        Preedit { mark: MAZEGAKI_MARK, text }
    }

    /// 候補一覧。候補の選択中でなければ None
    pub fn candidates(&self) -> Option<Candidates<'_>> {
        let Mazegaki::Selecting(sel) = &self.mazegaki else {
            return None;
        };
        Some(Candidates {
            lines: sel.candidates.iter().map(|c| c.line.as_str()).collect(),
            selected: sel.selected,
            highlight: sel.chosen,
        })
    }

    /// 未確定文字列を確定する（入力メソッドの切り替え時など）
    ///
    /// 候補の選択中は読みを確定する（打たずに候補を入力できないようにする）。
    pub fn commit_preedit(&mut self) {
        self.engine.reset();
        match std::mem::replace(&mut self.mazegaki, Mazegaki::Off) {
            Mazegaki::Reading(reading) | Mazegaki::Selecting(Selection { reading, .. }) => {
                self.commit_text(&reading);
            }
            Mazegaki::Off => {}
        }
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
            // プレフィックスキーでない Space。候補の選択中は、どの候補にも合わない打鍵と同じく捨てる
            EngineOutput::PassThrough => matches!(self.mazegaki, Mazegaki::Selecting(_)),
            EngineOutput::SpecialAction(func) => {
                self.handle_special(func);
                true
            }
            EngineOutput::Composing(_) | EngineOutput::Clear | EngineOutput::Consumed => true,
        }
    }

    /// 入力された文字列を、読みの入力中なら読みに加え、候補の選択中なら候補の字として打ち、
    /// それ以外は確定する
    fn input(&mut self, s: &str) {
        match &mut self.mazegaki {
            Mazegaki::Reading(reading) => reading.push_str(s),
            Mazegaki::Selecting(_) => self.type_candidate(s),
            Mazegaki::Off => self.commit_text(s),
        }
    }

    /// 候補の字を打つ。どの候補にも合わなければ捨てる。
    /// 打った字と合う候補が 1 つだけになり、それを打ち終えたら確定する。
    /// 打ち終えた候補があっても、ほかに合う候補が残っていれば待つ
    /// （「簡單」の「單」のように打ち方の無い字があると、「簡」だけで打ち終えてしまうため）
    fn type_candidate(&mut self, s: &str) {
        let Mazegaki::Selecting(sel) = &mut self.mazegaki else {
            return;
        };
        let typed: Vec<char> = sel.typed.iter().copied().chain(s.chars()).collect();
        if !sel.candidates.iter().any(|c| c.matches(&typed)) {
            return;
        }
        sel.typed = typed;
        // 選んでいた候補と合わなくなったら選択を解く（強調表示をやめ、打った字と合う候補に任せる）
        if sel.chosen && !sel.candidates[sel.selected].matches(&sel.typed) {
            sel.chosen = false;
        }
        let unique = {
            let mut matching = (0..sel.candidates.len()).filter(|&i| sel.candidates[i].matches(&sel.typed));
            match (matching.next(), matching.next()) {
                (Some(i), None) if sel.is_completed(&sel.candidates[i]) => Some(i),
                _ => None,
            }
        };
        if let Some(index) = unique {
            self.commit_candidate(index);
        }
    }

    /// `index` 番目の候補を確定して交ぜ書き変換を終える。その打ち方は `44` で表示できるようにする
    fn commit_candidate(&mut self, index: usize) {
        let Mazegaki::Selecting(sel) = std::mem::replace(&mut self.mazegaki, Mazegaki::Off) else {
            return;
        };
        let candidate = &sel.candidates[index];
        self.commit_text(&candidate.text);
        let help = candidate.help(&self.engine.table());
        if !help.is_empty() {
            self.last_help = Some(help);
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
        let reading = match &mut self.mazegaki {
            Mazegaki::Reading(reading) => reading,
            Mazegaki::Selecting(_) => return self.handle_selecting(key),
            Mazegaki::Off => {
                // アプリが 1 文字消すので、覚えている確定文字列も合わせる
                if key == Key::Backspace {
                    self.recent.pop();
                }
                return false;
            }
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
            let table = self.engine.table();
            // Space は見えないので記号で表す
            let prefix = match self.engine.ext_prefix_key() {
                ' ' => '␣',
                key => key,
            };
            let candidates =
                candidates.into_iter().map(|c| Candidate::new(c, reading, &table, prefix)).collect();
            self.mazegaki = Mazegaki::Selecting(Selection {
                reading: std::mem::take(reading),
                candidates,
                typed: Vec::new(),
                selected: 0,
                chosen: false,
            });
        }
    }

    /// 候補の選択中の、打鍵にならないキーの処理（打鍵の途中状態は取り消し済み）。
    /// false を返したときは読みを確定済みで、キーはアプリに渡す
    fn handle_selecting(&mut self, key: Key) -> bool {
        let Mazegaki::Selecting(sel) = &mut self.mazegaki else {
            return false;
        };
        let len = sel.candidates.len();
        let page_start = sel.selected / PAGE_SIZE * PAGE_SIZE;
        // ↑↓ とページ送りは、打った字と合わない候補を飛ばす（合わない候補は確定できないため）
        let moved = match key {
            // まだ選んでいなければ、最初の ↑↓ は未確定文字列に出ている候補（無ければ先頭）を強調表示する
            Key::Down | Key::Up if !sel.chosen => Some(sel.current().unwrap_or(0)),
            Key::Down => Some(sel.find_matching(sel.selected + 1, 1)),
            Key::Up => Some(sel.find_matching(sel.selected + len - 1, -1)),
            // 次のページ（最後のページからは最初のページへ）
            Key::PageDown => {
                let next = if page_start + PAGE_SIZE < len { page_start + PAGE_SIZE } else { 0 };
                Some(sel.find_matching(next, 1))
            }
            // 前のページ（最初のページからは最後のページへ）
            Key::PageUp => {
                let prev = page_start.checked_sub(PAGE_SIZE).unwrap_or((len - 1) / PAGE_SIZE * PAGE_SIZE);
                Some(sel.find_matching(prev, 1))
            }
            _ => None,
        };
        if let Some(index) = moved {
            sel.selected = index;
            sel.chosen = true;
            return true;
        }
        match key {
            // 打つ字が残っている候補は確定しない（打たずに入力できないようにする）
            Key::Enter => {
                if let Some(index) = sel.current()
                    && sel.is_completed(&sel.candidates[index])
                {
                    self.commit_candidate(index);
                }
            }
            // 打った字を 1 字戻す。何も打っていなければ読みの入力に戻る
            Key::Backspace if sel.typed.pop().is_some() => {}
            Key::Escape | Key::Backspace => {
                self.mazegaki = Mazegaki::Reading(std::mem::take(&mut sel.reading));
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
こうこう /高校/高/硬膏/
ゆうすけ /祐介/佑介/雄介/
あ /婀/痾/
かんたん /簡単/簡單/
";

    fn session() -> Session {
        let table = TryCodeTable::load(TABLE_PATH).expect("failed to load try.tbl");
        let dict = MazegakiDictionary::parse(DICT);
        Session::new(Arc::new(table), Some(Arc::new(dict)), ' ')
    }

    /// 文字列を入力するキー列を返す（テーブルに無い文字があれば panic）
    fn strokes(table: &TryCodeTable, text: &str) -> String {
        text.chars()
            .map(|ch| match table.reverse_lookup(&ch.to_string()).first() {
                Some(stroke) => stroke.to_keys(table.key_layout_40(), ' '),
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

    fn preedit(s: &Session) -> String {
        let p = s.preedit();
        format!("{}{}", p.mark, p.text)
    }

    /// 候補一覧の行
    fn lines(s: &Session) -> Vec<String> {
        s.candidates().unwrap().lines.into_iter().map(str::to_string).collect()
    }

    /// 候補一覧の候補の文字列（行の先頭）
    fn texts(s: &Session) -> Vec<String> {
        lines(s).iter().map(|line| line.split(' ').next().unwrap().to_string()).collect()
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
        assert_eq!(preedit(&s), "△");
        assert_eq!(type_text(&mut s, "きしゃ"), "");
        assert_eq!(preedit(&s), "△きしゃ");
        assert!(s.candidates().is_none());
    }

    #[test]
    fn space_shows_candidates_with_strokes() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        assert_eq!(preedit(&s), "△きしゃ", "まだ何も打っていなければ読みのまま");
        assert_eq!(lines(&s), ["記者 yi ir", "汽車 6t hl", "貴社 /0 kx"]);
        assert_eq!(s.candidates().unwrap().selected, 0);
    }

    #[test]
    fn typing_keeps_candidates_and_commits_when_done() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        let before = lines(&s);
        assert_eq!(type_text(&mut s, "記"), "");
        assert_eq!(preedit(&s), "△記");
        assert_eq!(lines(&s), before, "打っている途中も候補一覧は変えない");
        assert_eq!(type_text(&mut s, "者"), "記者", "打ち終えたら確定する");
        assert_eq!(preedit(&s), "");
        assert!(s.candidates().is_none());
        assert_eq!(s.help(), None, "自分で打ったのでヘルプは出さない");
    }

    #[test]
    fn selection_is_highlighted_only_after_arrows() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        assert!(!s.candidates().unwrap().highlight, "選ぶまでは強調表示しない");
        assert!(s.handle_key(Key::Down));
        let candidates = s.candidates().unwrap();
        assert_eq!((candidates.selected, candidates.highlight), (0, true), "最初の ↓ は強調表示するだけ");
        assert!(s.handle_key(Key::Down));
        type_text(&mut s, "貴");
        assert_eq!(s.candidates().unwrap().selected, 1, "打っても選択は動かさない");
        assert_eq!(preedit(&s), "△貴", "未確定文字列は打った字と合う候補");
    }

    #[test]
    fn strokes_of_committed_candidate_are_shown_by_44() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        type_text(&mut s, "記者");
        type_keys(&mut s, "44");
        assert_eq!(s.help(), Some("記:y → i  者:i → r"));
    }

    #[test]
    fn stroke_matching_no_candidate_is_ignored() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        assert_eq!(type_text(&mut s, "ヲ"), "");
        assert_eq!(preedit(&s), "△きしゃ");
        // 文字にならない打鍵（Space + Space）も捨てる
        assert_eq!(type_keys(&mut s, "  "), (vec![true, true], String::new()));
        assert_eq!(type_text(&mut s, "汽車"), "汽車");
    }

    #[test]
    fn space_is_consumed_even_if_it_is_not_prefix_key() {
        let table = TryCodeTable::load(TABLE_PATH).unwrap();
        let dict = MazegakiDictionary::parse(DICT);
        let mut s = Session::new(Arc::new(table), Some(Arc::new(dict)), '-');
        convert(&mut s, "きしゃ");
        assert_eq!(type_keys(&mut s, " "), (vec![true], String::new()), "アプリに渡さない");
        assert!(s.candidates().is_some());
    }

    #[test]
    fn part_shared_with_reading_is_not_typed() {
        let mut s = session();
        // 読みで打った「記」は打たない
        convert(&mut s, "記しゃ");
        assert_eq!(lines(&s), ["記者 ir"]);
        assert_eq!(type_text(&mut s, "者"), "記者");
        type_keys(&mut s, "44");
        assert_eq!(s.help(), Some("者:i → r"));

        // 活用語尾は打たない。3 ストロークの字はプレフィックスの Space を ␣ で表す
        convert(&mut s, "あきらめない");
        assert_eq!(lines(&s), ["諦めない ␣bx"]);
        assert_eq!(type_text(&mut s, "諦"), "諦めない");
    }

    #[test]
    fn completed_candidate_waits_while_others_match() {
        let mut s = session();
        convert(&mut s, "こうこう");
        // 「高」は打ち終えたが、「高校」も合うので確定しない
        assert_eq!(type_text(&mut s, "高"), "");
        assert_eq!(preedit(&s), "△高");
        assert_eq!(type_text(&mut s, "校"), "高校", "続けて打てば長い候補");
        convert(&mut s, "こうこう");
        type_text(&mut s, "高");
        assert!(s.handle_key(Key::Enter));
        assert_eq!(s.take_commit(), "高", "Enter で打ち終えた候補");
    }

    #[test]
    fn candidate_ending_with_char_without_strokes_waits() {
        let mut s = session();
        convert(&mut s, "かんたん");
        // 「單」には打ち方が無いので「簡」で「簡單」を打ち終えるが、「簡単」も合うので確定しない
        assert_eq!(type_text(&mut s, "簡"), "");
        assert_eq!(preedit(&s), "△簡單", "Enter で確定する候補を出す");
        assert_eq!(type_text(&mut s, "単"), "簡単");
    }

    #[test]
    fn char_without_strokes_is_skipped() {
        let mut s = session();
        convert(&mut s, "ゆうすけ");
        assert!(lines(&s)[0].starts_with("祐介 ? "), "{:?}", lines(&s));
        // 「祐」には打ち方が無いので「介」だけ打てばよい。「雄介」は「雄」から打つので合わない
        assert_eq!(type_text(&mut s, "介"), "", "祐介と佑介のどちらか決まらないので確定しない");
        assert_eq!(preedit(&s), "△祐介");
        let mut not_chosen = s.clone();
        assert!(not_chosen.handle_key(Key::Enter));
        assert_eq!(not_chosen.take_commit(), "祐介", "選んでいなければ未確定文字列の候補を確定する");

        let selected = |s: &Session| s.candidates().unwrap().selected;
        assert!(s.handle_key(Key::Down));
        assert_eq!(selected(&s), 0, "最初の ↓ は未確定文字列に出ている候補を強調表示する");
        assert!(s.handle_key(Key::Down));
        assert_eq!(preedit(&s), "△佑介", "選んだ候補を出す");
        assert!(s.handle_key(Key::Down));
        assert_eq!(selected(&s), 0, "打った字と合わない「雄介」は飛ばす");
        assert!(s.handle_key(Key::Up));
        assert!(s.handle_key(Key::Enter));
        assert_eq!(s.take_commit(), "佑介");
    }

    #[test]
    fn first_arrow_highlights_candidate_in_preedit() {
        let mut s = session();
        convert(&mut s, "かんたん");
        type_text(&mut s, "簡");
        assert_eq!(preedit(&s), "△簡單");
        assert!(s.handle_key(Key::Down));
        assert_eq!(s.candidates().unwrap().selected, 1, "「簡單」を強調表示する");
        assert_eq!(preedit(&s), "△簡單");
        assert!(s.handle_key(Key::Enter));
        assert_eq!(s.take_commit(), "簡單");
    }

    #[test]
    fn enter_before_typing_or_choosing_does_nothing() {
        let mut s = session();
        // 打つ字の無い候補（婀）があっても、未確定文字列に出ていない候補は確定しない
        convert(&mut s, "あ");
        assert_eq!(preedit(&s), "△あ");
        assert!(s.handle_key(Key::Enter));
        assert_eq!(s.take_commit(), "");
        assert!(s.handle_key(Key::Down));
        assert_eq!(preedit(&s), "△婀", "選べば未確定文字列に出る");
        assert!(s.handle_key(Key::Enter));
        assert_eq!(s.take_commit(), "婀");
    }

    #[test]
    fn choice_is_dropped_when_it_no_longer_matches() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        assert!(s.handle_key(Key::Down));
        assert!(s.handle_key(Key::Down)); // 汽車
        type_text(&mut s, "記");
        let candidates = s.candidates().unwrap();
        assert_eq!((candidates.selected, candidates.highlight), (1, false), "強調表示をやめる（ページは動かさない）");
        assert_eq!(preedit(&s), "△記");
    }

    #[test]
    fn candidate_without_strokes_is_selected_with_arrows() {
        let mut s = session();
        convert(&mut s, "あ");
        assert_eq!(lines(&s), ["婀 ?", "痾 ?"]);
        assert!(s.handle_key(Key::Down));
        assert!(s.handle_key(Key::Down));
        assert!(s.handle_key(Key::Enter));
        assert_eq!(s.take_commit(), "痾");
    }

    #[test]
    fn enter_does_not_commit_candidate_with_chars_to_type() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        assert!(s.handle_key(Key::Enter));
        assert_eq!(s.take_commit(), "");
        type_text(&mut s, "記");
        assert!(s.handle_key(Key::Enter));
        assert_eq!(s.take_commit(), "", "打ち途中でも確定しない");
        assert!(s.candidates().is_some());
    }

    #[test]
    fn arrows_move_selection() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        let selected = |s: &Session| s.candidates().unwrap().selected;
        assert!(s.handle_key(Key::Up), "最初の ↑ は強調表示するだけ");
        assert_eq!(selected(&s), 0);
        assert!(s.handle_key(Key::Down));
        assert_eq!(selected(&s), 1);
        assert!(s.handle_key(Key::Down));
        assert_eq!(selected(&s), 2);
        assert!(s.handle_key(Key::Down));
        assert_eq!(selected(&s), 0, "最後の次は最初");
        assert!(s.handle_key(Key::Up));
        assert_eq!(selected(&s), 2);
    }

    #[test]
    fn page_keys_move_between_pages() {
        let mut s = session();
        convert(&mut s, "こう"); // 13 候補 = 2 ページ
        let selected = |s: &Session| s.candidates().unwrap().selected;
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
    fn backspace_undoes_typed_char_then_returns_to_reading() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        type_text(&mut s, "記");
        assert!(s.handle_key(Key::Char('i')));
        assert!(s.handle_key(Key::Backspace), "打鍵の途中なら、その打鍵だけ取り消す");
        assert_eq!(preedit(&s), "△記");
        assert!(s.handle_key(Key::Backspace));
        assert_eq!(preedit(&s), "△きしゃ", "打った字を戻す");
        assert!(s.candidates().is_some());
        assert!(s.handle_key(Key::Backspace));
        assert!(s.candidates().is_none());
        assert_eq!(preedit(&s), "△きしゃ");
    }

    #[test]
    fn escape_returns_to_reading_then_discards() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        type_text(&mut s, "記");
        assert!(s.handle_key(Key::Escape));
        assert_eq!(preedit(&s), "△きしゃ");
        assert!(s.candidates().is_none());
        assert!(s.handle_key(Key::Escape));
        assert_eq!(preedit(&s), "");
        assert_eq!(s.take_commit(), "");
        assert!(!s.handle_key(Key::Escape), "変換中でなければアプリに渡す");
    }

    #[test]
    fn other_key_while_selecting_commits_reading_and_passes_through() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        type_text(&mut s, "記");
        assert!(!s.handle_key(Key::Other));
        assert_eq!(s.take_commit(), "きしゃ", "打たずに候補を入力させないため、読みを確定する");
        assert_eq!(preedit(&s), "");
    }

    #[test]
    fn commit_preedit_while_selecting_commits_reading() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        s.commit_preedit();
        assert_eq!(s.take_commit(), "きしゃ");
        assert!(!s.is_composing());
    }

    #[test]
    fn cancel_stroke_while_selecting_discards_everything() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        type_keys(&mut s, "66"); // try.tbl の 66 = @! (中止)
        assert_eq!(preedit(&s), "");
        assert_eq!(s.take_commit(), "");
    }

    #[test]
    fn backspace_edits_reading() {
        let mut s = session();
        type_keys(&mut s, "fj");
        type_text(&mut s, "きし");
        assert!(s.handle_key(Key::Backspace));
        assert_eq!(preedit(&s), "△き");
        assert!(s.handle_key(Key::Backspace));
        assert_eq!(preedit(&s), "△");
        assert!(s.handle_key(Key::Backspace), "読みが空なら読みの入力をやめる");
        assert_eq!(preedit(&s), "");
        assert!(!s.handle_key(Key::Backspace));
    }

    #[test]
    fn enter_commits_reading_as_is() {
        let mut s = session();
        type_keys(&mut s, "fj");
        type_text(&mut s, "きしゃ");
        assert!(s.handle_key(Key::Enter));
        assert_eq!(s.take_commit(), "きしゃ");
        assert_eq!(preedit(&s), "");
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
        assert_eq!(preedit(&s), "");
    }

    #[test]
    fn cancel_stroke_discards_reading() {
        let mut s = session();
        type_keys(&mut s, "fj");
        type_text(&mut s, "きしゃ");
        type_keys(&mut s, "66"); // try.tbl の 66 = @! (中止)
        assert_eq!(preedit(&s), "");
        assert_eq!(s.take_commit(), "");
    }

    #[test]
    fn reset_discards_everything() {
        let mut s = session();
        convert(&mut s, "きしゃ");
        s.reset();
        assert_eq!(preedit(&s), "");
        assert_eq!(s.take_commit(), "");
    }

    #[test]
    fn reading_may_contain_kanji() {
        let mut s = session();
        convert(&mut s, "記しゃ");
        assert_eq!(texts(&s), ["記者"]);
    }

    #[test]
    fn inflected_word_is_converted_as_typed() {
        let mut s = session();
        convert(&mut s, "あきらめない");
        assert_eq!(texts(&s), ["諦めない"]);
    }

    #[test]
    fn only_the_whole_reading_is_converted() {
        let mut s = session();
        // 末尾の「きしゃ」だけには一致させない（前置型は読みの範囲が決まっている）
        convert(&mut s, "のきしゃ");
        assert!(s.candidates().is_none());
        assert_eq!(preedit(&s), "△のきしゃ", "候補が無ければ読みの入力を続ける");
        assert!(s.handle_key(Key::Char(' ')));
        assert_eq!(preedit(&s), "△のきしゃ", "Space は読みに加えない");
    }

    #[test]
    fn space_in_reading_converts_even_if_it_is_prefix_key() {
        let mut s = session(); // プレフィックスキーは Space
        type_keys(&mut s, "fj");
        type_text(&mut s, "きしゃ");
        // 3 ストローク入力のプレフィックスにはならず、Space 1 回で変換する
        assert_eq!(type_keys(&mut s, " "), (vec![true], String::new()));
        assert_eq!(texts(&s), ["記者", "汽車", "貴社"]);
        assert_eq!(preedit(&s), "△きしゃ");
    }

    #[test]
    fn key_then_space_in_reading_adds_key() {
        let mut s = session();
        type_keys(&mut s, "fj");
        type_text(&mut s, "きしゃ");
        // 打鍵の途中の Space は変換ではなく「キー + Space」（そのキーの文字）
        assert_eq!(type_keys(&mut s, "a "), (vec![true, true], String::new()));
        assert_eq!(preedit(&s), "△きしゃa");
        assert!(s.candidates().is_none());
    }

    #[test]
    fn mazegaki_is_disabled_without_dictionary() {
        let table = TryCodeTable::load(TABLE_PATH).unwrap();
        let mut s = Session::new(Arc::new(table), None, ' ');
        assert_eq!(type_keys(&mut s, "fj"), (vec![true, true], String::new()));
        assert_eq!(preedit(&s), "");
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
        assert_eq!(preedit(&s), "△ヲ");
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
            // Space で変換して候補の選択中へ。文字にならない打鍵（Space + Space）、
            // どの候補にも合わない打鍵（1q = ヲ）、候補の字（yi = 記）、打ち途中の Enter、
            // 打った字を戻す BS、矢印、読みの入力に戻る Escape
            Key::Char(' '),
            Key::Char(' '),
            Key::Char(' '),
            Key::Char('1'),
            Key::Char('q'),
            Key::Char('y'),
            Key::Char('i'),
            Key::Enter,
            Key::Backspace,
            Key::Down,
            Key::Escape,
            // 配列にないキーは読みを確定してアプリに渡す
            Key::Char('-'),
            // 候補の選択中の打鍵の途中の Other は、読みを確定してアプリに渡す
            Key::Char('f'),
            Key::Char('j'),
            Key::Char('h'),
            Key::Char('r'),
            Key::Char('j'),
            Key::Char('s'),
            Key::Char('t'),
            Key::Char('t'),
            Key::Char(' '),
            Key::Char('y'),
            Key::Other,
            Key::Escape,
        ];
        // (読みの入力中か, 候補の選択中か, 打鍵の途中か)
        let state = |s: &Session| (s.is_composing(), s.candidates().is_some(), s.engine.has_pending_stroke());
        let mut visited = Vec::new();
        for key in steps {
            visited.push(state(&s));
            let before = (preedit(&s), s.candidates());
            let expected = s.would_consume(key);
            let after = (preedit(&s), s.candidates());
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
            (true, true, true),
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
        type_text(&mut s, "記者");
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
