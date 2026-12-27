/**
 * The fnOS page's entry. The desktop interface still lives in src/ and is not
 * changed for this build: its main module is imported by relative path, after
 * this file turns the fnOS entry path (/app/skykeep/notes) into the ?app=notes
 * query that the existing interface already understands.
 */

const APPS = new Set(["notes", "reminders", "calendar", "contacts", "drivews", "photos", "settings"]);

const path = window.location.pathname.replace(/^\/app\/skykeep\/?/, "");
const segment = path.split("/")[0];
const app = segment === "drive" ? "drivews" : segment;

if (app && APPS.has(app) && !new URLSearchParams(window.location.search).get("app")) {
  const url = new URL(window.location.href);
  url.searchParams.set("app", app);
  window.history.replaceState(window.history.state, "", url);
}

void import("../../../src/main.tsx").catch((error: unknown) => {
  console.error("Skykeep failed to load", error);
});
