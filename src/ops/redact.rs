//! Secret & credential redaction for node outputs, config reads, and audit summaries.
//!
//! Covers PEM private keys, Bearer/JWT/API tokens, AWS/GitHub/Slack/OpenAI/DeepSeek keys,
//! URL basic-auth credentials, and `.env`/TOML/JSON/INI password/secret/token fields.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::Value;

use crate::ops::wss::ActionResultPayload;

const SENSITIVE_KEYS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "api_key",
    "apikey",
    "access_token",
    "refresh_token",
    "private_key",
    "client_secret",
    "auth_token",
    "session_secret",
    "signing_key",
    "database_url",
    "connection_string",
    "dsn",
    "token",
];

pub fn redact_str(input: &str) -> String {
    let s = redact_pem_blocks(input);
    let s = redact_url_credentials(&s);
    let s = redact_prefixed_tokens(&s);
    let s = redact_jwts(&s);
    let s = redact_htpasswd_lines(&s);
    let s = redact_bearer_headers(&s);
    let s = redact_base64_secrets(&s);
    let s = redact_hex_secrets(&s);
    redact_kv_lines(&s)
}

fn redact_htpasswd_lines(input: &str) -> String {
    let mut out = Vec::new();
    for line in input.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        let nl = &line[trimmed.len()..];
        if let Some((user, rest)) = trimmed.split_once(':') {
            let r = rest.trim();
            if !user.is_empty()
                && !user.contains(' ')
                && (r.starts_with("$apr1$")
                    || r.starts_with("$2y$")
                    || r.starts_with("$2b$")
                    || r.starts_with("$2a$")
                    || r.starts_with("{SHA}"))
            {
                out.push(format!("{user}:[REDACTED_HTPASSWD]{nl}"));
                continue;
            }
        }
        out.push(line.to_string());
    }
    out.concat()
}

