// Reusable, accessible foundation UI components for Astermon 0.16.0.
// Built on core/dom and core/icons with keyboard and screen-reader support.

import { h } from "../core/dom";
import { iconSvg } from "../core/icons";

export type SemanticTone = "ok" | "warning" | "critical" | "info" | "neutral";

export interface PageHeaderOptions {
  title: string;
  badge?: HTMLElement | string | null;
  subtitle?: string | null;
  actions?: Array<HTMLElement | null | undefined>;
}

export function pageHeader(opts: PageHeaderOptions): HTMLElement {
  const titleGroup = h(
    "div",
    { class: "ui-page-title-group" },
    h(
      "div",
      { class: "ui-page-title-row" },
      h("h1", { class: "ui-page-title" }, opts.title),
      typeof opts.badge === "string"
        ? statusPill({ status: "neutral", label: opts.badge })
        : opts.badge ?? null,
    ),
    opts.subtitle ? h("p", { class: "ui-page-subtitle" }, opts.subtitle) : null,
  );
  const actions = (opts.actions ?? []).filter((a): a is HTMLElement => Boolean(a));
  return h(
    "header",
    { class: "ui-page-header" },
    titleGroup,
    actions.length > 0 ? h("div", { class: "ui-page-actions" }, ...actions) : null,
  );
}

export interface CardOptions {
  title?: string;
  badge?: HTMLElement | null;
  actions?: Array<HTMLElement | null | undefined>;
  body: Array<HTMLElement | string | null | undefined>;
  className?: string;
  onClick?: () => void;
}

export function card(opts: CardOptions): HTMLElement {
  const actions = (opts.actions ?? []).filter((a): a is HTMLElement => Boolean(a));
  const hasHead = Boolean(opts.title || opts.badge || actions.length > 0);
  const head = hasHead
    ? h(
        "div",
        { class: "ui-card-head" },
        h(
          "div",
          { class: "ui-card-head-left" },
          opts.title ? h("h3", { class: "ui-card-title" }, opts.title) : null,
          opts.badge ?? null,
        ),
        actions.length > 0 ? h("div", { class: "ui-card-actions" }, ...actions) : null,
      )
    : null;

  const el = h(
    "section",
    {
      class: `ui-card${opts.onClick ? " is-clickable" : ""}${opts.className ? ` ${opts.className}` : ""}`,
      ...(opts.onClick
        ? {
            tabIndex: 0,
            role: "button",
            onClick: opts.onClick,
            onKeyDown: (e: KeyboardEvent) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                opts.onClick?.();
              }
            },
          }
        : {}),
    },
    head,
    ...opts.body,
  );
  return el;
}

export interface StatTileOptions {
  label: string;
  value: string;
  detail?: string | null;
  tooltip?: string | null;
  tone?: SemanticTone;
  onClick?: () => void;
}

export function statTile(opts: StatTileOptions): HTMLElement {
  const toneClass = opts.tone && opts.tone !== "neutral" ? ` ui-stat-tile--${opts.tone}` : "";
  const el = h(
    "div",
    {
      class: `ui-stat-tile${toneClass}${opts.onClick ? " is-clickable" : ""}`,
      ...(opts.tooltip ? { title: opts.tooltip, tabIndex: 0, ariaLabel: `${opts.label}: ${opts.value}. ${opts.tooltip}` } : {}),
      ...(opts.onClick
        ? {
            tabIndex: 0,
            role: "button",
            onClick: opts.onClick,
            onKeyDown: (e: KeyboardEvent) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                opts.onClick?.();
              }
            },
          }
        : {}),
    },
    h(
      "div",
      { class: "ui-stat-label" },
      opts.label,
      opts.tooltip ? h("span", { class: "ui-stat-hint", ariaHidden: true }, "?") : null,
    ),
    h("div", { class: "ui-stat-value" }, opts.value),
    opts.detail ? h("div", { class: "ui-stat-detail" }, opts.detail) : null,
  );
  return el;
}

export interface SectionBlockOptions {
  title: string;
  description?: string | null;
  actions?: Array<HTMLElement | null | undefined>;
  body: Array<HTMLElement | null | undefined>;
  className?: string;
}

export function sectionBlock(opts: SectionBlockOptions): HTMLElement {
  const actions = (opts.actions ?? []).filter((a): a is HTMLElement => Boolean(a));
  return h(
    "section",
    { class: `ui-section${opts.className ? ` ${opts.className}` : ""}` },
    h(
      "div",
      { class: "ui-section-head" },
      h(
        "div",
        { class: "ui-section-title-group" },
        h("h2", { class: "ui-section-title" }, opts.title),
        opts.description ? h("p", { class: "ui-section-desc" }, opts.description) : null,
      ),
      actions.length > 0 ? h("div", { class: "ui-section-actions" }, ...actions) : null,
    ),
    ...opts.body,
  );
}

