// Sanitized markdown renderer for untrusted model/tool output.
// Uses `marked` + `dompurify` with strict tag/attribute/URI filtering:
// - no raw HTML, no scripts, no event handlers, no remote images
// - external links open in a new tab with rel="noopener noreferrer"
// - code blocks include a Copy button

import createDOMPurify from "dompurify";
import { Marked } from "marked";

const ALLOWED_PROTOCOLS = new Set(["http:", "https:", "mailto:"]);

function sanitizeHref(raw: string | null): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed || trimmed.startsWith("#")) return trimmed || null;
  try {
    const parsed = new URL(trimmed, "https://astermon.invalid");
    // Reject protocol-relative or disallowed schemes (javascript:, data:, vbscript:, file:, etc.)
    if (trimmed.startsWith("//")) return null;
    if (!ALLOWED_PROTOCOLS.has(parsed.protocol)) return null;
    return trimmed;
  } catch {
    return null;
  }
}

export function renderSafeMarkdown(
  markdown: string,
  doc: Document = document,
  win: Window = window,
): HTMLElement {
  const container = doc.createElement("div");
  container.className = "ops-md";

  const text = markdown ?? "";
  if (!text.trim()) {
    return container;
  }

  const marked = new Marked({
    gfm: true,
    breaks: true,
    renderer: {
      // Drop raw HTML tokens from markdown input before DOMPurify sees them.
      html() {
        return "";
      },
      // Never auto-load remote or inline images from untrusted output.
      image({ text: alt }) {
        return alt ? `[image: ${alt}]` : "[image omitted]";
      },
    },
  });

  const rawHtml = marked.parse(text, { async: false }) as string;

  const DOMPurify = createDOMPurify(win as unknown as Parameters<typeof createDOMPurify>[0]);
  DOMPurify.addHook("afterSanitizeAttributes", (node) => {
    if (node.tagName === "A") {
      const safe = sanitizeHref(node.getAttribute("href"));
      if (safe) {
        node.setAttribute("href", safe);
        node.setAttribute("target", "_blank");
        node.setAttribute("rel", "noopener noreferrer");
      } else {
        node.removeAttribute("href");
      }
    }
  });

  let cleanHtml = "";
  try {
    cleanHtml = DOMPurify.sanitize(rawHtml, {
      USE_PROFILES: { html: true },
      FORBID_TAGS: [
        "script",
        "style",
        "iframe",
        "object",
        "embed",
        "form",
        "input",
        "textarea",
        "select",
        "button",
        "img",
        "picture",
        "source",
        "video",
        "audio",
        "svg",
        "math",
        "link",
        "meta",
        "base",
      ],
      FORBID_ATTR: [
        "style",
        "src",
        "srcset",
        "onerror",
        "onload",
        "onclick",
        "onmouseover",
        "onfocus",
        "onblur",
      ],
      ALLOW_DATA_ATTR: false,
      ADD_ATTR: ["target", "rel"],
    });
  } finally {
    DOMPurify.removeHooks("afterSanitizeAttributes");
  }

  container.innerHTML = cleanHtml;

  // Add Copy buttons to fenced code blocks.
  const preBlocks = container.querySelectorAll("pre");
  preBlocks.forEach((pre) => {
    const codeText = pre.textContent ?? "";
    const wrapper = doc.createElement("div");
    wrapper.className = "ops-md-codewrap";

    const copyBtn = doc.createElement("button");
    copyBtn.type = "button";
    copyBtn.className = "btn btn-sm ops-md-copy";
    copyBtn.textContent = "Copy";
    copyBtn.setAttribute("aria-label", "Copy code block");
    copyBtn.addEventListener("click", () => {
      const nav = (win as unknown as { navigator?: Navigator }).navigator;
      if (nav?.clipboard?.writeText) {
        void nav.clipboard.writeText(codeText).then(() => {
          copyBtn.textContent = "Copied";
          win.setTimeout(() => {
            copyBtn.textContent = "Copy";
          }, 1500);
        });
      }
    });

    pre.parentNode?.insertBefore(wrapper, pre);
    wrapper.appendChild(copyBtn);
    wrapper.appendChild(pre);
  });

  return container;
}