fn redact_hex_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let rem = &input[i..];
        let hex_len = rem.bytes().take_while(|b| b.is_ascii_hexdigit()).count();
        if hex_len >= 32 && hex_len.is_multiple_of(2) {
            let cand = &rem[..hex_len];
            if let Ok(decoded) = hex::decode(cand) {
                if let Ok(text) = std::str::from_utf8(&decoded) {
                    if text.contains("sk-")
                        || text.contains("ghp_")
                        || text.contains("AKIA")
                        || text.contains("PRIVATE KEY")
                        || text.to_ascii_lowercase().contains("password=")
                    {
                        out.push_str("[REDACTED_HEX_SECRET]");
                        i += hex_len;
                        continue;
                    }
                }
            }
        }
        if hex_len > 0 {
            out.push_str(&rem[..hex_len]);
            i += hex_len;
        } else {
            let ch = rem.chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn redact_base64_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let rem = &input[i..];
        let body_len = rem
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'+' || *b == b'/')
            .count();
        if body_len >= 22 {
            let pad_len = rem[body_len..]
                .bytes()
                .take(2)
                .take_while(|b| *b == b'=')
                .count();
            let tok_len = body_len + pad_len;
            if tok_len >= 24 && tok_len.is_multiple_of(4) {
                let cand = &rem[..tok_len];
                if let Ok(decoded) = B64.decode(cand.as_bytes()) {
                    if let Ok(text) = std::str::from_utf8(&decoded) {
                        if text.contains("sk-")
                            || text.contains("ghp_")
                            || text.contains("AKIA")
                            || text.contains("PRIVATE KEY")
                            || text.to_ascii_lowercase().contains("password=")
                        {
                            out.push_str("[REDACTED_B64_SECRET]");
                            i += tok_len;
                            continue;
                        }
                    }
                }
            }
        }
        if body_len > 0 {
            out.push_str(&rem[..body_len]);
            i += body_len;
        } else {
            let ch = rem.chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

pub fn redact_value(val: &Value) -> Value {
    match val {
        Value::String(s) => Value::String(redact_str(s)),
        Value::Array(arr) => Value::Array(arr.iter().map(redact_value).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                if is_sensitive_key(k) {
                    out.insert(k.clone(), Value::String("[REDACTED]".into()));
                } else {
                    out.insert(k.clone(), redact_value(v));
                }
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

pub fn redact_action_result(res: &mut ActionResultPayload) {
    if let Some(ref mut s) = res.stdout {
        *s = redact_str(s);
    }
    if let Some(ref mut s) = res.stderr {
        *s = redact_str(s);
    }
    if let Some(ref mut s) = res.error {
        *s = redact_str(s);
    }
    if let Some(ref mut d) = res.data {
        *d = redact_value(d);
    }
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .to_ascii_lowercase();
    SENSITIVE_KEYS.iter().any(|k| lower.contains(k))
}

fn redact_pem_blocks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("-----BEGIN ") {
        out.push_str(&rest[..start]);
        let after_begin = &rest[start..];
        if let Some(line_end) = after_begin.find('\n') {
            let header = &after_begin[..line_end];
            if header.contains("PRIVATE KEY") {
                if let Some(end_idx) = after_begin.find("-----END ") {
                    let tail = &after_begin[end_idx..];
                    let skip = tail
                        .find("-----")
                        .and_then(|_| tail[9..].find("-----").map(|x| end_idx + 9 + x + 5));
                    out.push_str("[REDACTED_PRIVATE_KEY]");
                    if let Some(end_total) = skip {
                        rest = &after_begin[end_total..];
                        continue;
                    }
                    rest = "";
                    break;
                }
            }
        }
        out.push_str("-----BEGIN ");
        rest = &rest[start + 11..];
    }
    out.push_str(rest);
    out
}

fn redact_url_credentials(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let bytes = input.as_bytes();
    while i < bytes.len() {
        if let Some(pos) = input[i..].find("://") {
            let scheme_end = i + pos + 3;
            out.push_str(&input[i..scheme_end]);
            let rest = &input[scheme_end..];
            let boundary = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';'))
                .unwrap_or(rest.len());
            let authority_and_path = &rest[..boundary];
            let host_part_end = authority_and_path
                .find('/')
                .unwrap_or(authority_and_path.len());
            let authority = &authority_and_path[..host_part_end];
            if let Some(at_pos) = authority.rfind('@') {
                let userinfo = &authority[..at_pos];
                if let Some(colon_pos) = userinfo.find(':') {
                    out.push_str(&userinfo[..colon_pos + 1]);
                    out.push_str("[REDACTED]");
                    out.push_str(&authority_and_path[at_pos..]);
                    i = scheme_end + boundary;
                    continue;
                }
            }
            i = scheme_end;
        } else {
            out.push_str(&input[i..]);
            break;
        }
    }
    out
}

fn redact_prefixed_tokens(input: &str) -> String {
    const PREFIXES: &[&str] = &[
        "sk-",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "AKIA",
        "enr_",
    ];
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let rem = &input[i..];
        let matched = PREFIXES.iter().find(|p| rem.starts_with(**p));
        if let Some(prefix) = matched {
            let prev_ok = i == 0
                || !input[..i]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            if prev_ok {
                let tok_len = rem
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
                    .count();
                let min_len = if *prefix == "AKIA" {
                    20
                } else {
                    prefix.len() + 12
                };
                if tok_len >= min_len {
                    out.push_str("[REDACTED_TOKEN]");
                    i += tok_len;
                    continue;
                }
            }
        }
        let ch = rem.chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_jwts(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let rem = &input[i..];
        if rem.starts_with("eyJ") {
            let tok_len = rem
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-' || *b == b'.')
                .count();
            let candidate = &rem[..tok_len];
            let parts: Vec<&str> = candidate.split('.').collect();
            if parts.len() == 3 && parts.iter().all(|p| p.len() >= 8) {
                out.push_str("[REDACTED_JWT]");
                i += tok_len;
                continue;
            }
        }
        let ch = rem.chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_bearer_headers(input: &str) -> String {
    let mut lines = Vec::new();
    for line in input.split_inclusive('\n') {
        let lower = line.to_ascii_lowercase();
        if let Some(idx) = lower.find("authorization:") {
            let (head, _) = line.split_at(idx + "authorization:".len());
            let nl = if line.ends_with('\n') { "\n" } else { "" };
            lines.push(format!("{head} [REDACTED]{nl}"));
        } else if let Some(idx) = lower.find("bearer ") {
            let after = &line[idx + 7..];
            let tok_len = after
                .bytes()
                .take_while(|b| !b.is_ascii_whitespace() && *b != b'"' && *b != b'\'')
                .count();
            if tok_len >= 8 {
                let mut rebuilt = String::new();
                rebuilt.push_str(&line[..idx + 7]);
                rebuilt.push_str("[REDACTED]");
                rebuilt.push_str(&after[tok_len..]);
                lines.push(rebuilt);
            } else {
                lines.push(line.to_string());
            }
        } else {
            lines.push(line.to_string());
        }
    }
    lines.concat()
}

fn redact_kv_lines(input: &str) -> String {
    let mut out = Vec::new();
    for line in input.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        let nl = &line[trimmed.len()..];
        let sep_pos = trimmed.find(['=', ':']);
        if let Some(pos) = sep_pos {
            let key = &trimmed[..pos];
            let sep = &trimmed[pos..pos + 1];
            let val = trimmed[pos + 1..].trim();
            if is_sensitive_key(key) && !val.is_empty() && val != "[REDACTED]" {
                out.push(format!("{key}{sep} [REDACTED]{nl}"));
                continue;
            }
        }
        out.push(line.to_string());
    }
    out.concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn redacts_corpus_of_fake_secrets() {
        let corpus = concat!(
            "DEEPSEEK_API_KEY=sk-1234567890abcdef123456\n",
            "GH=ghp_1234567890abcdef1234567890abcd\n",
            "AWS=AKIAIOSFODNN7EXAMPLE\n",
            "DATABASE_URL=postgres://admin:supersecret99@db.internal:5432/prod\n",
            "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3OCJ9.sig123456789\n",
            "db_password: \"my-secret-pw\"\n",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nabcdef123456\n-----END OPENSSH PRIVATE KEY-----\n",
            "status=active\n"
        );
        let redacted = redact_str(corpus);
        assert!(!redacted.contains("sk-1234567890"));
        assert!(!redacted.contains("ghp_1234567890"));
        assert!(!redacted.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(!redacted.contains("supersecret99"));
        assert!(!redacted.contains("eyJhbGci"));
        assert!(!redacted.contains("my-secret-pw"));
        assert!(!redacted.contains("abcdef123456"));
        assert!(redacted.contains("status=active"));
        assert!(redacted.contains("[REDACTED_PRIVATE_KEY]"));

        let json_val = json!({
            "unit": "nginx.service",
            "password": "secret-value",
            "nested": {
                "token": "enr_0123456789abcdef0123456789abcdef"
            }
        });
        let rj = redact_value(&json_val);
        assert_eq!(rj["unit"], "nginx.service");
        assert_eq!(rj["password"], "[REDACTED]");
        assert_eq!(rj["nested"]["token"], "[REDACTED]");
    }

    #[test]
    fn redaction_sweep_extended_corpus_zero_misses() {
        let hex_sk = hex::encode("sk-1234567890abcdef123456");
        let b64_sk = B64.encode("sk-1234567890abcdef123456");
        let b64_pem = B64.encode("-----BEGIN PRIVATE KEY-----\nabcdef");
        let cases: &[(&str, &str)] = &[
            (
                "jwt",
                "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3OCJ9.sig123456789",
            ),
            (
                "pem_rsa",
                "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQ\n-----END RSA PRIVATE KEY-----",
            ),
            (
                "pem_ec",
                "-----BEGIN EC PRIVATE KEY-----\nMHcCAQEEIP\n-----END EC PRIVATE KEY-----",
            ),
            ("aws", "AKIAIOSFODNN7EXAMPLE"),
            (
                "db_url_pg",
                "postgres://svc:TopSecretPass99@10.0.0.5:5432/app",
            ),
            ("db_url_redis", "redis://:RedisSecret88@127.0.0.1:6379/0"),
            ("dotenv", "JWT_SECRET=super-jwt-secret-value-123"),
            ("htpasswd_apr1", "opsadmin:$apr1$xyz12345$hashedvaluehere"),
            (
                "htpasswd_bcrypt",
                "opsadmin:$2y$10$abcdefghijklmnopqrstuuABCDEFGHIJKLMNOPQRSTUVWXYZ012",
            ),
            ("htpasswd_sha", "opsadmin:{SHA}W6ph5Mm5Pz8GgiULbPgzG37mj9g="),
            ("b64_secret", &b64_sk),
            ("b64_pem", &b64_pem),
            ("hex_secret", &hex_sk),
            ("yaml_secret", "api_key: my-yaml-secret-key-999"),
        ];

        let mut misses = Vec::new();
        for (label, sample) in cases {
            let out = redact_str(sample);
            if out.contains("TopSecretPass99")
                || out.contains("RedisSecret88")
                || out.contains("super-jwt-secret-value-123")
                || out.contains("hashedvaluehere")
                || out.contains("W6ph5Mm5Pz8GgiULbPgzG37mj9g=")
                || out.contains("my-yaml-secret-key-999")
                || out == *sample
            {
                misses.push(*label);
            }
        }
        assert!(misses.is_empty(), "redaction misses: {misses:?}");
    }
}
