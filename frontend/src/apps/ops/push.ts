// Web Push permission and subscription helper for pending-approval alerts.

import type { ApiClient } from "../../core/api";

export function urlBase64ToUint8Array(base64String: string): Uint8Array<ArrayBuffer> {
  const padding = "=".repeat((4 - (base64String.length % 4)) % 4);
  const base64 = (base64String + padding).replace(/-/g, "+").replace(/_/g, "/");
  const rawData = atob(base64);
  const buffer = new ArrayBuffer(rawData.length);
  const outputArray = new Uint8Array(buffer);
  for (let i = 0; i < rawData.length; ++i) {
    outputArray[i] = rawData.charCodeAt(i);
  }
  return outputArray;
}

export async function enableApprovalPushAlerts(api: ApiClient): Promise<string> {
  if (typeof Notification === "undefined") {
    throw new Error("Browser notifications are not supported");
  }
  const perm = await Notification.requestPermission();
  if (perm !== "granted") {
    throw new Error("Notification permission was not granted");
  }

  const vapid = await api.get<{ configured: boolean; publicKey: string | null }>(
    "/api/ops/push/vapid-public-key",
  );
  if (!vapid.configured || !vapid.publicKey) {
    return "Desktop notifications enabled (VAPID key not configured for background Web Push).";
  }
  if (!("serviceWorker" in navigator)) {
    return "Desktop notifications enabled (Service Worker unavailable for background Web Push).";
  }

  const reg = await navigator.serviceWorker.ready;
  const sub = await reg.pushManager.subscribe({
    userVisibleOnly: true,
    applicationServerKey: urlBase64ToUint8Array(vapid.publicKey),
  });
  const json = sub.toJSON();
  if (!json.endpoint || !json.keys?.p256dh || !json.keys?.auth) {
    throw new Error("Push subscription missing encryption keys");
  }
  await api.post("/api/ops/push/subscribe", {
    endpoint: json.endpoint,
    keys: {
      p256dh: json.keys.p256dh,
      auth: json.keys.auth,
    },
  });
  return "Background Web Push alerts enabled for pending approvals.";
}
