// Control Panel: profile, appearance, users, shared folders, storage, mail, components, update, settings.
// Every value comes from the live API; unavailable endpoints render an explicit
// "not available yet" state instead of placeholder numbers.

import type { AppContext, AppDefinition } from "../../core/app";
import { h } from "../../core/dom";
import { iconSvg } from "../../core/icons";
import { errorMessage } from "../../core/ui";
import type { TabRenderer } from "./common";
import { renderAlertsTab } from "./alerts";
import { renderAppearanceTab } from "./appearance";
import { renderComponentsTab } from "./components";
import { renderProfileTab } from "./profile";
import { renderSecurityTab } from "./security";
import { renderSettingsTab } from "./settings";
import { renderUsersTab } from "./users";
import { logsApp } from "../logs";

interface TabDefinition {
  id: string;
  label: string;
  userLabel?: string;
  icon: string;
  adminOnly: boolean;
  render: TabRenderer;
}

const TABS: TabDefinition[] = [
  { id: "profile", label: "Profile", icon: "user", adminOnly: false, render: renderProfileTab },
  { id: "appearance", label: "Appearance", icon: "wallpaper", adminOnly: false, render: renderAppearanceTab },
  { id: "users", label: "Users & Groups", userLabel: "My Groups", icon: "users", adminOnly: false, render: renderUsersTab },
  { id: "components", label: "Components", icon: "activity", adminOnly: false, render: renderComponentsTab },
  { id: "alerts", label: "Alerts", icon: "bell", adminOnly: true, render: renderAlertsTab },
  { id: "security", label: "Security", icon: "lock", adminOnly: true, render: renderSecurityTab },
  { id: "settings", label: "Settings", icon: "settings", adminOnly: true, render: renderSettingsTab },
  {
    id: "logs",
    label: "Hub Logs",
    icon: "logs",
    adminOnly: true,
    render: async ({ ctx, host }) => {
      const sub = await logsApp.mount({ ...ctx, root: host });
      return () => {
        if (sub && typeof sub.destroy === "function") sub.destroy();
      };
    },
  },
];

export const controlPanelApp: AppDefinition = {
  id: "controlpanel",
  name: "Control Panel",
  icon: "control",
  description: "Profile, users, groups, appearance and system settings",
  singleton: true,
  defaultSize: { w: 1060, h: 700 },
  minSize: { w: 420, h: 380 },
  mount(ctx) {
    return mountControlPanel(ctx);
  },
};

