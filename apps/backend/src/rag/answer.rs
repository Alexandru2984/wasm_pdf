use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{RagError, RagService, index::Source};
use crate::ai::{OutputStatus, ProviderOutput, RagGeneration, RagInputSource, Usage};

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum AnswerStatus {
    Complete,
    NoEvidence,
    Incomplete,
    Refused,
}

#[derive(Serialize)]
struct Citation {
    label: String,
    #[serde(flatten)]
    source: Source,
}

#[derive(Serialize)]
pub(super) struct CitedAnswer {
    status: AnswerStatus,
    answer: String,
    citations: Vec<Citation>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelAnswer {
    answerable: bool,
    answer: String,
    citations: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AnswerRequest {
    pub provider: String,
    pub model: String,
    pub consent: bool,
    pub question: String,
    pub source_ids: Vec<Uuid>,
}

impl RagService {
    pub(super) async fn answer(
        &self,
        user: Uuid,
        request_id: Uuid,
        request: &AnswerRequest,
    ) -> Result<CitedAnswer, RagError> {
        let sources = self.chosen_sources(user, &request.source_ids).await?;
        let input: Vec<RagInputSource> = sources
            .iter()
            .enumerate()
            .map(|(index, source)| RagInputSource {
                label: format!("S{}", index + 1),
                page_number: source.page_number,
                excerpt: source.excerpt.clone(),
            })
            .collect();
        let generation = RagGeneration {
            provider: &request.provider,
            model: &request.model,
            consent: request.consent,
            question: &request.question,
            sources: &input,
        };
        let output = self
            .ai
            .generate_rag(user, request_id, &generation)
            .await
            .map_err(RagError::Ai)?;
        checked_answer(output, sources)
    }
}

fn checked_answer(output: ProviderOutput, sources: Vec<Source>) -> Result<CitedAnswer, RagError> {
    let usage = output.usage;
    if output.status == OutputStatus::Refused {
        return Ok(CitedAnswer {
            status: AnswerStatus::Refused,
            answer: output.text,
            citations: Vec::new(),
            usage,
        });
    }
    if output.status == OutputStatus::Incomplete {
        return Ok(CitedAnswer {
            status: AnswerStatus::Incomplete,
            answer: "Răspunsul este incomplet. Citările nu au putut fi verificate.".to_owned(),
            citations: Vec::new(),
            usage,
        });
    }
    let model: ModelAnswer =
        serde_json::from_str(&output.text).map_err(|_| RagError::InvalidCitations)?;
    if !model.answerable {
        if !model.answer.trim().is_empty() || !model.citations.is_empty() {
            return Err(RagError::InvalidCitations);
        }
        return Ok(CitedAnswer {
            status: AnswerStatus::NoEvidence,
            answer: "Fragmentele selectate nu conțin suficiente informații pentru un răspuns."
                .to_owned(),
            citations: Vec::new(),
            usage,
        });
    }
    let labels: Vec<String> = (1..=sources.len())
        .map(|index| format!("S{index}"))
        .collect();
    let selected: BTreeSet<&str> = model.citations.iter().map(String::as_str).collect();
    if model.answer.trim().is_empty()
        || selected.is_empty()
        || selected.len() != model.citations.len()
        || selected
            .iter()
            .any(|label| !labels.iter().any(|valid| valid == label))
    {
        return Err(RagError::InvalidCitations);
    }
    // Every inline marker and listed citation must refer to the same supplied excerpt.
    let mut inline = BTreeSet::new();
    for (offset, _) in model.answer.match_indices("[S") {
        let tail = &model.answer[offset + 1..];
        let end = tail.find(']').ok_or(RagError::InvalidCitations)?;
        let label = &tail[..end];
        if !selected.contains(label) {
            return Err(RagError::InvalidCitations);
        }
        inline.insert(label);
    }
    if inline != selected {
        return Err(RagError::InvalidCitations);
    }
    let citations = labels
        .into_iter()
        .zip(sources)
        .filter_map(|(label, source)| {
            selected
                .contains(label.as_str())
                .then_some(Citation { label, source })
        })
        .collect();
    Ok(CitedAnswer {
        status: AnswerStatus::Complete,
        answer: model.answer,
        citations,
        usage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sources() -> Vec<Source> {
        vec![
            Source {
                id: Uuid::new_v4(),
                document_id: Uuid::new_v4(),
                filename: "source.pdf".to_owned(),
                page_number: 3,
                excerpt: "Verified excerpt".to_owned(),
            },
            Source {
                id: Uuid::new_v4(),
                document_id: Uuid::new_v4(),
                filename: "another.pdf".to_owned(),
                page_number: 7,
                excerpt: "Second excerpt".to_owned(),
            },
        ]
    }
    fn complete(text: &str) -> ProviderOutput {
        ProviderOutput {
            status: OutputStatus::Complete,
            text: text.to_owned(),
            usage: None,
        }
    }

    #[test]
    fn citations_refer_only_to_the_supplied_sources() {
        let sources = sources();
        let first = sources[0].id;
        let answer = checked_answer(
            complete(r#"{"answerable":true,"answer":"Evidence [S1].","citations":["S1"]}"#),
            sources,
        )
        .unwrap();
        assert_eq!(answer.citations[0].source.id, first);
        assert_eq!(answer.citations[0].source.page_number, 3);
        assert_eq!(answer.citations[0].source.excerpt, "Verified excerpt");
    }

    #[test]
    fn rejects_invented_missing_duplicate_and_unreferenced_citations() {
        for invalid in [
            r#"{"answerable":true,"answer":"Evidence [S9].","citations":["S9"]}"#,
            r#"{"answerable":true,"answer":"Evidence [S2].","citations":["S1"]}"#,
            r#"{"answerable":true,"answer":"Evidence [S1].","citations":["S1","S1"]}"#,
            r#"{"answerable":true,"answer":"Evidence.","citations":["S1"]}"#,
            r#"{"answerable":true,"answer":"Evidence [S1 and [S2].","citations":["S1","S2"]}"#,
            r#"{"answerable":false,"answer":"Fabrication","citations":[]}"#,
        ] {
            assert!(matches!(
                checked_answer(complete(invalid), sources()),
                Err(RagError::InvalidCitations)
            ));
        }
        let no_answer = checked_answer(
            complete(r#"{"answerable":false,"answer":"","citations":[]}"#),
            sources(),
        )
        .unwrap();
        assert!(matches!(no_answer.status, AnswerStatus::NoEvidence));
        assert!(no_answer.citations.is_empty());
        let partial = checked_answer(
            ProviderOutput {
                status: OutputStatus::Incomplete,
                text: "unvalidated [S99]".to_owned(),
                usage: None,
            },
            sources(),
        )
        .unwrap();
        assert!(matches!(partial.status, AnswerStatus::Incomplete));
        assert!(partial.citations.is_empty());
        assert!(!partial.answer.contains("S99"));
    }
}
