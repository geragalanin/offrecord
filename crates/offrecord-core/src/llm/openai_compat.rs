//! OpenAI-compatible Chat Completions (OpenAI, xAI, Gemini, OpenRouter,
//! Ollama, LM Studio). Asks for a JSON-schema response format and falls back
//! to "answer with JSON" instructions for servers that don't support it.

use serde_json::{Value, json};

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
        let mut user = format!("{}\n\n{}", req.document, req.instruction);
        if !structured {
            user.push_str(&format!(
                "\n\nAnswer with a single JSON object (no code fence) matching this JSON Schema:\n{}",
                req.schema
            ));
        }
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
                "json_schema": { "name": "meeting_notes", "strict": true, "schema": req.schema }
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

    pub async fn complete_json(&self, req: &JsonRequest) -> Result<JsonResponse, LlmError> {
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
        self.parse(&text)
    }

    fn parse(&self, text: &str) -> Result<JsonResponse, LlmError> {
        let parse_err = |message: String| LlmError::Parse {
            provider: self.provider.clone(),
            message,
        };
        let v: Value = serde_json::from_str(text).map_err(|e| parse_err(e.to_string()))?;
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
        let n = |ptr: &str| v.pointer(ptr).and_then(|x| x.as_u64()).unwrap_or(0);
        let prompt = n("/usage/prompt_tokens");
        let cached = n("/usage/prompt_tokens_details/cached_tokens").min(prompt);
        let usage = crate::pricing::TokenUsage {
            input: prompt - cached,
            output: n("/usage/completion_tokens"),
            cache_read: cached,
            cache_write: 0,
            // OpenRouter reports what the request actually cost.
            reported_cost_usd: v.pointer("/usage/cost").and_then(|c| c.as_f64()),
        };
        Ok(JsonResponse {
            value,
            model,
            usage,
        })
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
            instruction: "do it".into(),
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
        let r = c.complete_json(&request()).await.unwrap();
        assert_eq!(r.value["title"], "T");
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
        let r = c.complete_json(&request()).await.unwrap();
        assert_eq!(r.value["title"], "Local");
    }
}
