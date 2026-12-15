//! Anthropic Messages API over HTTP (no official Rust SDK).
//!
//! Current models reject sampling parameters (`temperature`...) and a
//! disabled-thinking config, so neither is sent; depth is set with
//! `output_config.effort`. Structured output uses `output_config.format`.
//! The transcript block is marked for prompt caching so regenerating notes
//! with another template reuses it.

use serde_json::{Value, json};

use crate::pricing::TokenUsage;

use super::{
    JsonRequest, JsonResponse, LlmError, MAX_RETRIES, error_message, is_retryable, parse_json_text,
    retry_delay,
};

pub const API_VERSION: &str = "2026-10-21";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

pub struct Client {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    model: String,
}

/// Models that accept `output_config.effort`.
fn supports_effort(model: &str) -> bool {
    [
        "claude-fable-",
        "claude-mythos-",
        "claude-opus-5",
        "claude-sonnet-5",
        "claude-haiku-5",
    ]
    .iter()
    .any(|p| model.starts_with(p))
        || [
            "claude-opus-4-5",
            "claude-opus-4-6",
            "claude-opus-4-7",
            "claude-opus-4-8",
        ]
        .contains(&model)
}

/// Models with server-side refusal fallbacks (`fallbacks: "default"`).
fn supports_fallbacks(model: &str) -> bool {
    [
        "claude-fable-5-2",
        "claude-fable-5-1",
        "claude-opus-5-5",
        "claude-opus-5",
        "claude-sonnet-5-5",
    ]
    .contains(&model)
}

impl Client {
    pub fn new(http: reqwest::Client, base_url: &str, api_key: String, model: &str) -> Self {
        Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
            model: model.to_string(),
        }
    }

    fn body(&self, req: &JsonRequest) -> Value {
        let mut output_config = json!({
            "format": { "type": "json_schema", "schema": req.schema },
        });
        if supports_effort(&self.model) {
            output_config["effort"] = json!("medium");
        }
        let mut content = vec![json!({
            "type": "text",
            "text": req.document,
            "cache_control": { "type": "ephemeral" }
        })];
        for image in &req.images {
            content.push(json!({ "type": "text", "text": image.caption }));
            content.push(json!({
                "type": "image",
                "source": { "type": "base64", "media_type": "image/jpeg", "data": image.base64() }
            }));
        }
        content.push(json!({ "type": "text", "text": req.instruction }));
        let mut body = json!({
            "model": self.model,
            "max_tokens": req.max_tokens,
            "system": req.system,
            "messages": [{ "role": "user", "content": content }],
            "output_config": output_config,
        });
        if supports_fallbacks(&self.model) {
            body["fallbacks"] = json!("default");
        }
        body
    }

    pub async fn complete_json(
        &self,
        req: &JsonRequest,
        spent: &mut TokenUsage,
    ) -> Result<JsonResponse, LlmError> {
        let body = self.body(req);
        let mut attempt = 0;
        loop {
            let mut request = self
                .http
                .post(format!("{}/messages", self.base_url))
                .header("x-api-key", &self.api_key)
                .header("anthropic-version", API_VERSION)
                .json(&body);
            if supports_fallbacks(&self.model) {
                request = request.header("anthropic-beta", FALLBACK_BETA);
            }
            let resp = request.send().await?;
            let status = resp.status().as_u16();
            let retry_after = resp
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(String::from);
            let text = resp.text().await?;
            if (200..300).contains(&status) {
                return parse(&text, spent);
            }
            if is_retryable(status) && attempt < MAX_RETRIES {
                tokio::time::sleep(retry_delay(attempt, retry_after.as_deref())).await;
                attempt += 1;
                continue;
            }
            return Err(LlmError::Api {
                provider: "anthropic".into(),
                status,
                message: error_message(&text),
            });
        }
    }
}

