#!/usr/bin/env node
// Seeds a demo hub and keeps it running in the foreground so you can browse it.
// Prints the URL and credentials. Ctrl+C stops it.
//
// Usage:  node scripts/e2e/browse-demo-hub.mjs

import { seedDemoHub, seedStaticEntities } from "./seed-hub.mjs";

const hub = await seedDemoHub({});

seedStaticEntities(hub, { liveNodeId: hub.liveNodeId });

console.log("");
console.log("Demo hub is running. Open it in your browser:");
console.log(`  URL:      ${hub.baseUrl}`);
console.log("  Username: admin");
console.log("  Password: Admin-Password-123!");
console.log("");
console.log("Node shell / hub API run against this same hub.");
console.log("Press Ctrl+C to stop.");

let stopping = false;
const shutdown = () => {
  if (stopping) return;
  stopping = true;
  try {
    hub.stop();
  } finally {
    process.exit(0);
  }
};
process.on("SIGINT", shutdown);
process.on("SIGTERM", shutdown);

// Keep the event loop alive until a signal arrives.
setInterval(() => {}, 1 << 30);
