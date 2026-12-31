mod budget;
mod circuit;
mod http;
mod provider;

pub(crate) use http::{idempotency_key, router};
pub(crate) use provider::{OutputStatus, ProviderOutput, Usage};

use std::{sync::Arc, time::Instant};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use url::Url;
use uuid::Uuid;

use crate::{
    Database, Environment, Metrics,
    config::{nonempty_env, parse_bool, parse_i64_range, required_secret},
};
use budget::{Budget, Reservation};
use circuit::CircuitBreaker;
use provider::{OpenAiProvider, Provider, ProviderError};

const MAX_CONTEXT_BYTES: usize = 24 * 1024;
const MAX_PROMPT_BYTES: usize = 4 * 1024;
const MAX_TOTAL_BYTES: usize = 32 * 1024;
const MAX_HISTORY_TURNS: usize = 6;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Chat,
    Summarize,
    Rephrase,
}

impl Operation {
    fn name(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Summarize => "summarize",
            Self::Rephrase => "rephrase",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ChatTurn {
    question: String,
    answer: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GenerateRequest {
    provider: String,
    model: String,
    consent: bool,
    operation: Operation,
    text: String,
    prompt: String,
    history: Vec<ChatTurn>,
}

impl GenerateRequest {
    fn valid(&self, provider: &dyn Provider) -> bool {
        if !self.consent
            || self.provider != provider.id()
            || self.model != provider.model()
            || self.text.len() > MAX_CONTEXT_BYTES
            || self.prompt.len() > MAX_PROMPT_BYTES
            || self.history.len() > MAX_HISTORY_TURNS
        {
            return false;
        }
        if self.operation == Operation::Chat {
            if self.prompt.trim().is_empty()
                || self.history.iter().any(|turn| {
                    turn.question.trim().is_empty()
                        || turn.answer.trim().is_empty()
                        || turn.question.len() > MAX_PROMPT_BYTES
                })
            {
                return false;
            }
        } else if self.text.trim().is_empty() || !self.history.is_empty() {
            return false;
        }
        self.text.len()
            + self.prompt.len()
            + self
                .history
                .iter()
                .map(|turn| turn.question.len() + turn.answer.len())
                .sum::<usize>()
            <= MAX_TOTAL_BYTES
    }
}

#[derive(Serialize)]
pub(crate) struct RagInputSource {
    pub label: String,
    pub page_number: i32,
    pub excerpt: String,
}

pub(crate) struct RagGeneration<'a> {
    pub provider: &'a str,
    pub model: &'a str,
    pub consent: bool,
    pub question: &'a str,
    pub sources: &'a [RagInputSource],
}

#[derive(Clone, Copy)]
enum ProviderInput<'a> {
    Text(&'a GenerateRequest),
    Rag(&'a RagGeneration<'a>),
}

impl ProviderInput<'_> {
    fn name(self) -> &'static str {
        match self {
            Self::Text(request) => request.operation.name(),
            Self::Rag(_) => "rag",
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Settings {
    provider: &'static str,
    provider_name: &'static str,
    model: String,
    max_context_bytes: usize,
    max_prompt_bytes: usize,
    max_total_bytes: usize,
    max_history_turns: usize,
    max_output_tokens: u32,
    daily_account_requests: i64,
    remaining_requests: i64,
}

#[derive(Debug)]
pub(crate) enum AiError {
    Invalid,
    Busy,
    CircuitOpen,
    Duplicate,
    AccountLimit,
    GlobalLimit,
    Unauthorized,
    Database,
    Provider(ProviderError),
}

#[derive(Clone)]
pub struct AiService {
    provider: Arc<dyn Provider>,
    budget: Budget,
    in_flight: Arc<Semaphore>,
    circuit: Arc<CircuitBreaker>,
    max_output_tokens: u32,
    metrics: Metrics,
}

impl AiService {
    /// Initialize an explicitly enabled text-only provider with bounded resources.
    ///
    /// # Errors
    /// Returns an error when the enabled provider configuration is invalid.
    pub fn from_env(
        database: Database,
        environment: Environment,
        metrics: Metrics,
    ) -> anyhow::Result<Option<Self>> {
        if !parse_bool("AI_ENABLED", false)? {
            return Ok(None);
        }
        if nonempty_env("AI_PROVIDER", "openai")? != "openai" {
            bail!("AI_PROVIDER must be openai");
        }
        let model = nonempty_env("AI_MODEL", "")?;
        if model.len() > 128
            || !model.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':')
            })
        {
            bail!("AI_MODEL must be a model identifier");
        }
        let key = required_secret("AI_API_KEY")?;
        if key.len() < 16
            || key.contains("replace-with")
            || !key.bytes().all(|b| b.is_ascii_graphic())
        {
            bail!("AI_API_KEY must contain a valid provider secret");
        }
        let test_http = environment == Environment::Test;
        let endpoint = if test_http {
            let url = Url::parse(&nonempty_env("AI_TEST_ENDPOINT", "")?)
                .context("AI_TEST_ENDPOINT must be an absolute URL")?;
            if url.scheme() != "http"
                || url.host().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
                || url.path() != "/v1/responses"
            {
                bail!("AI_TEST_ENDPOINT must be an isolated HTTP Responses endpoint");
            }
            url
        } else {
            if std::env::var_os("AI_TEST_ENDPOINT").is_some() {
                bail!("AI_TEST_ENDPOINT is only permitted in APP_ENV=test");
            }
            Url::parse("https://api.openai.com/v1/responses")?
        };
        let max_output_tokens =
            u32::try_from(parse_i64_range("AI_MAX_OUTPUT_TOKENS", 2048, 256, 4096)?)?;
        let account_limit = parse_i64_range("AI_DAILY_ACCOUNT_REQUESTS", 20, 1, 1000)?;
        let global_limit = parse_i64_range("AI_DAILY_GLOBAL_REQUESTS", 200, 1, 10000)?;
        let provider = OpenAiProvider::new(endpoint, key, model, max_output_tokens, test_http)?;
        Ok(Some(Self {
            provider: Arc::new(provider),
            budget: Budget::new(database, account_limit, global_limit),
            in_flight: Arc::new(Semaphore::new(4)),
            circuit: Arc::new(CircuitBreaker::default()),
            max_output_tokens,
            metrics,
        }))
    }

