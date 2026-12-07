// Fleet Overview application window wrapper.

import type { AppContext, AppDefinition } from "../../core/app";
import { createFleetOverview } from "../../shell/overview";

export const overviewApp: AppDefinition = {
  id: "overview",
  name: "Fleet Overview",
  icon: "grid",
  description: "Summary of node health, pending updates, approvals, and recent activity",
  singleton: true,
  defaultSize: { w: 460, h: 380 },
  minSize: { w: 260, h: 240 },
  mount(ctx: AppContext) {
    const handle = createFleetOverview({
      api: ctx.api,
      events: ctx.events,
      onOpenApp: (appId, params) => ctx.openApp(appId, params),
    });
    ctx.root.appendChild(handle.el);
    return {
      destroy() {
        handle.dispose();
      },
    };
  },
};
