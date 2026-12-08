import assert from "node:assert/strict";
import { runSuite } from "./harness.mjs";

// Settings security save must work repeatedly in one tab, and a stale CSRF
// token (for example after the hub restarts) must be refreshed and retried
// instead of surfacing a hard error to the operator.
export async function runSettingsSecuritySuite() {
  await runSuite("settings-security", { withNode: false, withLlm: false }, async ({
    page,
    waitForNamedState,
  }) => {
    await waitForNamedState(
      "overview loaded",
      () => Boolean(document.querySelector('[data-testid="fleet-overview"]')),
      { containerSelector: "body", timeoutMs: 8000 },
    );

    await page.evaluate(() => {
      window.location.hash = "#/settings/security";
    });
    await waitForNamedState(
      "security tab rendered",
      () => Boolean(document.querySelector(".app-controlpanel form.cp-form")),
      { containerSelector: ".app-controlpanel", timeoutMs: 8000 },
    );

    const lockout = page.locator(".app-controlpanel form.cp-form input[type='number']").last();
    const saveBtn = page.locator(".app-controlpanel form.cp-form button[type='submit']");

    const toastState = () =>
      Array.from(document.querySelectorAll(".toast")).map((t) => ({
        text: (t.textContent || "").trim(),
        kind: Array.from(t.classList).find((c) => c.startsWith("toast-") && c !== "toast-leaving") || "",
      }));

    const saveAndAwaitToast = async (value, label) => {
      await lockout.fill(String(value));
      await saveBtn.click();
      await waitForNamedState(
        `security save ${label} confirmed by a success toast`,
        () => {
          const toasts = Array.from(document.querySelectorAll(".toast"));
          const last = toasts[toasts.length - 1];
          if (!last) return false;
          const kind = Array.from(last.classList).find((c) => c.startsWith("toast-") && c !== "toast-leaving") || "";
          return kind === "toast-success" && (last.textContent || "").includes("Security settings saved");
        },
        { containerSelector: "body", timeoutMs: 8000 },
      );
      await page.waitForFunction(
        () => !document.querySelector(".app-controlpanel button[type='submit'][disabled]"),
        undefined,
        { timeout: 8000 },
      );
      const after = await page.evaluate(toastState);
      const errors = after.filter((t) => t.kind === "toast-error" || /session expired/i.test(t.text));
      assert.equal(errors.length, 0, `save ${label} must not show an error toast (${JSON.stringify(errors)})`);
    };

    // Two consecutive saves in the same tab exercise the "already logged in"
    // bootstrap path where the first save must not leave the token unset.
    await saveAndAwaitToast(7, "first");
    await saveAndAwaitToast(9, "second");

    const persisted = await page.evaluate(async () => {
      const res = await fetch("/api/system/security", { credentials: "same-origin" });
      const body = await res.json();
      return body?.settings?.loginLockoutThreshold ?? null;
    });
    assert.equal(persisted, 9, "second save must persist the new lockout threshold");

    // Simulate a restarted hub: the in-memory token is stale. Rewrite the
    // header on the first PUT only, so the client's own refresh-and-retry path
    // is what makes the save succeed.
    let staleInjected = 0;
    const staleHandler = async (route) => {
      if (route.request().method() !== "PUT" || staleInjected > 0) {
        await route.continue();
        return;
      }
      staleInjected += 1;
      await route.continue({ headers: { ...route.request().headers(), "x-csrf-token": "stale-token-for-e2e" } });
    };
    await page.route("**/api/system/security", staleHandler);
    try {
      await saveAndAwaitToast(6, "after stale token");
    } finally {
      await page.unroute("**/api/system/security", staleHandler);
    }
    assert.equal(staleInjected, 1, "the stale CSRF header must have been injected once");

    const finalValue = await page.evaluate(async () => {
      const res = await fetch("/api/system/security", { credentials: "same-origin" });
      const body = await res.json();
      return body?.settings?.loginLockoutThreshold ?? null;
    });
    assert.equal(finalValue, 6, "CSRF retry must persist the value instead of failing");

    const csrfToast = await page.evaluate(() =>
      Array.from(document.querySelectorAll(".toast, [role='alert']")).some((t) => /csrf/i.test(t.textContent || "")),
    );
    assert.equal(csrfToast, false, "CSRF failure must not reach the operator after a successful retry");
  });
}
