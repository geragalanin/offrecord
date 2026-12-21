//! OpenAI-compatible Chat Completions (OpenAI, xAI, Gemini, OpenRouter,
//! Ollama, LM Studio). Asks for a JSON-schema response format and falls back
//! to "answer with JSON" instructions for servers that don't support it.

use serde_json::{Value, json};

use crate::pricing::{TokenUsage, reported_cost};

use super::{
    JsonRequest, JsonResponse, LlmError, MAX_RETRIES, error_message, is_retryable, parse_json_text,
    retry_delay,
};

pub struct Client {
    http: reqwest::Client,
    provider: String,
    base_url: String,
    api_key: Option<String>,
    model: String,
}

impl Client {
    pub fn new(
        http: reqwest::Client,
        provider: &str,
        base_url: &str,
        api_key: Option<String>,
        model: &str,
    ) -> Self {
        Self {
            http,
            provider: provider.to_string(),
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: api_key.filter(|k| !k.is_empty()),
            model: model.to_string(),
        }
    }

    fn body(&self, req: &JsonRequest, structured: bool) -> Value {
        let mut instruction = req.instruction.clone();
        if !structured {
            instruction.push_str(&format!(
                "\n\nAnswer with a single JSON object (no code fence) matching this JSON Schema:\n{}",
                req.schema
            ));
        }
        // Plain text when there are no pictures: some local servers take
        // nothing else.
        let user = if req.images.is_empty() {
            json!(format!("{}\n\n{instruction}", req.document))
        } else {
            let mut parts = vec![json!({ "type": "text", "text": req.document })];
            for image in &req.images {
                parts.push(json!({ "type": "text", "text": image.caption }));
                parts.push(json!({
                    "type": "image_url",
                    "image_url": { "url": format!("data:image/jpeg;base64,{}", image.base64()) }
                }));
            }
            parts.push(json!({ "type": "text", "text": instruction }));
            json!(parts)
        };
        let mut body = json!({
            "model": self.model,
            "messages": [
                { "role": "system", "content": req.system },
                { "role": "user", "content": user }
            ],
        });
        if self.provider == "openrouter" {
            // Ask OpenRouter to include the request's cost in `usage`.
            body["usage"] = json!({ "include": true });
        }
        if structured {
            body["response_format"] = json!({
                "type": "json_schema",
                "json_schema": { "name": req.schema_name, "strict": true, "schema": req.schema }
            });
        }
        body
    }

    async fn send(&self, body: &Value) -> Result<(u16, String), LlmError> {
        let mut attempt = 0;
        loop {
            let mut request = self
                .http
                .post(format!("{}/chat/completions", self.base_url))
                .json(body);
            if let Some(key) = &self.api_key {
                request = request.bearer_auth(key);
            }
            let resp = request.send().await?;
            let status = resp.status().as_u16();
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(String::from);
            let text = resp.text().await?;
            if is_retryable(status) && attempt < MAX_RETRIES {
                tokio::time::sleep(retry_delay(attempt, retry_after.as_deref())).await;
                attempt += 1;
                continue;
            }
            return Ok((status, text));
        }
    }

    pub async fn complete_json(
        &self,
        req: &JsonRequest,
        spent: &mut TokenUsage,
    ) -> Result<JsonResponse, LlmError> {
        let (mut status, mut text) = self.send(&self.body(req, true)).await?;
        if status == 400 || status == 422 {
            // Some compatible servers don't support `response_format: json_schema`.
            tracing::info!(provider = %self.provider, "retrying without response_format");
            (status, text) = self.send(&self.body(req, false)).await?;
        }
        if !(200..300).contains(&status) {
            return Err(LlmError::Api {
                provider: self.provider.clone(),
                status,
                message: error_message(&text),
            });
        }
        self.parse(&text, spent)
    }

