/**
 * The fnOS build's stand-in for @tauri-apps/api/core.
 *
 * The rest of the interface keeps calling invoke(name, args) exactly as the desktop app
 * does; here that becomes a same-origin POST to the headless service at /app/skykeep.
 */

const BASE = "/app/skykeep";

export async function invoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  const response = await fetch(`${BASE}/api/invoke`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ cmd, args }),
  });
  const text = await response.text();
  if (!response.ok) {
    let message = text || `HTTP ${response.status}`;
    try {
      const parsed: unknown = JSON.parse(text);
      if (parsed && typeof parsed === "object" && "error" in parsed) {
        const error = (parsed as { error?: unknown }).error;
        if (typeof error === "string" && error) message = error;
      }
    } catch {
      // Not JSON: the response text is already the message.
    }
    throw message;
  }
  return (text ? JSON.parse(text) : null) as T;
}

/**
 * Tauri turns a path into a webview-loadable URL. Media endpoints on the fnOS service are not
 * wired in yet, so leave the path alone; the same call site will switch to an API media URL
 * when those land.
 */
export function convertFileSrc(path: string, protocol = "quince"): string {
  // Kept in the signature so the desktop call sites do not change. The headless service
  // has no media URL mapping yet.
  void protocol;
  return path;
}
