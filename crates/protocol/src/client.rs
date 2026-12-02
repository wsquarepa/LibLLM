//! HTTP client for the llama.cpp completions API with streaming support.

use std::io::Write;
use std::time::Instant;

use crate::error::{ApiError, Result, user_text};
use futures_util::StreamExt;
use reqwest::header::{HeaderName, HeaderValue, InvalidHeaderName, InvalidHeaderValue};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::mpsc;

use adamantine_core::config::{Auth, AuthKind};
use adamantine_core::sampling::SamplingParams;
use adamantine_core::text::error_chain;

/// Maximum accepted body size for `GET /props`. Real props payloads are a few KB;
/// 1 MiB bounds hostile servers while remaining well above legitimate templates.
const MAX_PROPS_BODY_BYTES: usize = 1_048_576;

/// How much of a non-2xx response body is read into [`ApiError::HttpStatus`].
const MAX_ERROR_BODY_BYTES: usize = 4096;

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("auth {variant}: {field} is required")]
    EmptyRequiredField {
        variant: AuthKind,
        field: &'static str,
    },
    #[error("invalid header name: {0}")]
    InvalidHeaderName(InvalidHeaderName),
    #[error("invalid header value: {0}")]
    InvalidHeaderValue(InvalidHeaderValue),
}

/// Applies the configured authentication to an outbound request builder.
///
/// Returns an error if a `Header` variant contains an invalid `HeaderName` or
/// `HeaderValue` at runtime. Save-time validation prevents this in normal flows;
/// a runtime failure here indicates corrupted state and is surfaced rather than
/// silently dropped.
pub fn apply_auth(
    auth: &Auth,
    req: reqwest::RequestBuilder,
) -> std::result::Result<reqwest::RequestBuilder, AuthError> {
    match auth {
        Auth::None => Ok(req),
        Auth::Basic { username, password } => Ok(req.basic_auth(username, Some(password))),
        Auth::Bearer { token } => Ok(req.bearer_auth(token)),
        Auth::Header { name, value } => {
            let n =
                HeaderName::from_bytes(name.as_bytes()).map_err(AuthError::InvalidHeaderName)?;
            let v = HeaderValue::from_str(value).map_err(AuthError::InvalidHeaderValue)?;
            Ok(req.header(n, v))
        }
        Auth::Query { name, value } => Ok(req.query(&[(name.as_str(), value.as_str())])),
    }
}

/// Checks that `name` can be sent as an HTTP header name.
pub fn validate_header_name(name: &str) -> std::result::Result<(), AuthError> {
    HeaderName::from_bytes(name.as_bytes())
        .map(drop)
        .map_err(AuthError::InvalidHeaderName)
}

pub fn validate_auth(auth: &Auth) -> std::result::Result<(), AuthError> {
    match auth {
        Auth::None => Ok(()),
        Auth::Basic { username, password } => {
            if username.is_empty() {
                return Err(AuthError::EmptyRequiredField {
                    variant: AuthKind::Basic,
                    field: "username",
                });
            }
            if password.is_empty() {
                return Err(AuthError::EmptyRequiredField {
                    variant: AuthKind::Basic,
                    field: "password",
                });
            }
            Ok(())
        }
        Auth::Bearer { token } => {
            if token.is_empty() {
                return Err(AuthError::EmptyRequiredField {
                    variant: AuthKind::Bearer,
                    field: "token",
                });
            }
            Ok(())
        }
        Auth::Header { name, value } => {
            if name.is_empty() {
                return Err(AuthError::EmptyRequiredField {
                    variant: AuthKind::Header,
                    field: "name",
                });
            }
            if value.is_empty() {
                return Err(AuthError::EmptyRequiredField {
                    variant: AuthKind::Header,
                    field: "value",
                });
            }
            HeaderName::from_bytes(name.as_bytes()).map_err(AuthError::InvalidHeaderName)?;
            HeaderValue::from_str(value).map_err(AuthError::InvalidHeaderValue)?;
            Ok(())
        }
        Auth::Query { name, value } => {
            if name.is_empty() {
                return Err(AuthError::EmptyRequiredField {
                    variant: AuthKind::Query,
                    field: "name",
                });
            }
            if value.is_empty() {
                return Err(AuthError::EmptyRequiredField {
                    variant: AuthKind::Query,
                    field: "value",
                });
            }
            Ok(())
        }
    }
}

/// HTTP client for the llama.cpp `/completions` and `/models` endpoints.
#[derive(Clone)]
pub struct ApiClient {
    client: reqwest::Client,
    base_url: String,
    auth: Auth,
}

#[derive(Deserialize)]
struct SseChoice {
    text: Option<String>,
}

#[derive(Deserialize)]
struct SseEvent {
    choices: Vec<SseChoice>,
}

/// A token event from a streaming completion response.
pub enum StreamToken {
    /// The server accepted the request: its response arrived with a success status, so it has
    /// the prompt. Sent once, before any fragment.
    Accepted,
    /// An incremental text fragment received during generation.
    Token(String),
    /// Generation completed; contains the full concatenated response text.
    Done(String),
    /// An error occurred during streaming; contains the error description.
    Error(String),
}

