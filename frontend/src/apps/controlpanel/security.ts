// Control Panel → Security: live hardening checklist and auth hardening settings.

import { apiErrorMessage } from "../../core/api";
import { badge, card } from "../../core/components";
import { h } from "../../core/dom";
import { formField, withButtonBusy } from "../../core/forms";
import { pageIntro, type TabRenderContext } from "./common";

interface SecuritySettings {
  sessionIdleTimeoutMins: number;
  maxSessionsPerUser: number;
  loginLockoutThreshold: number;
  ipAllowlist: string[];
}

interface SecurityCheck {
  id: string;
  label: string;
  ok: boolean;
  detail: string;
}

interface SecurityResponse {
  settings: SecuritySettings;
  clientIp: string;
  activeSessions: number;
  enrolledNodes: number;
  checks: SecurityCheck[];
}

export async function renderSecurityTab(tab: TabRenderContext): Promise<() => void> {
  const { ctx, host, actions } = tab;
  host.replaceChildren();
  actions.replaceChildren();

  const data = await ctx.api.get<SecurityResponse>("/api/system/security");

  const intro = pageIntro(
    "Security & Hardening",
    "Live posture checklist computed from server state, plus runtime session, lockout, and IP allowlist controls.",
  );

  const checkRows = data.checks.map((c) =>
    h(
      "div",
      { class: `component-row component-${c.ok ? "ok" : "warning"}` },
      h("span", { class: "component-dot", ariaHidden: true }),
      h(
        "div",
        { class: "component-main" },
        h("div", { class: "component-name" }, c.label),
        h("div", { class: "component-detail small muted" }, c.detail),
      ),
      badge(c.ok ? "ok" : "attention", c.ok ? "ok" : "warn"),
    ),
  );

  const postureCard = card({
    title: "Live security posture",
    subtitle: `Active sessions: ${data.activeSessions} · Enrolled nodes: ${data.enrolledNodes} · Your IP: ${data.clientIp}`,
    children: [h("div", { class: "component-list" }, ...checkRows)],
  });

  const idleInput = h("input", {
    class: "input",
    type: "number",
    min: "0",
    max: "43200",
    value: String(data.settings.sessionIdleTimeoutMins),
  });
  const maxSessInput = h("input", {
    class: "input",
    type: "number",
    min: "0",
    max: "100",
    value: String(data.settings.maxSessionsPerUser),
  });
  const lockoutInput = h("input", {
    class: "input",
    type: "number",
    min: "1",
    max: "50",
    value: String(data.settings.loginLockoutThreshold),
  });
  const allowlistInput = h("textarea", {
    class: "textarea",
    rows: 4,
    placeholder: "One CIDR or IP per line (e.g. 10.252.244.0/24). Leave empty to allow all IPs.",
  });
  allowlistInput.value = (data.settings.ipAllowlist ?? []).join("\n");

  const saveBtn = h("button", { class: "btn btn-primary", type: "submit" }, "Save security settings");
  const form = h(
    "form",
    {
      class: "cp-form",
      onSubmit: async (ev: Event) => {
        ev.preventDefault();
        const ipAllowlist = allowlistInput.value
          .split(/\r?\n|,/)
          .map((s) => s.trim())
          .filter(Boolean);
        const payload: SecuritySettings = {
          sessionIdleTimeoutMins: Number(idleInput.value) || 0,
          maxSessionsPerUser: Number(maxSessInput.value) || 0,
          loginLockoutThreshold: Number(lockoutInput.value) || 5,
          ipAllowlist,
        };
        await withButtonBusy(saveBtn, "Saving…", async () => {
          try {
            const res = await ctx.api.put<{ settings: SecuritySettings }>("/api/system/security", payload);
            allowlistInput.value = (res.settings.ipAllowlist ?? []).join("\n");
            ctx.toast.show("Security settings saved", { kind: "success" });
          } catch (err) {
            ctx.toast.show(apiErrorMessage(err), { kind: "error" });
          }
        });
      },
    },
    h(
      "div",
      { class: "cp-grid-2" },
      formField({
        label: "Session idle timeout (minutes)",
        control: idleInput,
        hint: "0 = use session TTL. Revokes idle sessions after N minutes.",
      }).el,
      formField({
        label: "Max concurrent sessions per user",
        control: maxSessInput,
        hint: "0 = unlimited. Oldest sessions are revoked on new login.",
      }).el,
      formField({
        label: "Login lockout threshold",
        control: lockoutInput,
        hint: "Failed password attempts before 15-minute account lock (1–50).",
      }).el,
    ),
    formField({
      label: "IP allowlist (CIDRs or IPs)",
      control: allowlistInput,
      hint: `Your current IP is ${data.clientIp}. Saving a rule that excludes your current IP is rejected.`,
    }).el,
    h("div", { class: "cp-form-actions" }, saveBtn),
  );

  const settingsCard = card({
    title: "Auth hardening settings",
    children: [form],
  });

  host.append(intro, postureCard, settingsCard);
  return () => {};
}