export interface SegmentedOption<T extends string = string> {
  value: T;
  label: string;
  count?: number;
}

export function segmentedControl<T extends string>(opts: {
  label: string;
  options: Array<SegmentedOption<T>>;
  value: T;
  onChange: (value: T) => void;
}): HTMLElement {
  return h(
    "div",
    { class: "ui-segmented", role: "group", ariaLabel: opts.label },
    ...opts.options.map((opt) => {
      const active = opt.value === opts.value;
      return h(
        "button",
        {
          type: "button",
          class: `ui-segmented-btn${active ? " is-active" : ""}`,
          ariaPressed: active,
          onClick: () => {
            if (opt.value !== opts.value) opts.onChange(opt.value);
          },
        },
        opt.label,
        opt.count !== undefined ? h("span", { class: "ui-segmented-count" }, String(opt.count)) : null,
      );
    }),
  );
}

export interface TabItem<T extends string = string> {
  id: T;
  label: string;
  badge?: string | number | null;
}

export function tabsControl<T extends string>(opts: {
  label: string;
  tabs: Array<TabItem<T>>;
  activeId: T;
  onChange: (id: T) => void;
}): HTMLElement {
  const buttons: HTMLButtonElement[] = [];
  const list = h("div", { class: "ui-tabs", role: "tablist", ariaLabel: opts.label });
  opts.tabs.forEach((tab, idx) => {
    const active = tab.id === opts.activeId;
    const btn = h(
      "button",
      {
        type: "button",
        role: "tab",
        class: `ui-tab${active ? " is-active" : ""}`,
        ariaSelected: active,
        tabIndex: active ? 0 : -1,
        onClick: () => opts.onChange(tab.id),
        onKeyDown: (e: KeyboardEvent) => {
          if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
            e.preventDefault();
            const nextIdx =
              e.key === "ArrowRight"
                ? (idx + 1) % opts.tabs.length
                : (idx - 1 + opts.tabs.length) % opts.tabs.length;
            const target = opts.tabs[nextIdx];
            if (target) {
              buttons[nextIdx]?.focus();
              opts.onChange(target.id);
            }
          }
        },
      },
      tab.label,
      tab.badge !== undefined && tab.badge !== null
        ? h("span", { class: "ui-tab-badge" }, String(tab.badge))
        : null,
    ) as HTMLButtonElement;
    buttons.push(btn);
    list.appendChild(btn);
  });
  return list;
}

export interface DrawerHandle {
  close: () => void;
  element: HTMLElement;
}