impl ApiClient {
    /// Creates a new client targeting the given base URL (e.g. `http://localhost:5001/v1`).
    ///
    /// When `tls_skip_verify` is true, TLS certificate validation is disabled.
    #[expect(
        clippy::expect_used,
        reason = "reqwest's builder fails only without a TLS backend; install_default_crypto_provider above guarantees one"
    )]
    pub fn new(base_url: &str, tls_skip_verify: bool, auth: Auth) -> Self {
        crate::crypto_provider::install_default_crypto_provider();
        let client = reqwest::Client::builder()
            .danger_accept_invalid_certs(tls_skip_verify)
            .build()
            .expect("failed to build HTTP client");

        Self {
            client,
            base_url: base_url.trim_end_matches('/').to_owned(),
            auth,
        }
    }

    /// Queries `GET /models` and returns the first model ID. Fails with
    /// [`ApiError::HttpStatus`] for a non-2xx response, [`ApiError::MissingField`] for a list
    /// without a model, and [`ApiError::Request`] or [`ApiError::Auth`] when the request cannot
    /// be made.
    pub async fn fetch_model_name(&self) -> Result<String> {
        let url = format!("{}/models", self.base_url);
        let start = Instant::now();
        let result: Result<String> = async {
            let resp = apply_auth(
                &self.auth,
                self.client
                    .get(&url)
                    .timeout(std::time::Duration::from_secs(5)),
            )?
            .send()
            .await?;
            if !resp.status().is_success() {
                return Err(ApiError::HttpStatus {
                    status: resp.status().as_u16(),
                    body: read_error_body(resp).await,
                });
            }
            let body: serde_json::Value = resp.json().await?;
            body["data"][0]["id"]
                .as_str()
                .map(String::from)
                .ok_or(ApiError::MissingField {
                    endpoint: "/models",
                    field: "data[0].id",
                })
        }
        .await;

        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        match &result {
            Ok(name) => tracing::info!(
                phase = "request",
                result = "ok",
                elapsed_ms = elapsed_ms,
                model_name_bytes = name.len(),
                "client.models"
            ),
            Err(err) => tracing::error!(
                phase = "request",
                result = "error",
                elapsed_ms = elapsed_ms,
                error = %error_chain(&err),
                "client.models"
            ),
        }

        result
    }

    /// Streams a completion request, writing each token to `writer` as it arrives.
    ///
    /// Returns the full concatenated response on success.
    pub async fn stream_completion(
        &self,
        prompt: &str,
        stop_tokens: &[&str],
        sampling: &SamplingParams,
        writer: &mut impl Write,
    ) -> Result<String> {
        let resp = self.start_completion(prompt, stop_tokens, sampling).await?;
        let mut full_response = String::new();
        consume_completion_stream(resp, |text| {
            write!(writer, "{text}")?;
            writer.flush()?;
            full_response.push_str(text);
            Ok(true)
        })
        .await?;
        Ok(full_response)
    }

    /// Streams a completion request, sending each token as a `StreamToken` over `sender`.
    ///
    /// Sends `StreamToken::Done` on success or `StreamToken::Error` on failure.
    pub async fn stream_completion_to_channel(
        &self,
        prompt: &str,
        stop_tokens: &[&str],
        sampling: &SamplingParams,
        sender: mpsc::Sender<StreamToken>,
    ) {
        let result = self
            .stream_completion_channel_inner(prompt, stop_tokens, sampling, &sender)
            .await;
        match result {
            Ok(full) => {
                let _ = sender.send(StreamToken::Done(full)).await;
            }
            Err(e) => {
                let _ = sender.send(StreamToken::Error(user_text(&e))).await;
            }
        }
    }

    /// Streams a completion request, sending each text fragment as a `StreamToken::Token` over
    /// `sender` as it arrives.
    ///
    /// Unlike [`Self::stream_completion_to_channel`] the failure is returned typed, so a caller
    /// can tell a non-2xx status from a dropped connection. Returns the full concatenated
    /// response on success. Dropping the returned future abandons the request.
    pub async fn stream_completion_tokens(
        &self,
        prompt: &str,
        stop_tokens: &[&str],
        sampling: &SamplingParams,
        sender: &mpsc::Sender<StreamToken>,
    ) -> Result<String> {
        self.stream_completion_channel_inner(prompt, stop_tokens, sampling, sender)
            .await
    }

    async fn stream_completion_channel_inner(
        &self,
        prompt: &str,
        stop_tokens: &[&str],
        sampling: &SamplingParams,
        sender: &mpsc::Sender<StreamToken>,
    ) -> Result<String> {
        let start = Instant::now();
        tracing::info!(
            phase = "start",
            prompt_bytes = prompt.len(),
            stop_token_count = stop_tokens.len(),
            max_tokens = sampling.max_tokens,
            temperature = sampling.temperature,
            "client.stream"
        );
        let resp = match self.start_completion(prompt, stop_tokens, sampling).await {
            Ok(resp) => resp,
            Err(err) => {
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                tracing::error!(
                    phase = "done",
                    result = "error",
                    elapsed_ms = elapsed_ms,
                    error = %error_chain(&err),
                    "client.stream"
                );
                return Err(err);
            }
        };
        if sender.send(StreamToken::Accepted).await.is_err() {
            tracing::info!(
                phase = "done",
                result = "ok",
                reason = "receiver_dropped",
                elapsed_ms = start.elapsed().as_secs_f64() * 1000.0,
                "client.stream"
            );
            return Ok(String::new());
        }
        let mut stream = resp.bytes_stream();
        let mut buffer = Vec::<u8>::new();
        let mut consumed = 0usize;
        let mut full_response = String::new();
        let mut token_chunks = 0usize;

        while let Some(chunk) = stream.next().await {
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(err) => {
                    let err = ApiError::from(err);
                    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                    tracing::error!(
                        phase = "done",
                        result = "error",
                        elapsed_ms = elapsed_ms,
                        response_bytes = full_response.len(),
                        token_chunks = token_chunks,
                        error = %error_chain(&err),
                        "client.stream"
                    );
                    return Err(err);
                }
            };
            buffer.extend_from_slice(&chunk);

            while let Some((line_start, line_end)) = next_line_bounds(&buffer, consumed) {
                let line_bytes = &buffer[line_start..line_end];
                consumed = line_end + 1;

                if let Some(text) = parse_token_line(line_bytes) {
                    full_response.push_str(&text);
                    token_chunks += 1;
                    if sender.send(StreamToken::Token(text)).await.is_err() {
                        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                        tracing::info!(
                            phase = "done",
                            result = "ok",
                            reason = "receiver_dropped",
                            elapsed_ms = elapsed_ms,
                            response_bytes = full_response.len(),
                            token_chunks = token_chunks,
                            "client.stream"
                        );
                        return Ok(full_response);
                    }
                }
            }

            if consumed > 0 {
                buffer.drain(..consumed);
                consumed = 0;
            }
        }

        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        tracing::info!(
            phase = "done",
            result = "ok",
            elapsed_ms = elapsed_ms,
            response_bytes = full_response.len(),
            token_chunks = token_chunks,
            "client.stream"
        );
        Ok(full_response)
    }

    /// Sends a non-streaming completion request and returns the full response content.
    pub async fn complete(
        &self,
        prompt: &str,
        stop_tokens: &[&str],
        sampling: &SamplingParams,
    ) -> Result<String> {
        let url = self.completions_url();
        let body = json!({
            "prompt": prompt,
            "stream": false,
            "temperature": sampling.temperature,
            "max_tokens": sampling.max_tokens,
            "top_k": sampling.top_k,
            "top_p": sampling.top_p,
            "min_p": sampling.min_p,
            "repeat_last_n": sampling.repeat_last_n,
            "repeat_penalty": sampling.repeat_penalty,
            "stop": stop_tokens,
            "samplers": ["top_k", "top_p", "min_p", "temperature"],
        });

        let start = Instant::now();
        tracing::info!(
            phase = "start",
            prompt_bytes = prompt.len(),
            stop_token_count = stop_tokens.len(),
            max_tokens = sampling.max_tokens,
            temperature = sampling.temperature,
            "client.complete"
        );
        let send_result = apply_auth(&self.auth, self.client.post(&url).json(&body))?
            .send()
            .await
            .map_err(ApiError::from);
        let resp = match send_result {
            Ok(resp) => resp,
            Err(err) => {
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                tracing::error!(
                    phase = "done",
                    result = "error",
                    elapsed_ms = elapsed_ms,
                    error = %error_chain(&err),
                    "client.complete"
                );
                return Err(err);
            }
        };

        if !resp.status().is_success() {
            let status = resp.status();
            let text = read_error_body(resp).await;
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            tracing::error!(
                phase = "done",
                result = "error",
                elapsed_ms = elapsed_ms,
                status = status.as_u16(),
                body_excerpt_bytes = text.len(),
                "client.complete"
            );
            return Err(ApiError::HttpStatus {
                status: status.as_u16(),
                body: text,
            });
        }

        let json: serde_json::Value = match resp.json().await {
            Ok(json) => json,
            Err(err) => {
                let err = ApiError::from(err);
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                tracing::error!(
                    phase = "done",
                    result = "error",
                    elapsed_ms = elapsed_ms,
                    error = %error_chain(&err),
                    "client.complete"
                );
                return Err(err);
            }
        };
        let content = json["choices"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        tracing::info!(
            phase = "done",
            result = "ok",
            elapsed_ms = elapsed_ms,
            response_bytes = content.len(),
            "client.complete"
        );
        Ok(content)
    }

    /// Fetches `{server}/props` as JSON, logging failures under `log_target`.
    /// Returns `None` on auth, transport, HTTP-status, body-too-large, or body-parse failure.
    async fn fetch_props_json(&self, log_target: &'static str) -> Option<serde_json::Value> {
        let url = format!("{}/props", self.base_url.trim_end_matches("/v1"));
        let start = Instant::now();
        let builder = match apply_auth(&self.auth, self.client.get(&url)) {
            Ok(b) => b,
            Err(err) => {
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                tracing::error!(
                    phase = "request",
                    result = "error",
                    elapsed_ms = elapsed_ms,
                    error = %error_chain(&err),
                    "{}", log_target
                );
                return None;
            }
        };
        let resp = match builder
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
        {
            Ok(resp) => resp,
            Err(err) => {
                let err = ApiError::from(err);
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                tracing::error!(
                    phase = "request",
                    result = "error",
                    elapsed_ms = elapsed_ms,
                    error = %error_chain(&err),
                    "{}", log_target
                );
                return None;
            }
        };
        if !resp.status().is_success() {
            let status = resp.status();
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            tracing::error!(
                phase = "request",
                result = "error",
                elapsed_ms = elapsed_ms,
                status = status.as_u16(),
                "{}",
                log_target
            );
            return None;
        }
        // Cap the untrusted /props body before JSON parse so a hostile server cannot
        // force multi-MB allocations during template discovery.
        let bytes = match resp.bytes().await {
            Ok(bytes) => bytes,
            Err(err) => {
                let err = ApiError::from(err);
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                tracing::error!(
                    phase = "request",
                    result = "error",
                    elapsed_ms = elapsed_ms,
                    error = %error_chain(&err),
                    "{}", log_target
                );
                return None;
            }
        };
        if bytes.len() > MAX_PROPS_BODY_BYTES {
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            tracing::error!(
                phase = "request",
                result = "error",
                elapsed_ms = elapsed_ms,
                body_bytes = bytes.len(),
                max_bytes = MAX_PROPS_BODY_BYTES,
                "{}",
                log_target
            );
            return None;
        }
        match serde_json::from_slice(&bytes) {
            Ok(json) => Some(json),
            Err(err) => {
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                tracing::error!(
                    phase = "request",
                    result = "error",
                    elapsed_ms = elapsed_ms,
                    error = %error_chain(&err),
                    "{}", log_target
                );
                None
            }
        }
    }

    /// Queries the llama.cpp server for its context size (`n_ctx`).
    /// Returns `None` if the server doesn't support the endpoint or the field is missing.
    pub async fn fetch_server_context_size(&self) -> Option<usize> {
        let start = Instant::now();
        let json = self.fetch_props_json("client.props").await?;
        let n_ctx = json["default_generation_settings"]["n_ctx"]
            .as_u64()
            .map(|n| n as usize);
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        match n_ctx {
            Some(size) => tracing::info!(
                phase = "request",
                result = "ok",
                elapsed_ms = elapsed_ms,
                n_ctx = size,
                "client.props"
            ),
            None => tracing::info!(
                phase = "request",
                result = "missing",
                elapsed_ms = elapsed_ms,
                "client.props"
            ),
        }
        n_ctx
    }

    /// Queries the server for its chat template (`chat_template` field of `/props`).
    /// Returns `None` if the field is missing/empty or the request fails.
    /// Strips trailing NUL bytes (a known llama.cpp quirk).
    pub async fn fetch_server_chat_template(&self) -> Option<String> {
        let start = Instant::now();
        let json = self.fetch_props_json("client.props.chat_template").await?;
        let template = json["chat_template"]
            .as_str()
            .map(|s| s.trim_end_matches('\0').to_owned());
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        match &template {
            Some(t) if !t.is_empty() => {
                tracing::info!(
                    phase = "request",
                    result = "ok",
                    elapsed_ms = elapsed_ms,
                    template_bytes = t.len(),
                    "client.props.chat_template"
                );
                Some(t.clone())
            }
            _ => {
                tracing::info!(
                    phase = "request",
                    result = "missing",
                    elapsed_ms = elapsed_ms,
                    "client.props.chat_template"
                );
                None
            }
        }
    }

    /// POSTs `body` to `{server}{endpoint}` and extracts a token count from the JSON
    /// response. `extract` returns `None` when the expected value is absent or the
    /// wrong type; `field` is the name recorded in `ApiError::MissingField`.
    async fn tokenize_request(
        &self,
        endpoint: &'static str,
        body: serde_json::Value,
        log_target: &'static str,
        field: &'static str,
        extract: fn(&serde_json::Value) -> Option<usize>,
    ) -> Result<usize> {
        let url = format!("{}{}", self.base_url.trim_end_matches("/v1"), endpoint);
        let start = Instant::now();
        let builder =
            apply_auth(&self.auth, self.client.post(&url).json(&body)).inspect_err(|err| {
                tracing::error!(
                    phase = "auth",
                    result = "error",
                    error = %error_chain(err),
                    "{}", log_target
                );
            })?;

        let resp = builder.send().await.map_err(|err| {
            let err = ApiError::from(err);
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            tracing::error!(
                phase = "request",
                result = "error",
                elapsed_ms = elapsed_ms,
                error = %error_chain(&err),
                "{}", log_target
            );
            err
        })?;

        if !resp.status().is_success() {
            let status = resp.status();
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            tracing::error!(
                phase = "request",
                result = "error",
                elapsed_ms = elapsed_ms,
                status = status.as_u16(),
                "{}",
                log_target
            );
            return Err(ApiError::HttpStatus {
                status: status.as_u16(),
                body: String::new(),
            });
        }

        let json: serde_json::Value = resp.json().await.map_err(|err| {
            let err = ApiError::from(err);
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            tracing::error!(
                phase = "request",
                result = "error",
                elapsed_ms = elapsed_ms,
                error = %error_chain(&err),
                "{}", log_target
            );
            err
        })?;

        let count = extract(&json).ok_or(ApiError::MissingField { endpoint, field })?;

        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        tracing::debug!(
            phase = "request",
            result = "ok",
            elapsed_ms = elapsed_ms,
            count = count,
            "{}",
            log_target
        );
        Ok(count)
    }

    /// Calls `POST {server}/tokenize` with the given text and returns the token count.
    /// When `add_special` is true, BOS/EOS tokens are included in the count.
    pub async fn tokenize(&self, text: &str, add_special: bool) -> Result<usize> {
        let body = serde_json::json!({ "content": text, "add_special": add_special });
        self.tokenize_request("/tokenize", body, "client.tokenize", "tokens", |json| {
            json["tokens"].as_array().map(|a| a.len())
        })
        .await
    }

    /// Calls `POST {server}/api/extra/tokencount` (KoboldCPP) with the given text and returns the token count.
    /// KoboldCPP does not expose an `add_special` toggle; it always counts as the configured model does.
    pub async fn tokenize_kobold(&self, text: &str) -> Result<usize> {
        let body = serde_json::json!({ "prompt": text });
        self.tokenize_request(
            "/api/extra/tokencount",
            body,
            "client.tokenize_kobold",
            "value",
            |json| json["value"].as_u64().map(|v| v as usize),
        )
        .await
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// A client sending to `base_url` with this one's authentication and TLS settings.
    pub fn at_base_url(&self, base_url: &str) -> Self {
        Self {
            client: self.client.clone(),
            base_url: base_url.trim_end_matches('/').to_owned(),
            auth: self.auth.clone(),
        }
    }

    /// The URL completion requests are posted to.
    pub fn completions_url(&self) -> String {
        format!("{}/completions", self.base_url)
    }

    async fn start_completion(
        &self,
        prompt: &str,
        stop_tokens: &[&str],
        sampling: &SamplingParams,
    ) -> Result<reqwest::Response> {
        let url = self.completions_url();
        let body = json!({
            "prompt": prompt,
            "stream": true,
            "temperature": sampling.temperature,
            "max_tokens": sampling.max_tokens,
            "top_k": sampling.top_k,
            "top_p": sampling.top_p,
            "min_p": sampling.min_p,
            "repeat_last_n": sampling.repeat_last_n,
            "repeat_penalty": sampling.repeat_penalty,
            "stop": stop_tokens,
            "samplers": ["top_k", "top_p", "min_p", "temperature"],
        });

        let resp = apply_auth(&self.auth, self.client.post(&url).json(&body))?
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let text = read_error_body(resp).await;
            tracing::error!(
                phase = "start",
                result = "error",
                status = status.as_u16(),
                body_excerpt_bytes = text.len(),
                "client.stream"
            );
            return Err(ApiError::HttpStatus {
                status: status.as_u16(),
                body: text,
            });
        }

        Ok(resp)
    }
}

