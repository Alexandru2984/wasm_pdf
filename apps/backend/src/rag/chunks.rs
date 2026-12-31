use std::collections::BTreeSet;

use serde::Deserialize;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

pub(super) const MAX_PAGES: usize = 128;
pub(super) const MAX_TEXT_BYTES: usize = 128 * 1024;
pub(super) const MAX_INDEX_BYTES: usize = 256 * 1024;
pub(super) const MAX_CHUNKS: usize = 512;
const CHUNK_BYTES: usize = 1800;
const OVERLAP_BYTES: usize = 200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PageText {
    pub page_number: u32,
    pub text: String,
}

#[derive(Debug)]
pub(super) struct Chunk {
    pub page_number: i32,
    pub position: i32,
    pub excerpt: String,
    pub search_text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ChunkError {
    Invalid,
    Empty,
    TooLarge,
}

/// Lowercase and fold Unicode combining marks for Romanian and other accents.
fn folded(value: &str) -> String {
    value
        .nfd()
        .filter(|ch| !is_combining_mark(*ch))
        .flat_map(char::to_lowercase)
        .collect()
}

fn clean(value: &str) -> String {
    value
        .chars()
        .filter(|ch| !ch.is_control() || ch.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Page-local excerpts with bounded overlap. Only visible text and normalized
/// whitespace are stored, and every boundary is valid UTF-8.
pub(super) fn split_pages(pages: &[PageText]) -> Result<Vec<Chunk>, ChunkError> {
    if pages.is_empty()
        || pages.len() > MAX_PAGES
        || pages
            .iter()
            .enumerate()
            .any(|(index, page)| usize::try_from(page.page_number).ok() != Some(index + 1))
    {
        return Err(ChunkError::Invalid);
    }
    if pages.iter().map(|page| page.text.len()).sum::<usize>() > MAX_TEXT_BYTES {
        return Err(ChunkError::TooLarge);
    }
    let mut chunks = Vec::new();
    let mut total = 0;
    for page in pages {
        let text = clean(&page.text);
        let mut start = 0;
        let mut position = 1;
        while start < text.len() {
            let mut end = (start + CHUNK_BYTES).min(text.len());
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            if end < text.len()
                && let Some(space) = text[start..end].rfind(' ')
                && space >= CHUNK_BYTES / 2
            {
                end = start + space;
            }
            let excerpt = text[start..end].trim();
            if excerpt.chars().any(char::is_alphanumeric) {
                total += excerpt.len();
                if total > MAX_INDEX_BYTES || chunks.len() >= MAX_CHUNKS {
                    return Err(ChunkError::TooLarge);
                }
                chunks.push(Chunk {
                    page_number: i32::try_from(page.page_number)
                        .map_err(|_| ChunkError::Invalid)?,
                    position,
                    excerpt: excerpt.to_owned(),
                    search_text: folded(excerpt),
                });
                position += 1;
            }
            if end == text.len() {
                break;
            }
            let mut overlap_start = end.saturating_sub(OVERLAP_BYTES).max(start + 1);
            while !text.is_char_boundary(overlap_start) {
                overlap_start += 1;
            }
            start = text[overlap_start..end]
                .find(' ')
                .map_or(overlap_start, |space| overlap_start + space + 1);
        }
    }
    if chunks.is_empty() {
        return Err(ChunkError::Empty);
    }
    Ok(chunks)
}

/// Construct an OR query from bounded, alphanumeric-only lexemes. The query is
/// still passed as an SQL parameter. Common Romanian/English words are ignored.
pub(super) fn search_terms(question: &str) -> String {
    const STOP_WORDS: &[&str] = &[
        "a", "an", "and", "are", "as", "at", "be", "by", "can", "ce", "care", "cat", "cate", "cu",
        "cum", "de", "despre", "din", "do", "does", "este", "for", "how", "in", "is", "it", "la",
        "mai", "of", "on", "or", "pe", "pentru", "sa", "se", "si", "sunt", "the", "to", "un",
        "una", "what", "when", "where", "which", "who", "why", "with", "you",
    ];
    let folded = folded(question);
    let mut seen = BTreeSet::new();
    folded
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|term| term.len() >= 2 && term.len() <= 80 && !STOP_WORDS.contains(term))
        .filter(|term| seen.insert(*term))
        .take(32)
        .collect::<Vec<_>>()
        .join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excerpts_are_page_local_utf8_bounded_and_overlapping() {
        let long = (0..400)
            .map(|i| format!("Știință{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let pages = vec![
            PageText {
                page_number: 1,
                text: long,
            },
            PageText {
                page_number: 2,
                text: "\u{0}\nPagina a doua".to_owned(),
            },
        ];
        let chunks = split_pages(&pages).unwrap();
        assert!(chunks.len() > 2);
        assert!(
            chunks
                .iter()
                .all(|c| c.excerpt.len() <= CHUNK_BYTES && !c.excerpt.contains('\0'))
        );
        assert!(chunks[0].search_text.starts_with("stiinta0"));
        assert!(
            chunks[0]
                .excerpt
                .contains(chunks[1].excerpt.split_whitespace().next().unwrap())
        );
        assert_eq!(chunks.last().unwrap().page_number, 2);
        assert_eq!(chunks.last().unwrap().excerpt, "Pagina a doua");
    }

    #[test]
    fn rejects_missing_pages_blank_documents_and_excess_text() {
        assert_eq!(
            split_pages(&[PageText {
                page_number: 2,
                text: "x".to_owned()
            }])
            .unwrap_err(),
            ChunkError::Invalid
        );
        assert_eq!(
            split_pages(&[PageText {
                page_number: 1,
                text: " \n".to_owned()
            }])
            .unwrap_err(),
            ChunkError::Empty
        );
        assert_eq!(
            split_pages(&[PageText {
                page_number: 1,
                text: "x".repeat(MAX_TEXT_BYTES + 1)
            }])
            .unwrap_err(),
            ChunkError::TooLarge
        );
    }

    #[test]
    fn query_terms_fold_accents_filter_stopwords_and_never_admit_operators() {
        assert_eq!(
            search_terms("Ce este ȘTIINȚA și România? | ! 'România'"),
            "stiinta | romania"
        );
        assert_eq!(search_terms("what is the"), "");
    }
}