export function openDrawer(opts: {
  title: string;
  subtitle?: string | null;
  body: Array<HTMLElement | null | undefined>;
  onClose?: () => void;
}): DrawerHandle {
  const previousFocus = document.activeElement as HTMLElement | null;
  const closeBtn = h(
    "button",
    {
      type: "button",
      class: "btn btn-sm ui-drawer-close",
      ariaLabel: "Close drawer",
      onClick: () => close(),
    },
    "Close",
  );
  const panel = h(
    "aside",
    {
      class: "ui-drawer",
      role: "dialog",
      ariaModal: true,
      ariaLabel: opts.title,
      onClick: (e: MouseEvent) => e.stopPropagation(),
    },
    h(
      "div",
      { class: "ui-drawer-head" },
      h(
        "div",
        {},
        h("h2", { class: "ui-drawer-title" }, opts.title),
        opts.subtitle ? h("p", { class: "ui-drawer-subtitle" }, opts.subtitle) : null,
      ),
      closeBtn,
    ),
    h("div", { class: "ui-drawer-body" }, ...opts.body),
  );
  const backdrop = h(
    "div",
    {
      class: "ui-drawer-backdrop",
      onClick: () => close(),
    },
    panel,
  );

  function focusable(): HTMLElement[] {
    return Array.from(
      panel.querySelectorAll<HTMLElement>(
        'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((el) => el.offsetParent !== null || el === closeBtn);
  }

  function onKeyDown(e: KeyboardEvent): void {
    if (e.key === "Escape") {
      e.preventDefault();
      close();
      return;
    }
    if (e.key !== "Tab") return;
    // Focus trap: Tab and Shift+Tab cycle within the drawer so focus never
    // escapes to the page behind the modal.
    const items = focusable();
    if (items.length === 0) {
      e.preventDefault();
      closeBtn.focus();
      return;
    }
    const first = items[0];
    const last = items[items.length - 1];
    if (!first || !last) {
      e.preventDefault();
      closeBtn.focus();
      return;
    }
    const active = document.activeElement as HTMLElement | null;
    if (e.shiftKey && (active === first || !panel.contains(active))) {
      e.preventDefault();
      last.focus();
    } else if (!e.shiftKey && (active === last || !panel.contains(active))) {
      e.preventDefault();
      first.focus();
    }
  }
  function close(): void {
    document.removeEventListener("keydown", onKeyDown);
    backdrop.remove();
    previousFocus?.focus?.();
    opts.onClose?.();
  }

  document.addEventListener("keydown", onKeyDown);
  document.body.appendChild(backdrop);
  closeBtn.focus();
  return { close, element: backdrop };
}

export interface RowActionItem {
  label: string;
  danger?: boolean;
  disabled?: boolean;
  onSelect: () => void;
}

export function rowActionMenu(opts: { label: string; items: RowActionItem[] }): HTMLElement {
  let open = false;
  const wrap = h("div", { class: "ui-row-menu" });
  const trigger = h(
    "button",
    {
      type: "button",
      class: "btn btn-sm ui-row-menu-trigger",
      ariaLabel: opts.label,
      ariaExpanded: false,
      onClick: (e: MouseEvent) => {
        e.stopPropagation();
        toggle(!open);
      },
    },
    "...",
  );
  trigger.setAttribute("aria-haspopup", "menu");
  const menu = h("div", { class: "ui-row-menu-list hidden", role: "menu" });
  for (const item of opts.items) {
    menu.appendChild(
      h(
        "button",
        {
          type: "button",
          role: "menuitem",
          class: `ui-row-menu-item${item.danger ? " is-danger" : ""}`,
          disabled: Boolean(item.disabled),
          onClick: (e: MouseEvent) => {
            e.stopPropagation();
            toggle(false);
            item.onSelect();
          },
        },
        item.label,
      ),
    );
  }
  wrap.append(trigger, menu);

  function onDocClick(e: MouseEvent): void {
    if (!wrap.contains(e.target as Node)) toggle(false);
  }
  function onDocKey(e: KeyboardEvent): void {
    if (e.key === "Escape") {
      toggle(false);
      trigger.focus();
    }
  }
  function toggle(next: boolean): void {
    open = next;
    menu.classList.toggle("hidden", !open);
    trigger.setAttribute("aria-expanded", open ? "true" : "false");
    if (open) {
      document.addEventListener("click", onDocClick);
      document.addEventListener("keydown", onDocKey);
    } else {
      document.removeEventListener("click", onDocClick);
      document.removeEventListener("keydown", onDocKey);
    }
  }

  return wrap;
}

export function statusPill(opts: {
  status: SemanticTone | "online" | "stale" | "offline" | "warn";
  label: string;
  icon?: string;
}): HTMLElement {
  const tone =
    opts.status === "online" || opts.status === "ok"
      ? "ok"
      : opts.status === "stale" || opts.status === "warn" || opts.status === "warning"
        ? "warning"
        : opts.status === "offline" || opts.status === "critical"
          ? "critical"
          : opts.status === "info"
            ? "info"
            : "neutral";
  return h(
    "span",
    { class: `ui-pill ui-pill--${tone}` },
    opts.icon
      ? iconSvg(opts.icon, 12)
      : h("span", { class: "ui-pill-dot", ariaHidden: true }),
    h("span", {}, opts.label),
  );
}

export function emptyState(opts: {
  title: string;
  detail?: string | null;
  action?: HTMLElement | null;
}): HTMLElement {
  return h(
    "div",
    { class: "ui-empty" },
    h("div", { class: "ui-empty-title" }, opts.title),
    opts.detail ? h("p", { class: "ui-empty-detail" }, opts.detail) : null,
    opts.action ?? null,
  );
}

export function noticeBanner(opts: {
  kind: "info" | "warning" | "danger" | "ok";
  message: string;
  action?: HTMLElement | null;
}): HTMLElement {
  const icon =
    opts.kind === "danger"
      ? "warning"
      : opts.kind === "warning"
        ? "warning"
        : opts.kind === "ok"
          ? "check"
          : "info";
  return h(
    "div",
    {
      class: `ui-banner ui-banner--${opts.kind}`,
      role: opts.kind === "danger" ? "alert" : "status",
    },
    h("span", { class: "ui-banner-icon", ariaHidden: true }, iconSvg(icon, 15)),
    h("span", { class: "ui-banner-msg" }, opts.message),
    opts.action ?? null,
  );
}

export function skeletonBlock(rows = 3): HTMLElement {
  const items: HTMLElement[] = [];
  for (let i = 0; i < rows; i++) {
    items.push(h("div", { class: "ui-skeleton-line", ariaHidden: true }));
  }
  return h("div", { class: "ui-skeleton", role: "status", ariaLabel: "Loading" }, ...items);
}