async function mountControlPanel(ctx: AppContext): Promise<void> {
  const params = (ctx.params ?? {}) as { tab?: string; section?: string };
  const isAdmin = ctx.store.isAdmin();
  const tabs = TABS.filter((tab) => !tab.adminOnly || isAdmin);
  let active =
    tabs.find((tab) => tab.id === (params.tab || params.section))?.id ?? "profile";
  let cleanup: (() => void) | void;
  let renderToken = 0;

  ctx.root.classList.add("app-controlpanel");
  ctx.setTitle("Control Panel");

  const nav = h("nav", { class: "cp-nav", role: "tablist", ariaLabel: "Control Panel sections" });
  const navList = h("div", { class: "cp-nav-list" });
  nav.appendChild(navList);
  if (!isAdmin) {
    nav.appendChild(
      h(
        "div",
        { class: "cp-nav-note small faint" },
        "System settings and updates require an administrator.",
      ),
    );
  }

  const headerTitle = h("h2", { class: "cp-header-title" });
  const headerDetail = h("div", { class: "cp-header-detail small muted" });
  const headerActions = h("div", { class: "cp-header-actions" });
  const content = h("div", { class: "cp-content", role: "tabpanel" });
  const header = h("header", { class: "cp-header" }, h("div", { class: "cp-header-text" }, headerTitle, headerDetail), headerActions);
  const main = h("div", { class: "cp-main" }, header, content);
  ctx.root.append(nav, main);

  const renderNav = (): void => {
    navList.replaceChildren();
    for (const [index, tab] of tabs.entries()) {
      const activeTab = tab.id === active;
      const label = !isAdmin && tab.userLabel ? tab.userLabel : tab.label;
      const button = h(
        "button",
        {
          class: `cp-nav-item${activeTab ? " is-active" : ""}`,
          type: "button",
          // Tooltip for the narrow-window icon rail (the label stays the accessible name).
          title: label,
          role: "tab",
          ariaSelected: activeTab,
          tabIndex: activeTab ? 0 : -1,
          onClick: () => selectTab(tab.id),
          onKeyDown: (event) => {
            if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
            event.preventDefault();
            const next = tabs[(index + (event.key === "ArrowDown" ? 1 : -1) + tabs.length) % tabs.length];
            if (!next) return;
            selectTab(next.id);
            window.setTimeout(() => {
              navList.children[tabs.indexOf(next)]?.querySelector<HTMLElement>(".cp-nav-item")?.focus();
            }, 0);
          },
        },
        h("span", { class: "cp-nav-icon" }, iconSvg(tab.icon, 17)),
        h("span", { class: "cp-nav-label" }, label),
      );
      navList.appendChild(button);
    }
  };

  const setHeader = (title: string, detail: string): void => {
    headerTitle.textContent = title;
    headerDetail.textContent = detail;
    ctx.setTitle(`Control Panel — ${title}`);
  };

  async function selectTab(tabId: string): Promise<void> {
    const tab = tabs.find((candidate) => candidate.id === tabId);
    if (!tab) return;
    const label = !isAdmin && tab.userLabel ? tab.userLabel : tab.label;
    active = tab.id;
    ctx.saveState({ tab: tab.id });
    renderNav();
    setHeader(label, tabDescription(tab.id, isAdmin));
    headerActions.replaceChildren();
    content.replaceChildren();
    cleanup?.();
    cleanup = undefined;
    const token = ++renderToken;
    const loading = h("div", { class: "cp-loading", role: "status" }, h("span", { class: "spinner" }), h("span", { class: "muted" }, "Loading…"));
    content.appendChild(loading);
    try {
      const result = await tab.render({ ctx, host: content, actions: headerActions, section: params.section });
      if (token !== renderToken) {
        // A newer tab render superseded this one; discard its cleanup.
        if (typeof result === "function") result();
        return;
      }
      cleanup = result;
    } catch (error) {
      if (token !== renderToken) return;
      content.replaceChildren(
        h(
          "div",
          { class: "error-state" },
          h("div", { class: "error-title" }, `Could not load ${tab.label}`),
          h("div", { class: "error-detail" }, errorMessage(error)),
          h("button", { class: "btn btn-sm", type: "button", onClick: () => void selectTab(tab.id) }, "Retry"),
        ),
      );
    }
  }

  renderNav();
  // The same window on another page (tab, device) switched tabs.
  ctx.onPlace((next) => {
    const tab = (next ?? {}) as { tab?: unknown };
    if (typeof tab.tab === "string" && tab.tab !== active) void selectTab(tab.tab);
  });
  ctx.onReopen((next) => {
    const p = (next ?? {}) as { tab?: unknown; section?: unknown };
    const target = typeof p.tab === "string" ? p.tab : typeof p.section === "string" ? p.section : "";
    if (target && tabs.some((t) => t.id === target) && target !== active) {
      void selectTab(target);
    }
  });
  await selectTab(active);

  ctx.onDispose(() => {
    cleanup?.();
    cleanup = undefined;
  });
}

function tabDescription(tabId: string, isAdmin: boolean): string {
  switch (tabId) {
    case "profile":
      return "Your account, password, appearance and active sessions";
    case "appearance":
      return "Theme, wallpaper, desktop layout and pinned apps";
    case "users":
      return isAdmin
        ? "Accounts, groups, quotas, sign-in activity and access rules"
        : "Your group memberships and effective application access (read-only)";
    case "components":
      return isAdmin
        ? "System health, host resources and database"
        : "System status and basic server information (read-only)";
    case "updates":
      return isAdmin
        ? "Hub release status, node self-updates, compatibility checks and canary rollout"
        : "Hub release and node update status (read-only)";
    case "settings":
      return "Server-wide preferences and read-only configuration";
    default:
      return "";
  }
}