    pub(crate) async fn settings(&self, user: Uuid) -> Result<Settings, AiError> {
        Ok(Settings {
            provider: self.provider.id(),
            provider_name: self.provider.display_name(),
            model: self.provider.model().to_owned(),
            max_context_bytes: MAX_CONTEXT_BYTES,
            max_prompt_bytes: MAX_PROMPT_BYTES,
            max_total_bytes: MAX_TOTAL_BYTES,
            max_history_turns: MAX_HISTORY_TURNS,
            max_output_tokens: self.max_output_tokens,
            daily_account_requests: self.budget.account_limit,
            remaining_requests: self
                .budget
                .remaining(user)
                .await
                .map_err(|_| AiError::Database)?,
        })
    }

    async fn generate(
        &self,
        user: Uuid,
        request_id: Uuid,
        request: &GenerateRequest,
    ) -> Result<ProviderOutput, AiError> {
        if !request.valid(self.provider.as_ref()) {
            return Err(AiError::Invalid);
        }
        self.call_provider(user, request_id, ProviderInput::Text(request))
            .await
    }

    pub(crate) async fn generate_rag(
        &self,
        user: Uuid,
        request_id: Uuid,
        request: &RagGeneration<'_>,
    ) -> Result<ProviderOutput, AiError> {
        if !request.consent
            || request.provider != self.provider.id()
            || request.model != self.provider.model()
            || request.question.trim().is_empty()
            || request.question.len() > MAX_PROMPT_BYTES
            || request.sources.is_empty()
            || request.sources.len() > 6
            || request
                .sources
                .iter()
                .map(|source| source.excerpt.len())
                .sum::<usize>()
                > MAX_CONTEXT_BYTES
            || request
                .sources
                .iter()
                .enumerate()
                .any(|(index, source)| source.label != format!("S{}", index + 1))
        {
            return Err(AiError::Invalid);
        }
        self.call_provider(user, request_id, ProviderInput::Rag(request))
            .await
    }