fn parse(text: &str, spent: &mut TokenUsage) -> Result<JsonResponse, LlmError> {
    let parse_err = |message: String| LlmError::Parse {
        provider: "anthropic".into(),
        message,
    };
    let v: Value = serde_json::from_str(text).map_err(|e| parse_err(e.to_string()))?;
    let n = |key: &str| {
        v.pointer(&format!("/usage/{key}"))
            .and_then(|x| x.as_u64())
            .unwrap_or(0)
    };
    *spent = spent.plus(&TokenUsage {
        input: n("input_tokens"),
        output: n("output_tokens"),
        cache_read: n("cache_read_input_tokens"),
        cache_write: n("cache_creation_input_tokens"),
        reported_cost_usd: None,
    });
    match v.get("stop_reason").and_then(|s| s.as_str()) {
        Some("refusal") => {
            let category = v
                .pointer("/stop_details/category")
                .and_then(|c| c.as_str())
                .unwrap_or("policy");
            return Err(LlmError::Refusal(category.to_string()));
        }
        Some("max_tokens") => return Err(LlmError::Truncated),
        _ => {}
    }
    let answer: String = v
        .get("content")
        .and_then(|c| c.as_array())
        .map(|blocks| {
            blocks
                .iter()
                .filter(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
                .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                .collect()
        })
        .unwrap_or_default();
    let value = parse_json_text(&answer).ok_or_else(|| parse_err("answer is not JSON".into()))?;
    let model = v
        .get("model")
        .and_then(|m| m.as_str())
        .unwrap_or_default()
        .to_string();
    Ok(JsonResponse { value, model })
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
            schema: json!({"type": "object", "properties": {"title": {"type": "string"}},
                           "required": ["title"], "additionalProperties": false}),
            max_tokens: 1000,
        }
    }

    #[test]
    fn request_body_has_no_sampling_or_thinking_params() {
        let c = Client::new(
            reqwest::Client::new(),
            "http://x",
            "k".into(),
            "claude-opus-5-5",
        );
        let b = c.body(&request());
        assert!(b.get("temperature").is_none());
        assert!(b.get("thinking").is_none());
        assert_eq!(b["output_config"]["effort"], "medium");
        assert_eq!(b["output_config"]["format"]["type"], "json_schema");
        assert_eq!(b["fallbacks"], "default");
        assert_eq!(
            b["messages"][0]["content"][0]["cache_control"]["type"],
            "ephemeral"
        );

        let old = Client::new(
            reqwest::Client::new(),
            "http://x",
            "k".into(),
            "claude-haiku-4-5",
        );
        let b = old.body(&request());
        assert!(b["output_config"].get("effort").is_none());
        assert!(b.get("fallbacks").is_none());
    }

    #[test]
    fn images_follow_the_document_each_after_its_caption() {
        let c = Client::new(
            reqwest::Client::new(),
            "http://x",
            "k".into(),
            "claude-opus-5-5",
        );
        let mut req = request();
        req.images = vec![super::super::Image {
            caption: "Frame 1".into(),
            jpeg: vec![0xff, 0xd8, 0xff],
        }];
        let b = c.body(&req);
        let content = b["messages"][0]["content"].as_array().unwrap();
        assert_eq!(content.len(), 4);
        assert_eq!(content[0]["text"], "transcript");
        assert_eq!(content[1]["text"], "Frame 1");
        assert_eq!(content[2]["type"], "image");
        assert_eq!(content[2]["source"]["media_type"], "image/jpeg");
        assert_eq!(content[2]["source"]["data"], "/9j/");
        assert_eq!(content[3]["text"], "do it");
    }

    #[tokio::test]
    async fn sends_headers_and_parses_json_answer() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/messages"))
            .and(header("x-api-key", "k"))
            .and(header("anthropic-version", API_VERSION))
            .and(header("anthropic-beta", FALLBACK_BETA))
            .and(body_partial_json(json!({"model": "claude-opus-5-5"})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "model": "claude-opus-5-5",
                "stop_reason": "end_turn",
                "content": [
                    {"type": "thinking", "thinking": ""},
                    {"type": "text", "text": "{\"title\": \"Weekly sync\"}"}
                ]
            })))
            .mount(&server)
            .await;
        let c = Client::new(
            reqwest::Client::new(),
            &server.uri(),
            "k".into(),
            "claude-opus-5-5",
        );
        let mut spent = TokenUsage::default();
        let r = c.complete_json(&request(), &mut spent).await.unwrap();
        assert_eq!(r.value["title"], "Weekly sync");
        assert_eq!(r.model, "claude-opus-5-5");
    }

    #[tokio::test]
    async fn refusal_and_errors_are_reported() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "stop_reason": "refusal",
                "stop_details": {"type": "refusal", "category": "cyber"},
                "usage": {"input_tokens": 900, "output_tokens": 5},
                "content": []
            })))
            .mount(&server)
            .await;
        let c = Client::new(
            reqwest::Client::new(),
            &server.uri(),
            "k".into(),
            "claude-opus-5-5",
        );
        let mut spent = TokenUsage::default();
        let err = c.complete_json(&request(), &mut spent).await.unwrap_err();
        assert!(matches!(err, LlmError::Refusal(ref c) if c == "cyber"));
        assert_eq!((spent.input, spent.output), (900, 5), "billed all the same");

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(401).set_body_json(json!({
                "type": "error",
                "error": {"type": "authentication_error", "message": "invalid x-api-key"}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let c = Client::new(
            reqwest::Client::new(),
            &server.uri(),
            "bad".into(),
            "claude-opus-5-5",
        );
        let err = c.complete_json(&request(), &mut spent).await.unwrap_err();
        assert!(err.to_string().contains("invalid x-api-key"), "{err}");
    }
}