    fn parse(&self, text: &str, spent: &mut TokenUsage) -> Result<JsonResponse, LlmError> {
        let parse_err = |message: String| LlmError::Parse {
            provider: self.provider.clone(),
            message,
        };
        let v: Value = serde_json::from_str(text).map_err(|e| parse_err(e.to_string()))?;
        let n = |ptr: &str| v.pointer(ptr).and_then(|x| x.as_u64()).unwrap_or(0);
        let prompt = n("/usage/prompt_tokens");
        let cached = n("/usage/prompt_tokens_details/cached_tokens").min(prompt);
        let written = n("/usage/prompt_tokens_details/cache_write_tokens").min(prompt - cached);
        // xAI and Gemini leave the thinking, billed as output, out of
        // `completion_tokens`; the total has it. Some servers send no total.
        let answered = n("/usage/total_tokens").saturating_sub(prompt);
        *spent = spent.plus(&TokenUsage {
            input: prompt - cached - written,
            output: n("/usage/completion_tokens").max(answered),
            cache_read: cached,
            cache_write: written,
            reported_cost_usd: v.get("usage").and_then(reported_cost),
        });
        let choice = v
            .pointer("/choices/0")
            .ok_or_else(|| parse_err("no choices".into()))?;
        if choice.get("finish_reason").and_then(|f| f.as_str()) == Some("length") {
            return Err(LlmError::Truncated);
        }
        if let Some(refusal) = choice
            .pointer("/message/refusal")
            .and_then(|r| r.as_str())
            .filter(|r| !r.is_empty())
        {
            return Err(LlmError::Refusal(refusal.to_string()));
        }
        let content = choice
            .pointer("/message/content")
            .and_then(|c| c.as_str())
            .unwrap_or_default();
        let value =
            parse_json_text(content).ok_or_else(|| parse_err("answer is not JSON".into()))?;
        let model = v
            .get("model")
            .and_then(|m| m.as_str())
            .unwrap_or(&self.model)
            .to_string();
        Ok(JsonResponse { value, model })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn request() -> JsonRequest {
        JsonRequest {
            system: "sys".into(),
            document: "transcript".into(),
            images: vec![],
            instruction: "do it".into(),
            schema_name: "meeting_notes",
            schema: json!({"type": "object"}),
            max_tokens: 1000,
        }
    }

    fn ok(content: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "model": "grok-4.7",
            "choices": [{"finish_reason": "stop", "message": {"content": content}}]
        }))
    }

    fn spent(usage: Value) -> TokenUsage {
        let c = Client::new(reqwest::Client::new(), "xai", "http://x", None, "grok-4.7");
        let answer = json!({
            "choices": [{"finish_reason": "stop", "message": {"content": "{}"}}],
            "usage": usage,
        });
        let mut spent = TokenUsage::default();
        c.parse(&answer.to_string(), &mut spent).unwrap();
        spent
    }

    #[test]
    fn thinking_counts_as_output() {
        // xAI: 94 tokens of thinking are only in the total and the details.
        let xai = spent(json!({
            "prompt_tokens": 32, "completion_tokens": 9, "total_tokens": 135,
            "prompt_tokens_details": {"cached_tokens": 6},
            "completion_tokens_details": {"reasoning_tokens": 94},
        }));
        assert_eq!((xai.input, xai.cache_read, xai.output), (26, 6, 103));
        // OpenAI: already in `completion_tokens`.
        let openai = spent(json!({
            "prompt_tokens": 1486, "completion_tokens": 651, "total_tokens": 2137,
            "completion_tokens_details": {"reasoning_tokens": 512},
        }));
        assert_eq!(openai.output, 651);
        assert_eq!(openai.input, 1486);
        // No total.
        let local = spent(json!({"prompt_tokens": 10, "completion_tokens": 5}));
        assert_eq!(local.output, 5);
    }

    #[test]
    fn cache_reads_and_writes_are_told_apart() {
        let u = spent(json!({
            "prompt_tokens": 12_000, "completion_tokens": 5, "total_tokens": 12_005,
            "prompt_tokens_details": {"cached_tokens": 4_000, "cache_write_tokens": 7_000},
        }));
        assert_eq!(
            (u.input, u.cache_read, u.cache_write),
            (1_000, 4_000, 7_000)
        );
        assert_eq!(u.reported_cost_usd, None);
    }

    #[test]
    fn keeps_the_cost_the_provider_reports() {
        assert_eq!(
            spent(json!({"cost": 0.0123})).reported_cost_usd,
            Some(0.0123)
        );
        let xai = spent(json!({"prompt_tokens": 1, "cost_in_usd_ticks": 10_000_000_000u64}));
        assert_eq!(xai.reported_cost_usd, Some(1.0));
    }

    #[tokio::test]
    async fn structured_request_with_bearer_key() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/chat/completions"))
            .and(header("authorization", "Bearer k"))
            .and(body_partial_json(
                json!({"response_format": {"type": "json_schema"}}),
            ))
            .respond_with(ok("{\"title\":\"T\"}"))
            .expect(1)
            .mount(&server)
            .await;
        let c = Client::new(
            reqwest::Client::new(),
            "xai",
            &server.uri(),
            Some("k".into()),
            "grok-4.7",
        );
        let mut spent = TokenUsage::default();
        let r = c.complete_json(&request(), &mut spent).await.unwrap();
        assert_eq!(r.value["title"], "T");
    }

    #[test]
    fn images_go_as_data_urls_between_the_texts() {
        let c = Client::new(reqwest::Client::new(), "xai", "http://x", None, "grok-4.7");
        let plain = c.body(&request(), true);
        assert_eq!(plain["messages"][1]["content"], "transcript\n\ndo it");

        let mut req = request();
        req.images = vec![super::super::Image {
            caption: "Frame 1".into(),
            jpeg: vec![0xff, 0xd8, 0xff],
        }];
        let b = c.body(&req, false);
        let parts = b["messages"][1]["content"].as_array().unwrap();
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[1]["text"], "Frame 1");
        assert_eq!(parts[2]["image_url"]["url"], "data:image/jpeg;base64,/9j/");
        let last = parts[3]["text"].as_str().unwrap();
        assert!(last.starts_with("do it") && last.contains("JSON Schema"));
    }

    #[tokio::test]
    async fn falls_back_when_response_format_is_unsupported() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(body_partial_json(
                json!({"response_format": {"type": "json_schema"}}),
            ))
            .respond_with(
                ResponseTemplate::new(400).set_body_string("{\"error\":\"unknown field\"}"),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ok("```json\n{\"title\":\"Local\"}\n```"))
            .mount(&server)
            .await;
        // Local servers need no key.
        let c = Client::new(
            reqwest::Client::new(),
            "ollama",
            &server.uri(),
            None,
            "llama3.3",
        );
        let mut spent = TokenUsage::default();
        let r = c.complete_json(&request(), &mut spent).await.unwrap();
        assert_eq!(r.value["title"], "Local");
    }
}
