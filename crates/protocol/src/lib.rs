//! HTTP protocol layer for Adamantine Chat: the llama.cpp API client, tokenizer, and
//! summarization orchestration.

pub mod client;
pub mod crypto_provider;
pub mod error;
pub mod redact;
pub mod summarize;
pub mod tokenizer;

pub use error::ApiError;
