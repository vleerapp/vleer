use std::fmt::Write;

use roxmltree::{Document, Node};
use vleer_db::models::CatalogLyrics;

const PAUSE: f64 = 5.0;

struct Word {
    at: f64,
    end: f64,
    text: String,
}

#[derive(Default)]
struct Line {
    at: Option<f64>,
    end: Option<f64>,
    text: String,
    words: Vec<Word>,
    background: Vec<Word>,
}

pub(crate) fn lyrics(ttml: &str) -> Option<CatalogLyrics> {
    let document = Document::parse(ttml).ok()?;
    let body = document
        .descendants()
        .find(|node| node.has_tag_name("body"))?;
    let lines: Vec<Line> = body
        .descendants()
        .filter(|node| node.has_tag_name("p"))
        .map(line)
        .filter(|line| !line.text.trim().is_empty() || !line.words.is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let synced = lines.iter().all(|line| line.at.is_some());
    let content = if synced {
        timed(lines)
    } else {
        let text: Vec<&str> = lines.iter().map(|line| line.text.trim()).collect();
        text.join("\n")
    };
    Some(CatalogLyrics { content, synced })
}

fn line(node: Node) -> Line {
    let mut line = Line {
        at: node.attribute("begin").and_then(seconds),
        end: node.attribute("end").and_then(seconds),
        ..Line::default()
    };
    for child in node.children() {
        if child.is_text() {
            let text = spaced(child.text().unwrap_or_default());
            append(&mut line.words, &text);
            line.text.push_str(&text);
            continue;
        }
        match role(child) {
            Some("x-bg") => {
                for part in child.children() {
                    if part.is_text() {
                        append(
                            &mut line.background,
                            &spaced(part.text().unwrap_or_default()),
                        );
                    } else if role(part).is_none() {
                        line.background.extend(word(part));
                    }
                }
            }
            Some(_) => {}
            None => {
                line.text.push_str(&spaced(&contents(child)));
                line.words.extend(word(child));
            }
        }
    }
    line
}

fn role<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.attributes()
        .find(|attribute| attribute.name() == "role")
        .map(|attribute| attribute.value())
}

fn contents(node: Node) -> String {
    node.descendants()
        .filter(|child| child.is_text())
        .filter_map(|child| child.text())
        .collect()
}

fn word(node: Node) -> Option<Word> {
    let at = node.attribute("begin").and_then(seconds)?;
    let end = node.attribute("end").and_then(seconds).unwrap_or(at);
    let text = spaced(&contents(node));
    (!text.is_empty()).then_some(Word { at, end, text })
}

fn append(words: &mut [Word], text: &str) {
    if let Some(last) = words.last_mut() {
        last.text.push_str(text);
    }
}

fn spaced(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if !c.is_whitespace() {
            out.push(c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    out
}

fn seconds(clock: &str) -> Option<f64> {
    clock
        .trim_end_matches('s')
        .split(':')
        .try_fold(0.0, |total, part| {
            Some(total * 60.0 + part.parse::<f64>().ok()?)
        })
}

fn stamp(at: f64) -> String {
    let millis = (at * 1000.0).round() as u64;
    format!(
        "{:02}:{:02}.{:03}",
        millis / 60_000,
        millis / 1000 % 60,
        millis % 1000
    )
}

fn words(out: &mut String, words: &[Word]) {
    for word in words {
        let _ = write!(out, "<{}>{}", stamp(word.at), word.text);
    }
    if let Some(last) = words.last() {
        let _ = write!(out, "<{}>", stamp(last.end));
    }
}

fn timed(mut lines: Vec<Line>) -> String {
    let mut out = String::new();
    let starts: Vec<Option<f64>> = lines.iter().skip(1).map(|line| line.at).collect();
    for (index, line) in lines.iter_mut().enumerate() {
        let Some(at) = line.at else { continue };
        let _ = write!(out, "[{}]", stamp(at));
        if line.words.is_empty() {
            out.push_str(line.text.trim());
        } else {
            words(&mut out, &line.words);
        }
        out.push('\n');
        if !line.background.is_empty() {
            unbracket(&mut line.background);
            out.push_str("[bg:");
            words(&mut out, &line.background);
            out.push_str("]\n");
        }

        if line.words.is_empty()
            && let Some(end) = line.end
            && starts
                .get(index)
                .copied()
                .flatten()
                .is_some_and(|next| next - end >= PAUSE)
        {
            let _ = writeln!(out, "[{}]", stamp(end));
        }
    }
    out
}

fn unbracket(words: &mut [Word]) {
    if let Some(first) = words.first_mut() {
        first.text = first.text.trim_start_matches([' ', '(']).to_string();
    }
    if let Some(last) = words.last_mut() {
        last.text = last.text.trim_end_matches([' ', ')']).to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(body: &str) -> String {
        format!(
            r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><head/><body><div>{body}</div></body></tt>"#
        )
    }

    #[test]
    fn keeps_word_timing_syllables_and_the_background_voice() {
        let found = lyrics(&document(
            r#"<p begin="1.0" end="3.0"><span begin="1.0" end="1.4">Hel</span><span begin="1.4" end="1.8">lo</span> <span begin="1:02.5" end="1:03">you</span> <span ttm:role="x-bg"><span begin="2.0" end="2.5">(oh)</span></span></p>"#,
        ))
        .unwrap();

        assert!(found.synced);
        assert_eq!(
            found.content,
            "[00:01.000]<00:01.000>Hel<00:01.400>lo <01:02.500>you <01:03.000>\n\
             [bg:<00:02.000>oh<00:02.500>]\n"
        );
    }

    #[test]
    fn line_timing_marks_a_long_pause() {
        let found = lyrics(&document(
            r#"<p begin="1" end="3">one</p><p begin="12" end="14">two</p>"#,
        ))
        .unwrap();

        assert_eq!(
            found.content,
            "[00:01.000]one\n[00:03.000]\n[00:12.000]two\n"
        );
    }

    #[test]
    fn untimed_lyrics_stay_plain() {
        let found = lyrics(&document("<p>one</p><p>two</p>")).unwrap();

        assert!(!found.synced);
        assert_eq!(found.content, "one\ntwo");
    }
}
