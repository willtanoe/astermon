//! Secret & credential redaction for node outputs, config reads, and audit summaries.

pub use astermon_proto::redact::{redact_str, redact_value};

use crate::ops::wss::ActionResultPayload;

pub fn redact_action_result(res: &mut ActionResultPayload) {
    if let Some(s) = res.stdout.as_mut() {
        *s = redact_str(s);
    }
    if let Some(s) = res.stderr.as_mut() {
        *s = redact_str(s);
    }
    if let Some(s) = res.error.as_mut() {
        *s = redact_str(s);
    }
    if let Some(d) = res.data.as_mut() {
        redact_value(d);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD as B64, Engine};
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
