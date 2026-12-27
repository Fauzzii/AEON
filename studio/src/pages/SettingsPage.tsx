import { useState } from "react";

interface SettingsPageProps {
  serverUrl: string;
  adminToken: string;
  autoRefresh: boolean;
  theme: "light" | "dark";
  onSaveConnection: (url: string, token: string) => void;
  onToggleAutoRefresh: () => void;
  onChangeTheme: (mode: "light" | "dark") => void;
}

const ENDPOINTS = [
  { method: "GET", path: "/health", desc: "Server liveness probe" },
  { method: "GET", path: "/ready", desc: "PostgreSQL readiness probe" },
  { method: "POST", path: "/v1/sync/push", desc: "Idempotent batch operation push (Bearer)" },
  { method: "GET", path: "/v1/sync/pull", desc: "Paginated change feed with opaque cursor (Bearer)" },
  { method: "GET", path: "/v1/sync/ws", desc: "Project-scoped WebSocket change hints (Bearer)" },
  { method: "GET", path: "/v1/admin/overview", desc: "Cluster telemetry counters" },
  { method: "GET", path: "/v1/admin/projects", desc: "Registered projects summary" },
  { method: "GET", path: "/v1/admin/changes", desc: "Latest ordered change_log entries" },
];

export function SettingsPage({
  serverUrl,
  adminToken,
  autoRefresh,
  theme,
  onSaveConnection,
  onToggleAutoRefresh,
  onChangeTheme,
}: SettingsPageProps) {
  const [urlInput, setUrlInput] = useState(serverUrl);
  const [tokenInput, setTokenInput] = useState(adminToken);
  const [saved, setSaved] = useState(false);

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    onSaveConnection(urlInput.trim() || "http://127.0.0.1:8080", tokenInput);
    setSaved(true);
    window.setTimeout(() => setSaved(false), 1800);
  };

  return (
    <div className="grid grid-cols-1 lg:grid-cols-12 gap-4">
      <form
        onSubmit={handleSubmit}
        className="lg:col-span-6 rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card p-5 flex flex-col gap-4"
      >
        <div>
          <h2 className="font-display text-[15px] font-medium">Daemon Connection</h2>
          <p className="mt-0.5 text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
            Configure the AEON server endpoint and optional admin bearer token.
          </p>
        </div>

        <label className="flex flex-col gap-1.5">
          <span className="text-[12px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
            Server URL
          </span>
          <input
            type="text"
            value={urlInput}
            onChange={(e) => setUrlInput(e.target.value)}
            className="w-full px-3 py-2 rounded-lg bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border font-mono text-[12px] focus:border-light-primary focus:outline-none"
          />
        </label>

        <label className="flex flex-col gap-1.5">
          <span className="text-[12px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
            Admin Token (optional)
          </span>
          <input
            type="password"
            value={tokenInput}
            onChange={(e) => setTokenInput(e.target.value)}
            placeholder="Matches ADMIN_TOKEN env var on server"
            className="w-full px-3 py-2 rounded-lg bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border font-mono text-[12px] focus:border-light-primary focus:outline-none"
          />
        </label>

        <div className="flex items-center justify-between pt-2 border-t border-light-border dark:border-dark-border">
          <span className="text-[12px] text-light-status-ready dark:text-dark-status-ready font-medium">
            {saved ? "Connection settings applied." : ""}
          </span>
          <button
            type="submit"
            className="px-4 py-2 rounded-lg bg-light-primary dark:bg-dark-primary text-light-on-primary text-[12px] font-medium hover:opacity-90"
          >
            Save &amp; Reconnect
          </button>
        </div>

        <div className="pt-4 border-t border-light-border dark:border-dark-border flex flex-col gap-3">
          <h3 className="font-display text-[13px] font-medium">Studio Preferences</h3>
          <div className="flex items-center justify-between">
            <span className="text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
              Auto-refresh telemetry every 5 seconds
            </span>
            <button
              type="button"
              role="switch"
              aria-checked={autoRefresh}
              onClick={onToggleAutoRefresh}
              className={`relative inline-flex items-center w-9 h-5 rounded-full transition-colors ${
                autoRefresh
                  ? "bg-light-primary dark:bg-dark-primary"
                  : "bg-light-border dark:bg-dark-border"
              }`}
            >
              <span
                className={`inline-block w-3.5 h-3.5 rounded-full bg-light-on-primary transition-transform ${
                  autoRefresh ? "translate-x-5" : "translate-x-0.5"
                }`}
              />
            </button>
          </div>

          <div className="flex items-center justify-between">
            <span className="text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
              Appearance theme
            </span>
            <div className="inline-flex p-1 rounded-lg bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border gap-1">
              <button
                type="button"
                onClick={() => onChangeTheme("light")}
                className={`px-3 py-1 rounded-md text-[12px] font-medium ${
                  theme === "light"
                    ? "bg-light-surface shadow-pill text-light-on-surface"
                    : "text-dark-on-surface-muted"
                }`}
              >
                Light
              </button>
              <button
                type="button"
                onClick={() => onChangeTheme("dark")}
                className={`px-3 py-1 rounded-md text-[12px] font-medium ${
                  theme === "dark"
                    ? "bg-dark-surface shadow-pill text-dark-on-surface"
                    : "text-light-on-surface-muted"
                }`}
              >
                Dark
              </button>
            </div>
          </div>
        </div>
      </form>

      <div className="lg:col-span-6 rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card overflow-hidden">
        <div className="px-5 py-3.5 border-b border-light-border dark:border-dark-border">
          <h2 className="font-display text-[15px] font-medium">Server HTTP &amp; WS Endpoints</h2>
        </div>
        <div className="divide-y divide-light-border dark:divide-dark-border">
          {ENDPOINTS.map((ep) => (
            <div key={ep.path} className="px-5 py-3 flex items-center justify-between gap-3">
              <div className="flex items-center gap-2.5 min-w-0">
                <span className="px-1.5 py-0.5 rounded bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border font-mono text-[10px] font-semibold text-light-primary-text dark:text-dark-primary-text shrink-0">
                  {ep.method}
                </span>
                <span className="font-mono text-[12px] truncate">{ep.path}</span>
              </div>
              <span className="text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted text-right">
                {ep.desc}
              </span>
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}
