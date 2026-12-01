//! Versioned system prompt loader recorded on every `ops_runs` row.

pub const PROMPT_VERSION: &str = "v1";
pub const SYSTEM_PROMPT_V1: &str = include_str!("../../prompts/ops-agent-v1.md");

pub fn render_run_prompt(node_id: &str, node_label: &str, user_prompt: &str) -> String {
    format!(
        "{SYSTEM_PROMPT_V1}\n\n## Target Node\n- node_id: {node_id}\n- label: {node_label}\n\n## Operator Request\n{user_prompt}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_v1_contains_untrusted_boundary_rule() {
        assert!(SYSTEM_PROMPT_V1.contains("UNTRUSTED_NODE_OUTPUT"));
        let rendered = render_run_prompt("node_1", "web-01", "Check nginx");
        assert!(rendered.contains("node_1"));
        assert!(rendered.contains("Check nginx"));
    }
}
