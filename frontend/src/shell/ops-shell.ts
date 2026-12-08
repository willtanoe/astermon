// Responsive Ops Shell + Hash Router (replaces floating windows & desktop metaphor).

import { allApps, findApp, isAppAllowed, permissionsSignature } from "../apps/registry";
import { fetchFleetSummaries, listApprovals, type FleetNodeSummary } from "../apps/ops/api";
import { ApiError } from "../core/api";
import type { AppContext, AppInstance, DesktopActions } from "../core/app";
import { clear, h } from "../core/dom";
import { relativeTime } from "../core/format";
import { iconSvg } from "../core/icons";
import { appIdToHash, parseHash, type ParsedRoute } from "../core/router";
import { setScope } from "../core/scope";
import { ToastCenter, type ToastKind } from "../core/toast";
import type { MeResponse } from "../core/types";
import { confirmDialog, modal, promptDialog } from "../core/ui";
import { showShortcutsDialog } from "./dialogs";
import type { DesktopController, SessionSnapshot, ShellDeps } from "./shared";

export interface OpsShellCallbacks {
  restore?: SessionSnapshot | null;
  solo?: string | null;
  onSignedOut: (notice?: string) => void;
  onSessionRevoked: (reason: string) => void;
}

interface NavEntry {
  id: string;
  label: string;
  hash: string;
  icon: string;
}

const PRIMARY_NAV: NavEntry[] = [
  { id: "overview", label: "Overview", hash: "#/overview", icon: "grid" },
  { id: "fleet", label: "Fleet", hash: "#/fleet", icon: "server" },
  { id: "monitor", label: "Monitor", hash: "#/monitor", icon: "activity" },
  { id: "agent", label: "Ops Agent", hash: "#/agent", icon: "bot" },
  { id: "approvals", label: "Approvals", hash: "#/approvals", icon: "check" },
  { id: "audit", label: "Audit", hash: "#/audit", icon: "shield" },
  { id: "hub", label: "Hub", hash: "#/hub", icon: "cpu" },
  { id: "controlpanel", label: "Settings", hash: "#/settings/profile", icon: "control" },
];