/// The first [`MAX_ERROR_BODY_BYTES`] of a non-2xx response body as text, reading no further. A
/// bracketed note ends it when the body was longer, or when reading it failed part-way.
async fn read_error_body(mut response: reqwest::Response) -> String {
    let mut excerpt = Vec::new();
    let note = loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let room = MAX_ERROR_BODY_BYTES - excerpt.len();
                excerpt.extend_from_slice(&chunk[..chunk.len().min(room)]);
                if chunk.len() > room {
                    break Some(format!("[body cut after {MAX_ERROR_BODY_BYTES} bytes]"));
                }
            }
            Ok(None) => break None,
            Err(error) => {
                break Some(format!(
                    "[reading the body failed: {}]",
                    error_chain(&ApiError::from(error))
                ));
            }
        }
    };
    let Some(note) = note else {
        return String::from_utf8_lossy(&excerpt).into_owned();
    };
    // An excerpt that stops inside a character drops the part of it that was read.
    if let Err(error) = std::str::from_utf8(&excerpt)
        && error.error_len().is_none()
    {
        excerpt.truncate(error.valid_up_to());
    }
    format!("{} {note}", String::from_utf8_lossy(&excerpt))
}

async fn consume_completion_stream<F>(resp: reqwest::Response, mut on_token: F) -> Result<()>
where
    F: FnMut(&str) -> Result<bool>,
{
    let mut stream = resp.bytes_stream();
    let mut buffer = Vec::<u8>::new();
    let mut consumed = 0usize;

    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        buffer.extend_from_slice(&chunk);

        while let Some((line_start, line_end)) = next_line_bounds(&buffer, consumed) {
            let line_bytes = &buffer[line_start..line_end];
            consumed = line_end + 1;

            if let Some(text) = parse_token_line(line_bytes)
                && !on_token(&text)?
            {
                return Ok(());
            }
        }

        if consumed > 0 {
            buffer.drain(..consumed);
            consumed = 0;
        }
    }

    Ok(())
}