    async fn call_provider(
        &self,
        user: Uuid,
        request_id: Uuid,
        request: ProviderInput<'_>,
    ) -> Result<ProviderOutput, AiError> {
        let _permit = self.in_flight.try_acquire().map_err(|_| AiError::Busy)?;
        let admission = self.circuit.admit().ok_or(AiError::CircuitOpen)?;
        match self
            .budget
            .reserve(user, request_id)
            .await
            .map_err(|_| AiError::Database)?
        {
            Reservation::Admitted => {}
            Reservation::Duplicate => return Err(AiError::Duplicate),
            Reservation::AccountLimit => return Err(AiError::AccountLimit),
            Reservation::GlobalLimit => return Err(AiError::GlobalLimit),
            Reservation::Unauthorized => return Err(AiError::Unauthorized),
        }
        let identifier = safety_identifier(user);
        let started = Instant::now();
        let output = self.provider.generate(request, &identifier).await;
        admission.finish(output.is_ok());
        match &output {
            Ok(result) => {
                let status = match result.status {
                    OutputStatus::Complete => "complete",
                    OutputStatus::Incomplete => "incomplete",
                    OutputStatus::Refused => "refused",
                };
                self.metrics.observe_ai_request(
                    request.name(),
                    status,
                    started.elapsed().as_secs_f64(),
                );
                if let Some(usage) = &result.usage {
                    self.metrics
                        .observe_ai_tokens(usage.input_tokens, usage.output_tokens);
                }
            }
            Err(error) => {
                let status = match error {
                    ProviderError::Timeout => "timeout",
                    ProviderError::Unavailable => "unavailable",
                    ProviderError::Rejected => "rejected",
                    ProviderError::InvalidResponse => "invalid_response",
                };
                self.metrics.observe_ai_request(
                    request.name(),
                    status,
                    started.elapsed().as_secs_f64(),
                );
                tracing::warn!(
                    operation = request.name(),
                    status,
                    "ai_provider_request_failed"
                );
            }
        }
        output.map_err(AiError::Provider)
    }
}

fn safety_identifier(user: Uuid) -> String {
    let mut digest = Sha256::new();
    digest.update(b"pdf-editor-ai-v1\0");
    digest.update(user.as_bytes());
    hex::encode(digest.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> OpenAiProvider {
        OpenAiProvider::new(
            Url::parse("http://localhost/v1/responses").unwrap(),
            "synthetic-test-secret".to_owned(),
            "fixture-model".to_owned(),
            1024,
            true,
        )
        .unwrap()
    }

    fn request() -> GenerateRequest {
        GenerateRequest {
            provider: "openai".to_owned(),
            model: "fixture-model".to_owned(),
            consent: true,
            operation: Operation::Chat,
            text: "Document".to_owned(),
            prompt: "Question?".to_owned(),
            history: Vec::new(),
        }
    }

    #[test]
    fn validates_consent_model_operation_and_utf8_bounds() {
        let provider = provider();
        let mut request = request();
        assert!(request.valid(&provider));
        request.consent = false;
        assert!(!request.valid(&provider));
        request.consent = true;
        request.model = "unknown".to_owned();
        assert!(!request.valid(&provider));
        request.model = "fixture-model".to_owned();
        request.text = "ș".repeat(MAX_CONTEXT_BYTES / 2 + 1);
        assert!(!request.valid(&provider));
        request.text = "Document".to_owned();
        request.operation = Operation::Summarize;
        request.history.push(ChatTurn {
            question: "Q".to_owned(),
            answer: "A".to_owned(),
        });
        assert!(!request.valid(&provider));
        request.history.clear();
        assert!(request.valid(&provider));
        request.text.clear();
        assert!(!request.valid(&provider));
    }

    #[test]
    fn safety_identifier_is_stable_and_opaque() {
        let id = Uuid::new_v4();
        let identifier = safety_identifier(id);
        assert_eq!(identifier.len(), 64);
        assert_eq!(identifier, safety_identifier(id));
        assert_ne!(identifier, safety_identifier(Uuid::new_v4()));
        assert!(!identifier.contains(&id.to_string()));
    }
}
