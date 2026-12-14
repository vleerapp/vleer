use vleer_core::data::lyrics::{Line, Lyrics, Word, is_gap, resolve};
use vleer_core::data::models::Cuid;

use crate::core::VleerCore;

#[derive(Debug, Clone, uniffi::Record)]
pub struct LyricWord {
    pub at: f32,
    pub text: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct LyricLine {
    pub at: f32,
    pub text: String,
    pub secondary: Option<String>,
    pub words: Vec<LyricWord>,
    pub background: Vec<LyricWord>,
    pub end: Option<f32>,
    pub gap: bool,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum LyricsInfo {
    Synced { lines: Vec<LyricLine> },
    Plain { lines: Vec<String> },
    Instrumental,
}

#[uniffi::export]
impl VleerCore {
    pub fn lyrics(&self, song_id: String) -> Option<LyricsInfo> {
        let song = self.db.get_song(&Cuid::from(song_id)).ok().flatten()?;
        Some(match resolve(&self.db, &self.lrclib, &song)? {
            Lyrics::Synced(lines) => LyricsInfo::Synced {
                lines: lines
                    .iter()
                    .enumerate()
                    .map(|(index, line)| lyric_line(line, is_gap(&lines, index)))
                    .collect(),
            },
            Lyrics::Plain(lines) => LyricsInfo::Plain { lines },
            Lyrics::Instrumental => LyricsInfo::Instrumental,
        })
    }
}

fn lyric_line(line: &Line, gap: bool) -> LyricLine {
    let (words, enclosed) = split_parenthesised(&line.words);
    let text = if enclosed.is_empty() {
        line.text.clone()
    } else {
        words.iter().map(|word| word.text.as_str()).collect()
    };
    let background = line.background.iter().cloned().chain(enclosed);
    LyricLine {
        at: line.at,
        text: text.trim().to_string(),
        secondary: line.secondary.clone(),
        words: words.iter().map(lyric_word).collect(),
        background: background.map(|word| lyric_word(&word)).collect(),
        end: line.end,
        gap,
    }
}

fn lyric_word(word: &Word) -> LyricWord {
    LyricWord {
        at: word.at,
        text: word.text.clone(),
    }
}

fn split_parenthesised(words: &[Word]) -> (Vec<Word>, Vec<Word>) {
    let (mut main, mut enclosed) = (Vec::new(), Vec::new());
    let mut depth = 0usize;
    for word in words {
        let opened = word.text.matches('(').count();
        let closed = word.text.matches(')').count();
        if depth > 0 || word.text.trim_start().starts_with('(') {
            enclosed.push(Word {
                at: word.at,
                text: word.text.replace(['(', ')'], ""),
            });
        } else {
            main.push(word.clone());
        }
        depth = (depth + opened).saturating_sub(closed);
    }
    if main.is_empty() {
        return (words.to_vec(), Vec::new());
    }
    (main, enclosed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(texts: &[&str]) -> Vec<Word> {
        texts
            .iter()
            .enumerate()
            .map(|(index, text)| Word {
                at: index as f32,
                text: text.to_string(),
            })
            .collect()
    }

    fn joined(words: &[Word]) -> String {
        words.iter().map(|word| word.text.as_str()).collect()
    }

    #[test]
    fn parenthesised_words_become_the_background_voice() {
        let (main, enclosed) =
            split_parenthesised(&words(&["Money ", "(that's ", "what) ", "talks"]));

        assert_eq!(joined(&main), "Money talks");
        assert_eq!(joined(&enclosed), "that's what ");
    }

    #[test]
    fn a_fully_parenthesised_line_stays_the_main_voice() {
        let (main, enclosed) = split_parenthesised(&words(&["(oh ", "yeah)"]));

        assert_eq!(joined(&main), "(oh yeah)");
        assert!(enclosed.is_empty());
    }
}