fn next_line_bounds(buffer: &[u8], start: usize) -> Option<(usize, usize)> {
    let rel_end = buffer.get(start..)?.iter().position(|&b| b == b'\n')?;
    Some((start, start + rel_end))
}

fn parse_token_line(line_bytes: &[u8]) -> Option<String> {
    let line = std::str::from_utf8(line_bytes).ok()?.trim();
    if line.is_empty() {
        return None;
    }

    let data = line.strip_prefix("data: ").unwrap_or(line);
    if data == "[DONE]" {
        return None;
    }

    let event: SseEvent = serde_json::from_str(data).ok()?;
    let text = event.choices.first().and_then(|c| c.text.as_deref())?;
    (!text.is_empty()).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tracing::field::{Field, Visit};
    use tracing::{Event, Subscriber};
    use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
    use tracing_subscriber::registry;

    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn tokenize_returns_token_count() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "tokens": [1, 2, 3, 4, 5]
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        let count = client.tokenize("hello world", true).await.unwrap();
        assert_eq!(count, 5);
    }

    #[tokio::test]
    async fn tokenize_returns_error_on_server_failure() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        assert!(client.tokenize("hello", true).await.is_err());
    }

    #[tokio::test]
    async fn tokenize_kobold_returns_value_count() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/extra/tokencount"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "value": 5,
                "ids": [1, 22177, 1044, 4304, 1033]
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        let count = client.tokenize_kobold("Hello, world!").await.unwrap();
        assert_eq!(count, 5);
    }

    #[tokio::test]
    async fn tokenize_kobold_returns_error_on_server_failure() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/extra/tokencount"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        assert!(client.tokenize_kobold("hello").await.is_err());
    }

    #[tokio::test]
    async fn tokenize_kobold_errors_when_value_missing() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/extra/tokencount"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "ids": [1, 2, 3]
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        assert!(client.tokenize_kobold("hello").await.is_err());
    }

    #[tokio::test]
    async fn fetch_server_chat_template_returns_template_field() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "chat_template": "{% for m in messages %}{{ m.role }}{% endfor %}",
                "default_generation_settings": { "n_ctx": 8192 }
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        let template = client.fetch_server_chat_template().await;
        assert!(template.is_some());
        assert!(template.unwrap().contains("messages"));
    }

    #[tokio::test]
    async fn fetch_server_chat_template_returns_none_when_missing() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "default_generation_settings": { "n_ctx": 8192 }
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        assert!(client.fetch_server_chat_template().await.is_none());
    }

    #[tokio::test]
    async fn fetch_server_chat_template_strips_trailing_nul() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "chat_template": "hello\u{0000}\u{0000}"
            })))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        assert_eq!(
            client.fetch_server_chat_template().await.as_deref(),
            Some("hello")
        );
    }

    #[tokio::test]
    async fn fetch_props_rejects_body_over_max_bytes() {
        let server = MockServer::start().await;
        // Oversized body: padded JSON object larger than MAX_PROPS_BODY_BYTES.
        let padding = "x".repeat(MAX_PROPS_BODY_BYTES);
        let body = format!(r#"{{"chat_template":"{padding}"}}"#);
        assert!(body.len() > MAX_PROPS_BODY_BYTES);
        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(&server)
            .await;

        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, adamantine_core::config::Auth::None);

        assert!(client.fetch_server_chat_template().await.is_none());
        assert!(client.fetch_server_context_size().await.is_none());
    }

    /// The body of the error each request that reads one returns when the server answers 500
    /// with `body`.
    async fn error_bodies(body: &str) -> [String; 2] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(ResponseTemplate::new(500).set_body_string(body))
            .mount(&server)
            .await;
        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, Auth::None);
        let sampling = SamplingParams::default();

        let complete = client.complete("hi", &[], &sampling).await;
        let stream = client
            .stream_completion("hi", &[], &sampling, &mut Vec::new())
            .await;

        [complete, stream].map(|result| match result {
            Err(ApiError::HttpStatus { status: 500, body }) => body,
            other => panic!("expected the HTTP status error, got {other:?}"),
        })
    }

    #[tokio::test]
    async fn an_error_body_up_to_the_limit_is_kept_whole() {
        let body = "a".repeat(MAX_ERROR_BODY_BYTES);

        for read in error_bodies(&body).await {
            assert_eq!(read, body);
        }
    }

    #[tokio::test]
    async fn a_longer_error_body_is_cut_at_the_limit_and_says_so() {
        let body = "a".repeat(MAX_ERROR_BODY_BYTES * 64);

        for read in error_bodies(&body).await {
            assert_eq!(
                read,
                format!(
                    "{} [body cut after 4096 bytes]",
                    "a".repeat(MAX_ERROR_BODY_BYTES)
                )
            );
        }
    }

    #[tokio::test]
    async fn a_cut_inside_a_character_drops_that_character() {
        let kept = "a".repeat(MAX_ERROR_BODY_BYTES - 1);
        let body = format!("{kept}\u{e9} and more");

        for read in error_bodies(&body).await {
            assert_eq!(read, format!("{kept} [body cut after 4096 bytes]"));
        }
    }

    #[tokio::test]
    async fn a_model_lookup_error_carries_only_the_excerpt() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(503).set_body_string("m".repeat(MAX_ERROR_BODY_BYTES * 2)),
            )
            .mount(&server)
            .await;
        let base = format!("{}/v1", server.uri());
        let client = ApiClient::new(&base, false, Auth::None);

        let error = user_text(&client.fetch_model_name().await.unwrap_err());

        assert!(error.ends_with("[body cut after 4096 bytes]"), "{error}");
        assert_eq!(error.matches('m').count(), MAX_ERROR_BODY_BYTES);
    }

    /// Every event's fields, as they would be written to a log.
    #[derive(Clone, Default)]
    struct CapturedLog(Arc<Mutex<String>>);

    impl CapturedLog {
        fn text(&self) -> String {
            self.0.lock().unwrap().clone()
        }
    }

    impl<S: Subscriber> Layer<S> for CapturedLog {
        fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
            let mut text = self.0.lock().unwrap();
            event.record(&mut FieldText(&mut text));
            text.push('\n');
        }
    }

    struct FieldText<'a>(&'a mut String);

    impl Visit for FieldText<'_> {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            self.0.push_str(&format!("{}={value:?} ", field.name()));
        }
    }

    #[tokio::test]
    async fn a_failed_request_logs_its_status_but_not_a_body_echoing_the_prompt() {
        const PROMPT: &str = "the user's private chat text";
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/completions"))
            .respond_with(
                ResponseTemplate::new(500).set_body_string(format!("cannot answer: {PROMPT}")),
            )
            .mount(&server)
            .await;
        let client = ApiClient::new(&format!("{}/v1", server.uri()), false, Auth::None);
        let sampling = SamplingParams::default();
        let log = CapturedLog::default();
        let _guard = tracing::subscriber::set_default(registry().with(log.clone()));

        let (sender, _receiver) = mpsc::channel(8);
        let streamed = client
            .stream_completion_tokens(PROMPT, &[], &sampling, &sender)
            .await
            .unwrap_err();
        client.complete(PROMPT, &[], &sampling).await.unwrap_err();
        crate::summarize::Summarizer::new(client, PROMPT.to_owned())
            .summarize(
                None,
                &[],
                4096,
                &crate::tokenizer::TokenCounter::new_with_backend(
                    crate::tokenizer::TokenizerBackend::Heuristic(
                        crate::tokenizer::HeuristicTokenizer::standard(),
                    ),
                ),
                &adamantine_core::files::NullFileSummaryLookup,
            )
            .await
            .unwrap_err();

        let logged = log.text();
        assert!(logged.contains("client.stream"), "{logged}");
        assert!(logged.contains("summarize.run"), "{logged}");
        assert!(logged.contains("API returned 500"), "{logged}");
        assert!(!logged.contains(PROMPT), "{logged}");
        assert!(user_text(&streamed).ends_with(&format!("cannot answer: {PROMPT}")));
    }

    fn test_client() -> reqwest::Client {
        crate::crypto_provider::install_default_crypto_provider();
        reqwest::Client::new()
    }

    #[test]
    fn empty_required_field_display_names_variant_and_field() {
        let err = AuthError::EmptyRequiredField {
            variant: AuthKind::Basic,
            field: "username",
        };
        assert_eq!(err.to_string(), "auth Basic: username is required");
    }

    #[test]
    fn auth_error_reports_no_source() {
        let inner = HeaderName::from_bytes(b"bad header").expect_err("space is invalid");
        let err = AuthError::InvalidHeaderName(inner);
        assert!(std::error::Error::source(&err).is_none());
    }

    #[test]
    fn invalid_header_name_display_wraps_source_message() {
        let inner = HeaderName::from_bytes(b"bad header").expect_err("space is invalid");
        let expected = format!("invalid header name: {inner}");
        let err = AuthError::InvalidHeaderName(inner);
        assert_eq!(err.to_string(), expected);
    }

    #[test]
    fn invalid_header_value_display_wraps_source_message() {
        let inner = HeaderValue::from_str("bad\nvalue").expect_err("newline is invalid");
        let expected = format!("invalid header value: {inner}");
        let err = AuthError::InvalidHeaderValue(inner);
        assert_eq!(err.to_string(), expected);
    }

    #[test]
    fn apply_none_adds_no_headers() {
        let client = test_client();
        let req = apply_auth(&Auth::None, client.post("http://example.com/"))
            .unwrap()
            .build()
            .unwrap();
        assert!(req.headers().get(reqwest::header::AUTHORIZATION).is_none());
        assert_eq!(req.url().query(), None);
    }

    #[test]
    fn apply_basic_sets_authorization_basic() {
        let client = test_client();
        let auth = Auth::Basic {
            username: "user".into(),
            password: "pass".into(),
        };
        let req = apply_auth(&auth, client.post("http://example.com/"))
            .unwrap()
            .build()
            .unwrap();
        let header = req.headers().get(reqwest::header::AUTHORIZATION).unwrap();
        assert_eq!(header.to_str().unwrap(), "Basic dXNlcjpwYXNz");
    }

    #[test]
    fn apply_bearer_sets_authorization_bearer() {
        let client = test_client();
        let auth = Auth::Bearer {
            token: "sk-abc".into(),
        };
        let req = apply_auth(&auth, client.post("http://example.com/"))
            .unwrap()
            .build()
            .unwrap();
        let header = req.headers().get(reqwest::header::AUTHORIZATION).unwrap();
        assert_eq!(header.to_str().unwrap(), "Bearer sk-abc");
    }

    #[test]
    fn apply_header_sets_custom_header() {
        let client = test_client();
        let auth = Auth::Header {
            name: "X-Api-Key".into(),
            value: "abc".into(),
        };
        let req = apply_auth(&auth, client.post("http://example.com/"))
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(
            req.headers().get("x-api-key").unwrap().to_str().unwrap(),
            "abc"
        );
    }

    #[test]
    fn apply_header_invalid_name_returns_error() {
        let client = test_client();
        let auth = Auth::Header {
            name: "bad name".into(),
            value: "v".into(),
        };
        assert!(apply_auth(&auth, client.post("http://example.com/")).is_err());
    }

    #[test]
    fn apply_query_appends_url_encoded_pair() {
        let client = test_client();
        let auth = Auth::Query {
            name: "api key".into(),
            value: "a/b c".into(),
        };
        let req = apply_auth(&auth, client.post("http://example.com/foo"))
            .unwrap()
            .build()
            .unwrap();
        let query = req.url().query().unwrap();
        assert!(
            query.contains("api+key=a%2Fb+c") || query.contains("api%20key=a%2Fb%20c"),
            "unexpected query encoding: {query}"
        );
    }

    #[test]
    fn apply_query_preserves_existing_query_params() {
        let client = test_client();
        let auth = Auth::Query {
            name: "k".into(),
            value: "v".into(),
        };
        let req = apply_auth(&auth, client.post("http://example.com/?existing=1"))
            .unwrap()
            .build()
            .unwrap();
        let query = req.url().query().unwrap();
        assert!(query.contains("existing=1"));
        assert!(query.contains("k=v"));
    }

    #[test]
    fn validate_none_always_ok() {
        assert!(validate_auth(&Auth::None).is_ok());
    }

    #[test]
    fn validate_basic_requires_both_fields() {
        assert!(
            validate_auth(&Auth::Basic {
                username: String::new(),
                password: "p".into()
            })
            .is_err()
        );
        assert!(
            validate_auth(&Auth::Basic {
                username: "u".into(),
                password: String::new()
            })
            .is_err()
        );
        assert!(
            validate_auth(&Auth::Basic {
                username: "u".into(),
                password: "p".into()
            })
            .is_ok()
        );
    }

    #[test]
    fn validate_bearer_requires_token() {
        assert!(
            validate_auth(&Auth::Bearer {
                token: String::new()
            })
            .is_err()
        );
        assert!(validate_auth(&Auth::Bearer { token: "t".into() }).is_ok());
    }

    #[test]
    fn validate_header_requires_both_fields_and_valid_header_name() {
        assert!(
            validate_auth(&Auth::Header {
                name: String::new(),
                value: "v".into()
            })
            .is_err()
        );
        assert!(
            validate_auth(&Auth::Header {
                name: "X-Key".into(),
                value: String::new()
            })
            .is_err()
        );
        assert!(
            validate_auth(&Auth::Header {
                name: "X Key".into(),
                value: "v".into()
            })
            .is_err(),
            "spaces are invalid header chars"
        );
        assert!(
            validate_auth(&Auth::Header {
                name: "X-Key".into(),
                value: "v".into()
            })
            .is_ok()
        );
    }

    #[test]
    fn validate_query_requires_both_fields() {
        assert!(
            validate_auth(&Auth::Query {
                name: String::new(),
                value: "v".into()
            })
            .is_err()
        );
        assert!(
            validate_auth(&Auth::Query {
                name: "k".into(),
                value: String::new()
            })
            .is_err()
        );
        assert!(
            validate_auth(&Auth::Query {
                name: "k".into(),
                value: "v".into()
            })
            .is_ok()
        );
    }

    /// Closed port + Auth::Query must never leak the secret via error Display or Debug.
    #[tokio::test]
    async fn query_auth_secret_absent_from_connection_errors() {
        const SECRET: &str = "ADAMANTINE_SECRET_TOKEN_123";
        let auth = Auth::Query {
            name: "api_key".into(),
            value: SECRET.into(),
        };
        // Port 9 is conventionally closed / discard; connection fails quickly.
        let client = ApiClient::new("http://127.0.0.1:9/v1", false, auth);
        let sampling = SamplingParams::default();
        let shown = |error: &ApiError| format!("{}\n{error:?}", error_chain(error));

        let fetch_err = shown(&client.fetch_model_name().await.unwrap_err());
        assert!(
            !fetch_err.contains(SECRET),
            "fetch_model_name leaked secret: {fetch_err}"
        );

        let complete_err = shown(&client.complete("hi", &[], &sampling).await.unwrap_err());
        assert!(
            !complete_err.contains(SECRET),
            "complete leaked secret: {complete_err}"
        );

        let mut sink = Vec::new();
        let stream_err = shown(
            &client
                .stream_completion("hi", &[], &sampling, &mut sink)
                .await
                .unwrap_err(),
        );
        assert!(
            !stream_err.contains(SECRET),
            "stream_completion leaked secret: {stream_err}"
        );
    }

    #[tokio::test]
    async fn a_refused_connection_says_why_and_hides_the_urls_secrets() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        // reqwest moves userinfo into a header before it sends, so the query is what reaches the
        // error. The `)` would end a URL found by scanning text.
        let client = ApiClient::new(
            &format!("http://someone:pass)word@{address}/v1"),
            false,
            Auth::Query {
                name: "api_key".into(),
                value: "query)secret".into(),
            },
        );

        let error = client
            .complete("hi", &[], &SamplingParams::default())
            .await
            .unwrap_err();

        let chain = error_chain(&error);
        assert_eq!(error.to_string(), "HTTP request failed");
        assert!(chain.to_lowercase().contains("refused"), "{chain}");
        assert!(chain.contains("api_key=REDACTED"), "{chain}");
        for secret in ["pass)word", "pass%29word", "query)secret", "query%29secret"] {
            assert!(!chain.contains(secret), "{chain}");
            assert!(!format!("{error:?}").contains(secret), "{error:?}");
        }
    }
}
