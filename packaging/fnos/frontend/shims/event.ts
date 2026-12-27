/**
 * The fnOS build's stand-in for @tauri-apps/api/event.
 *
 * Events come from the worker's event bus over the WebSocket at
 * /app/skykeep/api/events. The browser first asks the authenticated HTTP
 * endpoint for a one-time ticket; fnOS's gateway does not reliably pass the
 * X-Trim identity headers on a WebSocket upgrade.
 */

export type EventCallback<T> = (event: { event: string; id: number; payload: T }) => void;
export type UnlistenFn = () => void;

type Listener = (event: { event: string; id: number; payload: unknown }) => void;

const listeners = new Map<string, Set<Listener>>();
let socket: WebSocket | null = null;
let reconnectTimer: number | undefined;
let connecting = false;
let nextId = 0;

function scheduleReconnect() {
  if (listeners.size === 0) return;
  window.clearTimeout(reconnectTimer);
  reconnectTimer = window.setTimeout(() => {
    void connect();
  }, 1500);
}

async function connect() {
  if (socket || connecting || typeof WebSocket === "undefined") return;
  connecting = true;
  try {
    const response = await fetch("/app/skykeep/api/events/ticket", {
      method: "POST",
      cache: "no-store",
    });
    if (!response.ok) throw new Error(`event ticket HTTP ${response.status}`);
    const body: unknown = await response.json();
    if (!body || typeof body !== "object" || !("ticket" in body)) {
      throw new Error("event ticket response is invalid");
    }
    const ticket = (body as { ticket?: unknown }).ticket;
    if (typeof ticket !== "string") throw new Error("event ticket response is invalid");

    const scheme = window.location.protocol === "https:" ? "wss:" : "ws:";
    const opened = new WebSocket(
      `${scheme}//${window.location.host}/app/skykeep/api/events?ticket=${encodeURIComponent(ticket)}`,
    );
    socket = opened;
    opened.onmessage = (message: MessageEvent<unknown>) => {
      if (typeof message.data !== "string") return;
      let data: unknown;
      try {
        data = JSON.parse(message.data);
      } catch {
        return;
      }
      if (!data || typeof data !== "object" || !("event" in data)) return;
      const name = (data as { event?: unknown }).event;
      if (typeof name !== "string") return;
      const payload = (data as { payload?: unknown }).payload;
      for (const listener of listeners.get(name) ?? []) {
        listener({ event: name, id: nextId++, payload });
      }
    };
    opened.onclose = () => {
      if (socket === opened) socket = null;
      scheduleReconnect();
    };
  } catch {
    scheduleReconnect();
  } finally {
    connecting = false;
  }
}

export async function listen<T>(
  event: string,
  handler: EventCallback<T>,
  options?: unknown,
): Promise<UnlistenFn> {
  // Options (Tauri's window target) are not used: every window with the same origin hears
  // the same events, which is what a sync pass asks for.
  void options;
  const listener: Listener = (message) => {
    handler({ ...message, payload: message.payload as T });
  };
  const set = listeners.get(event) ?? new Set<Listener>();
  set.add(listener);
  listeners.set(event, set);
  void connect();
  return () => {
    set.delete(listener);
    if (set.size === 0) listeners.delete(event);
  };
}
