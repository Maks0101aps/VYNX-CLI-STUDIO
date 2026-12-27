//! Lightweight external LSP (Language Server Protocol) detection and JSON-RPC framing.
//!
//! VYNX never bundles heavy language servers inside its binary. Instead, it detects
//! standard installed LSP servers (`rust-analyzer`, `typescript-language-server`,
//! `pyright-langserver`, `gopls`, `clangd`, `slint-lsp`, etc.) via `PATH`.
use std::path::PathBuf;

use serde_json::Value;
use vynx_core::editor::LanguageId;

/// Detection result for a language's external LSP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspStatus {
    pub language: LanguageId,
    pub server: Option<&'static str>,
    pub installed: bool,
    pub binary: Option<PathBuf>,
}

impl LspStatus {
    pub fn badge(&self) -> String {
        match (self.server, self.installed) {
            (Some(srv), true) => format!("LSP: {srv} ready"),
            (Some(srv), false) => format!("Local engine ({srv} not in PATH)"),
            (None, _) => "Local engine".to_string(),
        }
    }
}

/// Detect whether the standard external LSP server for `language` is installed in `PATH`.
pub fn detect_lsp(language: LanguageId) -> LspStatus {
    let Some((server, _args)) = language.lsp_server() else {
        return LspStatus {
            language,
            server: None,
            installed: false,
            binary: None,
        };
    };
    let binary = which::which(server).ok();
    LspStatus {
        language,
        server: Some(server),
        installed: binary.is_some(),
        binary,
    }
}

/// Encode a JSON-RPC 2.0 payload with standard LSP `Content-Length` header framing.
pub fn encode_lsp_message(payload: &Value) -> Vec<u8> {
    let body = serde_json::to_string(payload).unwrap_or_else(|_| "{}".to_string());
    format!("Content-Length: {}\r\n\r\n{}", body.len(), body).into_bytes()
}

/// Decode a single LSP-framed JSON-RPC 2.0 message from a byte buffer.
pub fn decode_lsp_message(raw: &[u8]) -> Option<Value> {
    let text = std::str::from_utf8(raw).ok()?;
    let (headers, body) = text.split_once("\r\n\r\n")?;
    let mut len: Option<usize> = None;
    for line in headers.lines() {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case("Content-Length")
        {
            len = v.trim().parse::<usize>().ok();
        }
    }
    let expected = len?;
    if body.len() < expected {
        return None;
    }
    serde_json::from_str(&body[..expected]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encodes_and_decodes_lsp_jsonrpc_frame() {
        let msg = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
        let wire = encode_lsp_message(&msg);
        let decoded = decode_lsp_message(&wire).unwrap();
        assert_eq!(decoded, msg);
    }
}
