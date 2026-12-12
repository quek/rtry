//! 設定管理

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::table::QWERTY_KEYS;

/// アプリケーション設定
///
/// 設定ファイルに無い項目は既定値になる（手書きの設定ファイルは変えたい項目だけ書けばよい）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// テーブルファイルのパス
    pub table_path: PathBuf,
    /// キーレイアウト
    pub key_layout: String,
    /// ヒストリの最大保持数
    pub history_max_size: usize,
    /// 句読点スタイル (true: 、。 false: ，．)
    pub use_japanese_punctuation: bool,
    /// IME ONインジケーターを表示するか
    pub show_ime_indicator: bool,
    /// 3ストローク入力のプレフィックスキー（デフォルト: Space）
    pub ext_prefix_key: char,
    /// カスタム40キーレイアウト（None の場合は QWERTY_KEYS を使用）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_layout_40: Option<Vec<char>>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            table_path: PathBuf::from("try.tbl"),
            key_layout: "QWERTY-JIS".to_string(),
            history_max_size: 100,
            use_japanese_punctuation: true,
            show_ime_indicator: true,
            ext_prefix_key: ' ',
            key_layout_40: None,
        }
    }
}

impl Config {
    /// 設定ディレクトリのパスを取得
    ///
    /// Windows では `%ProgramData%\rtry` を返す。Microsoft 公式仕様で MSIX/UWP のファイル仮想化対象外なので、
    /// AppContainer (Claude Desktop App 等) 含む全プロセスから同一実体として見える。
    ///
    /// Windows 以外には固定の設定ディレクトリが無いので `None` を返す。
    /// 設定ファイルの場所はフロントエンドが決めて [`Config::load_from`] で読む
    /// （Fcitx5 版は Fcitx5 のデータディレクトリ `share/fcitx5/rtry` から読む）。
    pub fn config_dir() -> Option<PathBuf> {
        if cfg!(windows) {
            std::env::var("PROGRAMDATA")
                .ok()
                .map(|p| PathBuf::from(p).join("rtry"))
        } else {
            None
        }
    }

    /// 設定ファイルのパスを取得
    pub fn config_path() -> Option<PathBuf> {
        Self::config_dir().map(|p| p.join("config.json"))
    }

    /// 設定をファイルから読み込み
    pub fn load() -> Self {
        Self::config_path()
            .and_then(|path| Self::load_from(&path).ok())
            .unwrap_or_default()
    }

    /// 指定パスから読み込み
    pub fn load_from(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let content = std::fs::read_to_string(path)?;
        let config: Config = serde_json::from_str(&content)?;
        Ok(config)
    }

    /// 設定をファイルに保存
    pub fn save(&self) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(path) = Self::config_path() {
            self.save_to(&path)
        } else {
            Err("could not determine config directory".into())
        }
    }

    /// 指定パスに保存
    pub fn save_to(&self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let content = serde_json::to_string_pretty(self)?;
        std::fs::write(path, content)?;
        Ok(())
    }

    /// 有効なキーレイアウトを取得（カスタム設定がなければ QWERTY_KEYS）
    pub fn effective_key_layout(&self) -> [char; 40] {
        if let Some(ref layout) = self.key_layout_40 {
            if layout.len() == 40 {
                let mut arr = [' '; 40];
                arr.copy_from_slice(layout);
                return arr;
            }
        }
        QWERTY_KEYS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_take_defaults() {
        let config: Config = serde_json::from_str(r#"{"ext_prefix_key": "-"}"#).unwrap();
        assert_eq!(config.ext_prefix_key, '-');
        assert_eq!(config.history_max_size, Config::default().history_max_size);
        assert!(config.show_ime_indicator);
        assert_eq!(config.key_layout_40, None);

        let config: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(config.ext_prefix_key, ' ');
    }
}