export function startOpsShell(
  deps: ShellDeps,
  me: MeResponse,
  callbacks: OpsShellCallbacks,
): DesktopController {
  const { api, store, events, root } = deps;
  let disposed = false;
  let currentUser: MeResponse = me;
  let currentPermsSig = permissionsSignature(me.permissions ?? null, me.user.role === "admin");
  let nodes: FleetNodeSummary[] = [];
  let pendingApprovalsCount = 0;
  let hubIssueCount = 0;
  let hubStatusText = "ok";
  let lastDataAt = Date.now();
  let mobileDrawerOpen = false;
  let agentDrawerOpen = false;

  store.patch({
    user: me.user,
    csrfToken: me.csrfToken,
    permissions: me.permissions ?? null,
    theme: store.get().theme,
  });
  document.documentElement.dataset.theme = store.get().theme === "dark" ? "dark" : "light";

  const toast = new ToastCenter(document.body);
  let activeAppId: string | null = null;
  let activeInstance: AppInstance | null = null;
  let activeCleanups: Array<() => void> = [];
  let activeReopen: ((params: unknown) => void) | null = null;
  let agentDrawerInstance: AppInstance | null = null;

  // Root shell layout
  clear(root);
  root.className = "ops-shell";

  const skipLink = h("a", { class: "skip-link", href: "#ops-main" }, "Skip to main content");

  // Top utility bar
  const menuBtn = h(
    "button",
    {
      type: "button",
      class: "btn btn-sm ops-menu-toggle",
      ariaLabel: "Toggle navigation menu",
      ariaExpanded: false,
      onClick: () => {
        mobileDrawerOpen = !mobileDrawerOpen;
        shellEl.classList.toggle("is-drawer-open", mobileDrawerOpen);
        menuBtn.setAttribute("aria-expanded", String(mobileDrawerOpen));
      },
    },
    "Menu",
  );

  const brandLink = h(
    "a",
    { class: "ops-brand", href: "#/overview" },
    h("strong", {}, store.get().siteName || "Astermon"),
  );

  const scopeBadge = h(
    "span",
    { class: "ops-pill ops-scope-badge", ariaLabel: "Route scope" },
    "Fleet",
  );

  const hubPill = h(
    "a",
    {
      class: "ops-hub-pill",
      href: "#/hub",
      ariaLabel: "Hub health status",
      dataset: { testid: "hub-health-pill" },
    },
    "Hub: ok",
  );
  const jumpBtn = h(
    "button",
    {
      type: "button",
      class: "btn btn-sm btn-icon ops-jump-btn",
      ariaLabel: "Quick jump to a view or node",
      title: "Jump to a view or node (Ctrl+K or /)",
      onClick: () => openQuickJump(),
    },
    iconSvg("search", 16),
  );

  const sseStatusEl = h(
    "span",
    { class: "ops-live-chip muted small", dataset: { testid: "live-indicator" } },
    "Connecting...",
  );
  const refreshBtn = h(
    "button",
    {
      type: "button",
      class: "btn btn-sm",
      ariaLabel: "Refresh telemetry",
      onClick: () => void refreshShellData(),
    },
    iconSvg("refresh", 15),
    h("span", { class: "ops-btn-label" }, "Refresh"),
  );

  const agentDrawerBtn = h(
    "button",
    {
      type: "button",
      class: "btn btn-sm ops-drawer-toggle",
      ariaExpanded: false,
      ariaLabel: "Open Ops Agent drawer",
      onClick: () => toggleAgentDrawer(),
    },
    iconSvg("bot", 15),
    h("span", { class: "ops-btn-label" }, "Ops Agent"),
  );

  // Account menu: one control that holds Profile and Sign out, plus the role.
  const accountName = h("span", { class: "ops-account-name" }, me.user.username);
  const accountRole = h(
    "span",
    { class: "ops-account-role" },
    me.user.role === "admin" ? "admin" : me.user.role,
  );
  const accountMenu = h("div", { class: "ops-account-menu hidden", role: "menu" });
  const profileItem = h(
    "button",
    {
      type: "button",
      class: "ops-account-item",
      role: "menuitem",
      onClick: () => {
        closeAccountMenu();
        navigate("#/settings/profile");
      },
    },
    iconSvg("user", 15),
    "Profile",
  );
  const signOutItem = h(
    "button",
    {
      type: "button",
      class: "ops-account-item",
      role: "menuitem",
      onClick: () => {
        closeAccountMenu();
        void handleSignOut();
      },
    },
    iconSvg("logout", 15),
    "Sign out",
  );
  accountMenu.append(
    h(
      "div",
      { class: "ops-account-head" },
      h("strong", {}, me.user.username),
      accountRole,
    ),
    profileItem,
    signOutItem,
  );
  const accountBtn = h(
    "button",
    {
      type: "button",
      class: "btn btn-sm ops-account-trigger",
      ariaExpanded: false,
      ariaLabel: "Account menu",
      onClick: (e: MouseEvent) => {
        e.stopPropagation();
        setAccountOpen(accountMenu.classList.contains("hidden"));
      },
    },
    h("span", { class: "ops-account-avatar", ariaHidden: true }, iconSvg("user", 14)),
    accountName,
    iconSvg("chevronDown", 14),
  );
  const accountWrap = h("div", { class: "ops-account" }, accountBtn, accountMenu);
  accountBtn.setAttribute("aria-haspopup", "menu");

  function setAccountOpen(open: boolean): void {
    accountMenu.classList.toggle("hidden", !open);
    accountBtn.setAttribute("aria-expanded", open ? "true" : "false");
    if (open) {
      document.addEventListener("click", onAccountDocClick);
      document.addEventListener("keydown", onAccountKey);
      (profileItem as HTMLButtonElement).focus();
    } else {
      document.removeEventListener("click", onAccountDocClick);
      document.removeEventListener("keydown", onAccountKey);
    }
  }
  function closeAccountMenu(): void {
    setAccountOpen(false);
  }
  function onAccountDocClick(e: MouseEvent): void {
    if (!accountWrap.contains(e.target as Node)) closeAccountMenu();
  }
  function onAccountKey(e: KeyboardEvent): void {
    if (e.key === "Escape") {
      closeAccountMenu();
      accountBtn.focus();
    }
  }

  const topbar = h(
    "header",
    { class: "ops-topbar", role: "banner" },
    h(
      "div",
      { class: "ops-topbar-left" },
      menuBtn,
      brandLink,
      h("div", { class: "ops-topbar-scope" }, scopeBadge, hubPill),
    ),
    h(
      "div",
      { class: "ops-topbar-right" },
      jumpBtn,
      sseStatusEl,
      refreshBtn,
      agentDrawerBtn,
      accountWrap,
    ),
  );

  const railNav = h("nav", { class: "ops-rail", ariaLabel: "Primary navigation" });
  const mainEl = h("main", { id: "ops-main", class: "ops-workspace", tabIndex: -1 });
  const workspaceHost = h("div", { class: "ops-workspace-host" });
  mainEl.appendChild(workspaceHost);

  const agentDrawer = h("aside", {
    class: "ops-agent-drawer hidden",
    ariaLabel: "Ops Agent side drawer",
  });
  const agentDrawerHeader = h(
    "div",
    { class: "ops-drawer-head" },
    h("strong", {}, "Ops Agent"),
    h(
      "button",
      {
        type: "button",
        class: "btn btn-sm",
        ariaLabel: "Close Ops Agent drawer",
        onClick: () => toggleAgentDrawer(false),
      },
      "Close",
    ),
  );
  const agentDrawerBody = h("div", { class: "ops-drawer-body" });
  agentDrawer.append(agentDrawerHeader, agentDrawerBody);

  const bottomNav = h("nav", { class: "ops-bottom-nav", ariaLabel: "Mobile quick navigation" });

  const bodyWrap = h("div", { class: "ops-shell-body" }, railNav, mainEl, agentDrawer);
  const shellEl = h("div", { class: "ops-shell-frame" }, skipLink, topbar, bodyWrap, bottomNav);
  root.appendChild(shellEl);

  function navigate(hash: string): void {
    const normalized = hash.startsWith("#") ? hash : `#${hash}`;
    if (window.location.hash === normalized) {
      void mountFromHash();
    } else {
      window.location.hash = normalized;
    }
  }

  function openApp(appId: string, params?: Record<string, unknown>): void {
    const targetHash = appIdToHash(appId, params);
    navigate(targetHash);
  }

  (window as unknown as { astermon?: unknown }).astermon = {
    openApp,
    navigate,
  };

  function renderScopeOptions(): void {
    const route = parseHash(window.location.hash || "#/overview");
    if (route.appId === "hub") {
      scopeBadge.textContent = "Scope: Hub";
    } else if (route.nodeId) {
      const node = nodes.find((n) => n.nodeId === route.nodeId);
      scopeBadge.textContent = `Node: ${node?.label || route.nodeId}`;
    } else {
      scopeBadge.textContent = `Fleet (${nodes.length})`;
    }
  }

  function updateHubPill(): void {
    hubPill.textContent =
      hubIssueCount > 0 ? `Hub: ${hubIssueCount} issue${hubIssueCount === 1 ? "" : "s"}` : `Hub: ${hubStatusText}`;
    hubPill.classList.toggle("is-degraded", hubIssueCount > 0 || hubStatusText !== "ok");
  }

  function renderNav(activeRoute: ParsedRoute): void {
    const isAdmin = currentUser.user.role === "admin";
    const perms = currentUser.permissions ?? null;
    const allowedEntries = PRIMARY_NAV.filter((entry) => {
      if (entry.id === "hub") return true;
      return isAppAllowed(entry.id, perms, isAdmin);
    });

    const railLinks = allowedEntries.map((entry) => {
      const targetHash =
        entry.id === "controlpanel"
          ? `#/settings/${isAdmin ? "users" : "profile"}`
          : entry.hash;
      const isActive = activeRoute.appId === entry.id;
      const badge =
        entry.id === "approvals" && pendingApprovalsCount > 0
          ? h("span", { class: "ops-nav-badge" }, String(pendingApprovalsCount))
          : null;
      const link = h(
        "a",
        {
          href: targetHash,
          class: `ops-rail-item${isActive ? " is-active" : ""}`,
          ariaLabel: entry.label,
          title: entry.label,
          dataset: { navId: entry.id },
          onClick: () => {
            mobileDrawerOpen = false;
            shellEl.classList.remove("is-drawer-open");
            menuBtn.setAttribute("aria-expanded", "false");
          },
        },
        h("span", { class: "ops-rail-icon" }, iconSvg(entry.icon, 18)),
        h("span", { class: "ops-rail-label" }, entry.label),
        badge,
      );
      if (isActive) link.setAttribute("aria-current", "page");
      return link;
    });
    railNav.replaceChildren(...railLinks);

    // Sticky mobile bottom bar: top 4 (Overview, Fleet, Ops Agent, Approvals)
    const mobileIds = ["overview", "fleet", "agent", "approvals"];
    const mobileItems = allowedEntries
      .filter((e) => mobileIds.includes(e.id))
      .map((entry) => {
        const isActive = activeRoute.appId === entry.id;
        const badge =
          entry.id === "approvals" && pendingApprovalsCount > 0
            ? h("span", { class: "ops-nav-badge" }, String(pendingApprovalsCount))
            : null;
        const link = h(
          "a",
          {
            href: entry.hash,
            class: `ops-bottom-item${isActive ? " is-active" : ""}`,
          },
          h("span", { class: "ops-rail-icon" }, iconSvg(entry.icon, 18)),
          h("span", { class: "ops-bottom-label" }, entry.label),
          badge,
        );
        if (isActive) link.setAttribute("aria-current", "page");
        return link;
      });
    bottomNav.replaceChildren(...mobileItems);
  }

  function makeAppContext(
    host: HTMLElement,
    params: Record<string, unknown>,
    onReopenRef: { cb: ((p: unknown) => void) | null },
    cleanups: Array<() => void>,
  ): AppContext {
    const desktopStub: DesktopActions = {
      apps: () => allApps(),
      isOnDesktop: () => false,
      addToDesktop: () => {},
      removeFromDesktop: () => {},
      isPinned: () => false,
      pin: () => {},
      unpin: () => {},
      request: async () => {
        throw new Error("Cross-window RPC retired in ops shell");
      },
    };
    const windowStub = {
      id: "ops-main",
      appId: activeAppId ?? "overview",
      close: () => openApp("overview"),
      focus: () => {},
      minimize: () => {},
      maximize: () => {},
      setTitle: (t: string) => {
        document.title = t ? `${t} - ${store.get().siteName}` : store.get().siteName;
      },
      isClosed: () => disposed,
    };

    return {
      api,
      store,
      events,
      toast,
      notify(opts: { title: string; body?: string; kind?: ToastKind }) {
        toast.show(opts.body ? `${opts.title}: ${opts.body}` : opts.title, {
          kind: opts.kind ?? "info",
        });
      },
      window: windowStub as unknown as AppContext["window"],
      root: host,
      params,
      setTitle: (t: string) => {
        document.title = t ? `${t} - ${store.get().siteName}` : store.get().siteName;
      },
      refreshUser: async () => {
        await syncUserSession();
      },
      openApp: (id: string, p?: unknown) => openApp(id, p as Record<string, unknown> | undefined),
      desktop: desktopStub,
      withBusy: async <T>(promise: Promise<T>) => promise,
      onResize: () => () => {},
      onDispose: (cb: () => void) => {
        cleanups.push(cb);
        return () => {};
      },
      onReopen: (cb: (p: unknown) => void) => {
        onReopenRef.cb = cb;
      },
      saveState: () => {},
      onPlace: () => {},
      dialog: () =>
        ({
          persist: () => {},
          close: () => {},
          closed: () => {},
        }) as unknown as ReturnType<AppContext["dialog"]>,
      onDialog: () => () => {},
      onRequest: () => {},
    };
  }

  function unmountActiveApp(): void {
    activeInstance?.destroy?.();
    activeInstance = null;
    for (const fn of activeCleanups) {
      try {
        fn();
      } catch {
        // ignore cleanup error
      }
    }
    activeCleanups = [];
    activeReopen = null;
    activeAppId = null;
    clear(workspaceHost);
  }

  async function mountFromHash(): Promise<void> {
    if (disposed) return;
    const raw = window.location.hash || "#/overview";
    const route = parseHash(raw);
    if (window.location.hash !== route.canonicalHash) {
      window.history.replaceState(null, "", route.canonicalHash);
    }

    // The Ops Agent drawer is closed by default and closes on any route change.
    closeAgentDrawer();
    agentDrawerBtn.classList.toggle("hidden", route.appId === "agent");

    if (route.appId === "hub") {
      setScope({ kind: "hub" });
    } else if (route.nodeId) {
      setScope({ kind: "node", nodeId: route.nodeId });
    } else {
      setScope({ kind: "fleet" });
    }
    renderScopeOptions();

    renderNav(route);

    const params: Record<string, unknown> = { ...route.query };
    if (route.nodeId) params.nodeId = route.nodeId;
    if (route.tab) params.tab = route.tab;
    if (route.section) params.section = route.section;

    if (activeAppId === route.appId && activeReopen) {
      activeReopen(params);
      return;
    }

    unmountActiveApp();
    const def = findApp(route.appId) ?? findApp("overview");
    if (!def) return;
    activeAppId = def.id;

    const appContainer = h("div", {
      class: "ops-app-mount",
      dataset: { appId: def.id },
    });
    workspaceHost.appendChild(appContainer);

    const reopenRef: { cb: ((p: unknown) => void) | null } = { cb: null };
    const cleanups: Array<() => void> = [];
    activeCleanups = cleanups;
    const ctx = makeAppContext(appContainer, params, reopenRef, cleanups);
    const inst = await def.mount(ctx);
    if (disposed || activeAppId !== def.id) {
      inst?.destroy?.();
      return;
    }
    activeReopen = reopenRef.cb;
    if (inst && typeof inst.destroy === "function") {
      activeInstance = inst;
    }
    mainEl.scrollTop = 0;
  }

  function toggleAgentDrawer(force?: boolean): void {
    const route = parseHash(window.location.hash || "#/overview");
    // The drawer is not available on the full Ops Agent page itself.
    if (route.appId === "agent") return;
    const next = force ?? !agentDrawerOpen;
    if (next) openAgentDrawer();
    else closeAgentDrawer();
  }

  let drawerPreviousFocus: HTMLElement | null = null;

  function openAgentDrawer(): void {
    if (agentDrawerOpen) return;
    agentDrawerOpen = true;
    drawerPreviousFocus = document.activeElement as HTMLElement | null;
    agentDrawer.classList.remove("hidden");
    agentDrawer.setAttribute("role", "dialog");
    agentDrawer.setAttribute("aria-modal", "true");
    agentDrawerBtn.setAttribute("aria-expanded", "true");
    if (!agentDrawerInstance) {
      const def = findApp("agent");
      if (!def) return;
      clear(agentDrawerBody);
      const reopenRef = { cb: null as ((p: unknown) => void) | null };
      const cleanups: Array<() => void> = [];
      const ctx = makeAppContext(agentDrawerBody, { compact: true }, reopenRef, cleanups);
      void Promise.resolve(def.mount(ctx)).then((inst) => {
        if (inst && typeof inst.destroy === "function") {
          agentDrawerInstance = inst;
        }
      });
    }
    document.addEventListener("keydown", onDrawerKeyDown, true);
    window.setTimeout(() => {
      const focusable = agentDrawer.querySelector<HTMLElement>(
        'button, [href], input, select, textarea, [tabindex]:not([tabindex="-1"])',
      );
      focusable?.focus();
    }, 30);
  }

  function closeAgentDrawer(): void {
    if (!agentDrawerOpen) return;
    agentDrawerOpen = false;
    agentDrawer.classList.add("hidden");
    agentDrawerBtn.setAttribute("aria-expanded", "false");
    document.removeEventListener("keydown", onDrawerKeyDown, true);
    agentDrawerInstance?.destroy?.();
    agentDrawerInstance = null;
    clear(agentDrawerBody);
    drawerPreviousFocus?.focus?.();
    drawerPreviousFocus = null;
  }

  function onDrawerKeyDown(e: KeyboardEvent): void {
    if (!agentDrawerOpen) return;
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      closeAgentDrawer();
      return;
    }
    if (e.key !== "Tab") return;
    const focusables = Array.from(
      agentDrawer.querySelectorAll<HTMLElement>(
        'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((el) => el.offsetParent !== null);
    if (focusables.length === 0) return;
    const first = focusables[0]!;
    const last = focusables[focusables.length - 1]!;
    const active = document.activeElement;
    if (e.shiftKey && (active === first || !agentDrawer.contains(active))) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && active === last) {
      e.preventDefault();
      first.focus();
    }
  }

  function openQuickJump(): void {
    const entries: Array<{ label: string; hint: string; hash: string }> = [
      ...PRIMARY_NAV.map((n) => ({
        label: n.label,
        hint: n.hash,
        hash:
          n.id === "controlpanel"
            ? `#/settings/${currentUser.user.role === "admin" ? "users" : "profile"}`
            : n.hash,
      })),
      ...nodes.map((n) => ({
        label: `Node: ${n.label} (Monitor)`,
        hint: n.status,
        hash: `#/nodes/${encodeURIComponent(n.nodeId)}/monitor`,
      })),
      { label: "Fleet: Node Updates", hint: "#/fleet?tab=updates", hash: "#/fleet?tab=updates" },
      { label: "Settings: Hub Logs", hint: "#/settings/logs", hash: "#/settings/logs" },
    ];

    const input = h("input", {
      type: "search",
      class: "ops-input",
      placeholder: "Jump to view or node...",
      ariaLabel: "Quick jump filter",
    }) as HTMLInputElement;
    const list = h("div", { class: "ops-jump-list", role: "listbox" });
    let selectedIdx = 0;
    let filtered = entries;

    const closeJump = modal({
      title: "Quick Jump",
      body: h("div", { class: "ops-jump-modal" }, input, list),
      actions: [{ label: "Close", onClick: () => closeJump() }],
    });

    const renderList = () => {
      const q = input.value.trim().toLowerCase();
      filtered = q
        ? entries.filter(
            (e) => e.label.toLowerCase().includes(q) || e.hint.toLowerCase().includes(q),
          )
        : entries;
      if (selectedIdx >= filtered.length) selectedIdx = Math.max(0, filtered.length - 1);
      list.replaceChildren(
        ...filtered.slice(0, 12).map((item, idx) =>
          h(
            "button",
            {
              type: "button",
              role: "option",
              ariaSelected: idx === selectedIdx,
              class: `ops-jump-item${idx === selectedIdx ? " is-selected" : ""}`,
              onClick: () => {
                closeJump();
                navigate(item.hash);
              },
            },
            h("span", {}, item.label),
            h("span", { class: "muted small" }, item.hint),
          ),
        ),
      );
    };

    input.addEventListener("input", () => {
      selectedIdx = 0;
      renderList();
    });
    input.addEventListener("keydown", (e: KeyboardEvent) => {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        selectedIdx = Math.min(filtered.length - 1, selectedIdx + 1);
        renderList();
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        selectedIdx = Math.max(0, selectedIdx - 1);
        renderList();
      } else if (e.key === "Enter") {
        const picked = filtered[selectedIdx];
        if (picked) {
          e.preventDefault();
          closeJump();
          navigate(picked.hash);
        }
      }
    });
    renderList();
    window.setTimeout(() => input.focus(), 20);
  }

  async function refreshShellData(): Promise<void> {
    if (disposed) return;
    try {
      const [fleetRes, apprRes, hubRes] = await Promise.all([
        fetchFleetSummaries(api, false).catch(() => ({ items: [] as FleetNodeSummary[] })),
        listApprovals(api, "pending").catch(() => []),
        api
          .get<{ status: string; issues?: string[] }>("/api/hub/health")
          .catch(() => null),
      ]);
      if (disposed) return;
      nodes = fleetRes.items ?? [];
      pendingApprovalsCount = apprRes.filter((a) => a.status === "pending").length;
      if (hubRes) {
        hubStatusText = hubRes.status || "ok";
        hubIssueCount = hubRes.issues?.length ?? 0;
      }
      lastDataAt = Date.now();
      renderScopeOptions();
      updateHubPill();
      renderNav(parseHash(window.location.hash || "#/overview"));
      updateSseLabel();
      window.dispatchEvent(new CustomEvent("astermon:refresh"));
    } catch {
      // keep last known shell data
    }
  }

  async function syncUserSession(): Promise<void> {
    try {
      const fresh = await api.get<MeResponse>("/api/auth/me");
      if (disposed) return;
      currentUser = fresh;
      const nextSig = permissionsSignature(fresh.permissions ?? null, fresh.user.role === "admin");
      store.patch({
        user: fresh.user,
        csrfToken: fresh.csrfToken,
        permissions: fresh.permissions ?? null,
      });
      if (nextSig !== currentPermsSig) {
        currentPermsSig = nextSig;
        renderNav(parseHash(window.location.hash || "#/overview"));
      }
    } catch (err) {
      if (err instanceof ApiError && err.status === 401) {
        callbacks.onSignedOut("Session expired.");
      }
    }
  }

  async function handleSignOut(): Promise<void> {
    const ok = await confirmDialog({
      title: "Sign out",
      message: "Sign out of Astermon on this browser?",
      confirmLabel: "Sign out",
    });
    if (!ok) return;
    try {
      await api.post("/api/auth/logout", {});
    } catch {
      // ignore
    }
    callbacks.onSignedOut();
  }

  function updateSseLabel(): void {
    const st = events.status;
    const secs = Math.max(0, Math.floor((Date.now() - lastDataAt) / 1000));
    const age = secs < 60 ? `${secs}s` : relativeTime(lastDataAt);
    const live = st === "connected";
    sseStatusEl.textContent = live ? `Live | updated ${age} ago` : `Reconnecting | updated ${age} ago`;
    sseStatusEl.classList.toggle("is-live", live);
    sseStatusEl.classList.toggle("is-offline", !live);
  }

  const onHashChange = () => void mountFromHash();
  const onKeyDown = (e: KeyboardEvent) => {
    const target = e.target as HTMLElement | null;
    const isInput =
      target &&
      (target.tagName === "INPUT" || target.tagName === "TEXTAREA" || target.tagName === "SELECT" || target.isContentEditable);
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      openQuickJump();
    } else if (e.key === "/" && !isInput) {
      e.preventDefault();
      openQuickJump();
    } else if (e.key === "?" && !isInput) {
      e.preventDefault();
      showShortcutsDialog();
    } else if (e.key === "Escape" && mobileDrawerOpen) {
      mobileDrawerOpen = false;
      shellEl.classList.remove("is-drawer-open");
      menuBtn.setAttribute("aria-expanded", "false");
    }
  };

  window.addEventListener("hashchange", onHashChange);
  window.addEventListener("keydown", onKeyDown);

  const offSseStatus = events.onStatus(() => updateSseLabel());
  const offSessionRevoked = events.on("session.revoked", (ev) => {
    const reason =
      ev && typeof ev === "object" && "reason" in ev ? String((ev as { reason?: unknown }).reason ?? "") : "";
    callbacks.onSessionRevoked(reason);
  });
  const offAccess = events.on("access.changed", () => void syncUserSession());
  const offUser = events.on("user.changed", () => void syncUserSession());
  const offFleet = events.on("ops.fleet", () => void refreshShellData());
  const offAppr = events.on("ops.approval", () => void refreshShellData());
  const offAttn = events.on("ops.attention", () => void refreshShellData());

  events.start();
  renderScopeOptions();
  const pollTimer = window.setInterval(() => void refreshShellData(), 30_000);
  const ageTimer = window.setInterval(() => updateSseLabel(), 5_000);

  void refreshShellData();
  if (!window.location.hash) {
    window.location.hash = "#/overview";
  }
  void mountFromHash();

  // Unused imports guard for promptDialog if needed later
  void promptDialog;

  return {
    snapshot(): SessionSnapshot {
      return {
        userId: currentUser.user.id,
        session: { version: 1, windows: [], focused: null, stage: null },
        version: 1,
      };
    },
    dispose() {
      disposed = true;
      window.removeEventListener("hashchange", onHashChange);
      window.removeEventListener("keydown", onKeyDown);
      offSseStatus();
      offSessionRevoked();
      offAccess();
      offUser();
      offFleet();
      offAppr();
      offAttn();
      window.clearInterval(pollTimer);
      window.clearInterval(ageTimer);
      unmountActiveApp();
      agentDrawerInstance?.destroy?.();
      agentDrawerInstance = null;
      clear(root);
    },
  };
}
