//! Versioned system prompt loader recorded on every `ops_runs` row.

pub const PROMPT_VERSION: &str = "v1";
pub const SYSTEM_PROMPT_V1: &str = include_str!("../../prompts/ops-agent-v1.md");

pub fn render_run_prompt(node_id: &str, node_label: &str, user_prompt: &str) -> String {
    render_scoped_run_prompt(
        &[(node_id.to_string(), node_label.to_string())],
        user_prompt,
    )
}

pub fn render_scoped_run_prompt(nodes: &[(String, String)], user_prompt: &str) -> String {
    let mut scope_lines = String::new();
    for (id, label) in nodes {
        scope_lines.push_str(&format!("- node_id: {id} (label: {label})\n"));
    }
    let multi_note = if nodes.len() > 1 {
        "\nPass `node_id` in each tool call to specify which node in scope to target.\n"
    } else {
        ""
    };
    format!(
        "{SYSTEM_PROMPT_V1}\n\n## Target Node Scope\n{scope_lines}{multi_note}\n## Operator Request\n{user_prompt}"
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
