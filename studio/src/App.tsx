import { useCallback, useEffect, useMemo, useState } from "react";
import {
  fetchStudioSnapshot,
  type AdminChangeItem,
  type ProjectSummary,
  type StudioSnapshot,
} from "./api";
import { JsonHighlighted } from "./components/JsonHighlighted";
import { ChangeFeedPage } from "./pages/ChangeFeedPage";
import { ConflictsPage } from "./pages/ConflictsPage";
import { ProjectsPage } from "./pages/ProjectsPage";
import { SettingsPage } from "./pages/SettingsPage";

type ThemeMode = "light" | "dark";
type NavTab = "overview" | "projects" | "change-feed" | "conflicts" | "settings";

function getInitialTheme(): ThemeMode {
  const saved = window.localStorage.getItem("aeon_studio_theme");
  if (saved === "light" || saved === "dark") return saved;
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function projectMonogram(name: string): string {
  const words = name
    .trim()
    .split(/[\s_-]+/)
    .filter(Boolean);
  if (words.length >= 2) {
    return `${words[0][0]}${words[1][0]}`.toUpperCase();
  }
  return name.slice(0, 2).toUpperCase() || "PR";
}

function formatShortTime(isoOrPgText: string): string {
  const match = isoOrPgText.match(/\d{2}:\d{2}:\d{2}/);
  return match ? match[0] : isoOrPgText.slice(0, 19);
}

function parsePgTimestamp(raw: string): number {
  const normalized = raw.includes("T") ? raw : raw.replace(" ", "T");
  const ms = Date.parse(normalized);
  return Number.isNaN(ms) ? Date.now() : ms;
}

interface ChartBucket {
  label: string;
  changes: number;
  conflicts: number;
}

function buildReplicationSeries(
  changes: AdminChangeItem[],
  conflicts: Array<{ created_at: string }>,
): ChartBucket[] {
  const BUCKETS = 8;
  const timestamps = [
    ...changes.map((c) => parsePgTimestamp(c.created_at)),
    ...conflicts.map((c) => parsePgTimestamp(c.created_at)),
  ];

  if (timestamps.length === 0) {
    return Array.from({ length: BUCKETS }, (_, i) => ({
      label: i === BUCKETS - 1 ? "now" : `-${BUCKETS - 1 - i}`,
      changes: 0,
      conflicts: 0,
    }));
  }

  const minTs = Math.min(...timestamps);
  const maxTs = Math.max(...timestamps);
  const span = Math.max(maxTs - minTs, BUCKETS * 1000);
  const start = maxTs - span;
  const step = span / BUCKETS;

  const buckets: ChartBucket[] = Array.from({ length: BUCKETS }, (_, i) => {
    const bucketEnd = new Date(start + step * (i + 1));
    const hh = String(bucketEnd.getHours()).padStart(2, "0");
    const mm = String(bucketEnd.getMinutes()).padStart(2, "0");
    const ss = String(bucketEnd.getSeconds()).padStart(2, "0");
    return {
      label: `${hh}:${mm}:${ss}`,
      changes: 0,
      conflicts: 0,
    };
  });

  for (const c of changes) {
    const ts = parsePgTimestamp(c.created_at);
    const idx = Math.min(BUCKETS - 1, Math.max(0, Math.floor((ts - start) / step)));
    buckets[idx].changes += 1;
  }

  for (const c of conflicts) {
    const ts = parsePgTimestamp(c.created_at);
    const idx = Math.min(BUCKETS - 1, Math.max(0, Math.floor((ts - start) / step)));
    buckets[idx].conflicts += 1;
  }

  return buckets;
}

function buildSteppedSvgPoints(values: number[], maxVal: number, width = 560, height = 116): {
  line: string;
  area: string;
} {
  const n = values.length;
  if (n === 0) return { line: "", area: "" };
  const topPad = 14;
  const bottomPad = 10;
  const usableHeight = height - topPad - bottomPad;
  const stepW = width / n;

  const coords: string[] = [];
  for (let i = 0; i < n; i++) {
    const ratio = maxVal > 0 ? values[i] / maxVal : 0;
    const y = Math.round(height - bottomPad - ratio * usableHeight);
    const x1 = Math.round(i * stepW);
    const x2 = Math.round((i + 1) * stepW);
    coords.push(`${x1},${y}`, `${x2},${y}`);
  }

  const line = coords.join(" ");
  const area = `0,${height} ${line} ${width},${height}`;
  return { line, area };
}

export function App() {
  const [theme, setTheme] = useState<ThemeMode>(getInitialTheme);
  const [activeNav, setActiveNav] = useState<NavTab>("overview");
  const [serverUrl, setServerUrl] = useState("http://127.0.0.1:8080");
  const [draftServerUrl, setDraftServerUrl] = useState("http://127.0.0.1:8080");
  const [adminToken, setAdminToken] = useState("");
  const [draftAdminToken, setDraftAdminToken] = useState("");
  const [popoverOpen, setPopoverOpen] = useState(false);

  const [autoRefresh, setAutoRefresh] = useState(true);
  const [projectSearch, setProjectSearch] = useState("");
  const [selectedProjectId, setSelectedProjectId] = useState<string | null>(null);
  const [selectedSeq, setSelectedSeq] = useState<number | null>(null);
  const [copied, setCopied] = useState(false);

  const [snapshot, setSnapshot] = useState<StudioSnapshot | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [lastUpdated, setLastUpdated] = useState<string>("—");

  useEffect(() => {
    const root = document.documentElement;
    if (theme === "dark") {
      root.classList.add("dark");
    } else {
      root.classList.remove("dark");
    }
    window.localStorage.setItem("aeon_studio_theme", theme);
  }, [theme]);

  const loadData = useCallback(async () => {
    setLoading(true);
    try {
      const data = await fetchStudioSnapshot(serverUrl, adminToken);
      setSnapshot(data);
      setError(null);
      setLastUpdated(new Date().toLocaleTimeString("en-GB", { hour12: false }));
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to reach aeon-server");
    } finally {
      setLoading(false);
    }
  }, [serverUrl, adminToken]);

  useEffect(() => {
    void loadData();
  }, [loadData]);

  useEffect(() => {
    if (!autoRefresh) return;
    const id = window.setInterval(() => {
      void loadData();
    }, 5000);
    return () => window.clearInterval(id);
  }, [autoRefresh, loadData]);

  const filteredProjects: ProjectSummary[] = useMemo(() => {
    if (!snapshot) return [];
    const q = projectSearch.trim().toLowerCase();
    if (!q) return snapshot.projects;
    return snapshot.projects.filter(
      (p) => p.name.toLowerCase().includes(q) || p.project_id.toLowerCase().includes(q),
    );
  }, [snapshot, projectSearch]);

  const maxRecords = useMemo(() => {
    if (!snapshot || snapshot.projects.length === 0) return 1;
    return Math.max(1, ...snapshot.projects.map((p) => p.record_count));
  }, [snapshot]);

  const visibleChanges: AdminChangeItem[] = useMemo(() => {
    if (!snapshot) return [];
    if (!selectedProjectId) return snapshot.changes;
    return snapshot.changes.filter((c) => c.project_id === selectedProjectId);
  }, [snapshot, selectedProjectId]);

  const replicationBuckets = useMemo(() => {
    const scopedChanges = visibleChanges;
    const scopedConflicts = (snapshot?.conflicts ?? []).filter(
      (c) => !selectedProjectId || c.project_id === selectedProjectId,
    );
    return buildReplicationSeries(scopedChanges, scopedConflicts);
  }, [visibleChanges, snapshot, selectedProjectId]);

  const chartSvg = useMemo(() => {
    const changeVals = replicationBuckets.map((b) => b.changes);
    const conflictVals = replicationBuckets.map((b) => b.conflicts);
    const maxVal = Math.max(1, ...changeVals, ...conflictVals);
    return {
      changes: buildSteppedSvgPoints(changeVals, maxVal),
      conflicts: buildSteppedSvgPoints(conflictVals, maxVal),
      maxVal,
    };
  }, [replicationBuckets]);

  const recordVersionHistory = useMemo(() => {
    const map = new Map<string, number[]>();
    for (const c of [...visibleChanges].reverse()) {
      const key = `${c.project_id}/${c.collection}/${c.record_id}`;
      const list = map.get(key) ?? [];
      list.push(c.result_version);
      map.set(key, list.slice(-8));
    }
    return map;
  }, [visibleChanges]);

  const validatedPct = useMemo(() => {
    const ops = snapshot?.overview.processed_operations ?? 0;
    const totalConflicts = snapshot?.conflicts.length ?? 0;
    const total = ops + totalConflicts;
    if (total === 0) return "100%";
    return `${Math.round((ops / total) * 100)}%`;
  }, [snapshot]);

  const inspectedChange: AdminChangeItem | null = useMemo(() => {
    if (visibleChanges.length === 0) return null;
    if (selectedSeq !== null) {
      const found = visibleChanges.find((c) => c.server_sequence === selectedSeq);
      if (found) return found;
    }
    return visibleChanges[0];
  }, [visibleChanges, selectedSeq]);

  const cleanEndpoint = serverUrl.replace(/^https?:\/\//, "") || "127.0.0.1:8080";
  const isReady = Boolean(snapshot?.ready && !error);
  const latestSeq = snapshot?.changes[0]?.server_sequence ?? 0;

  const handleApplyConfig = () => {
    setServerUrl(draftServerUrl.trim() || "http://127.0.0.1:8080");
    setAdminToken(draftAdminToken);
    setPopoverOpen(false);
  };

  const handleCopyJson = async () => {
    if (!inspectedChange) return;
    await navigator.clipboard.writeText(JSON.stringify(inspectedChange.payload, null, 2));
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1500);
  };

  const navItems: Array<{ id: NavTab; label: string; icon: string; badge?: number }> = [
    { id: "overview", label: "Overview", icon: "dashboard" },
    { id: "projects", label: "Projects", icon: "folder_data" },
    { id: "change-feed", label: "Change Feed", icon: "list_alt" },
    {
      id: "conflicts",
      label: "Conflicts",
      icon: "merge_type",
      badge: snapshot?.overview.open_conflicts ?? 0,
    },
    { id: "settings", label: "Settings", icon: "tune" },
  ];

  return (
    <div className="h-screen w-full overflow-hidden flex bg-light-canvas dark:bg-dark-canvas text-light-on-surface dark:text-dark-on-surface">
      {/* Left Navigation Sidebar (Fixed 220px, locked to viewport) */}
      <aside className="w-[220px] shrink-0 h-screen flex flex-col justify-between bg-light-surface dark:bg-dark-surface border-r border-light-border dark:border-dark-border overflow-y-auto">
        <div>
          {/* Brand Header (56px) */}
          <div className="h-[56px] px-4 flex items-center justify-between border-b border-light-border dark:border-dark-border">
            <div className="flex items-center gap-2">
              <img
                src="/logo.svg"
                alt="AEON logo"
                className="w-7 h-7 shrink-0"
              />
              <span className="font-display text-[14px] font-semibold tracking-tight">
                AEON
              </span>
            </div>
            <span className="px-1.5 py-0.5 rounded-md bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border font-mono text-[10px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
              Studio
            </span>
          </div>

          {/* Primary Navigation */}
          <nav aria-label="Primary navigation" className="p-3 flex flex-col gap-1">
            {navItems.map((item) => {
              const active = activeNav === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  onClick={() => setActiveNav(item.id)}
                  className={`flex items-center justify-between px-3 py-2 rounded-xl text-[13px] font-medium transition-colors ${
                    active
                      ? "bg-light-primary-tint dark:bg-dark-primary-tint text-light-primary-text dark:text-dark-primary-text"
                      : "text-light-on-surface-muted dark:text-dark-on-surface-muted hover:text-light-on-surface dark:hover:text-dark-on-surface hover:bg-light-canvas dark:hover:bg-dark-canvas"
                  }`}
                >
                  <span className="flex items-center gap-2.5">
                    <span className="material-symbols-outlined text-[17px] shrink-0" aria-hidden="true">
                      {item.icon}
                    </span>
                    <span className="whitespace-nowrap">{item.label}</span>
                  </span>
                  {item.badge !== undefined && (
                    <span className="px-1.5 py-0.5 rounded-md bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border font-mono text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted tabular-nums">
                      {item.badge}
                    </span>
                  )}
                </button>
              );
            })}
          </nav>
        </div>

        {/* Bottom Pinned Utility Area */}
        <div className="p-3 border-t border-light-border dark:border-dark-border flex flex-col gap-2.5">
          <div
            role="status"
            className="flex items-center justify-between px-2.5 py-1.5 rounded-xl bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border"
          >
            <span className="flex items-center gap-2 min-w-0">
              <span
                className={`w-2 h-2 rounded-full shrink-0 ${
                  isReady
                    ? "bg-light-status-ready dark:bg-dark-status-ready"
                    : "bg-light-status-error dark:bg-dark-status-error"
                }`}
                aria-hidden="true"
              />
              <span className="font-mono text-[11px] tabular-nums truncate">{cleanEndpoint}</span>
            </span>
            <span
              className={`text-[11px] font-medium shrink-0 ${
                isReady
                  ? "text-light-status-ready dark:text-dark-status-ready"
                  : "text-light-status-error dark:text-dark-status-error"
              }`}
            >
              {isReady ? "Ready" : "Offline"}
            </span>
          </div>

          {/* Segmented Light / Dark Switcher */}
          <div
            role="group"
            aria-label="Theme mode"
            className="grid grid-cols-2 p-1 rounded-xl bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border gap-1"
          >
            <button
              type="button"
              onClick={() => setTheme("light")}
              aria-pressed={theme === "light"}
              className={`flex items-center justify-center gap-1.5 py-1.5 rounded-lg text-[12px] font-medium transition-all ${
                theme === "light"
                  ? "bg-light-surface shadow-pill text-light-on-surface"
                  : "bg-transparent text-dark-on-surface-muted hover:text-dark-on-surface"
              }`}
            >
              <span className="material-symbols-outlined text-[14px]" aria-hidden="true">
                light_mode
              </span>
              <span>Light</span>
            </button>
            <button
              type="button"
              onClick={() => setTheme("dark")}
              aria-pressed={theme === "dark"}
              className={`flex items-center justify-center gap-1.5 py-1.5 rounded-lg text-[12px] font-medium transition-all ${
                theme === "dark"
                  ? "bg-dark-surface shadow-pill text-dark-on-surface"
                  : "bg-transparent text-light-on-surface-muted hover:text-light-on-surface"
              }`}
            >
              <span className="material-symbols-outlined text-[14px]" aria-hidden="true">
                dark_mode
              </span>
              <span>Dark</span>
            </button>
          </div>
        </div>
      </aside>

      {/* Main Content Column (independent scroll area) */}
      <div className="flex-1 min-w-0 h-screen flex flex-col overflow-hidden">
        {/* Top Utility Header (56px) */}
        <header className="h-[56px] shrink-0 px-6 bg-light-surface dark:bg-dark-surface border-b border-light-border dark:border-dark-border flex items-center justify-between gap-4">
          <div className="flex items-center gap-3">
            <h1 className="font-display text-[18px] font-semibold tracking-tight capitalize">
              {activeNav.replace("-", " ")}
            </h1>
            <span className="font-mono text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted tabular-nums">
              Updated {lastUpdated}
            </span>
          </div>

          <div className="flex items-center gap-2 relative">
            <button
              type="button"
              onClick={() => {
                setDraftServerUrl(serverUrl);
                setDraftAdminToken(adminToken);
                setPopoverOpen((v) => !v);
              }}
              aria-expanded={popoverOpen}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-pill text-[12px] font-medium hover:bg-light-surface-subtle dark:hover:bg-dark-surface-subtle transition-colors"
            >
              <span
                className="material-symbols-outlined text-[15px] text-light-on-surface-muted dark:text-dark-on-surface-muted"
                aria-hidden="true"
              >
                dns
              </span>
              <span className="font-mono tabular-nums">{cleanEndpoint}</span>
              <span
                className="material-symbols-outlined text-[15px] text-light-on-surface-muted dark:text-dark-on-surface-muted"
                aria-hidden="true"
              >
                expand_more
              </span>
            </button>

            {popoverOpen && (
              <div className="absolute right-0 top-10 z-30 w-[320px] p-4 rounded-xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-float flex flex-col gap-3">
                <div className="flex items-center justify-between border-b border-light-border dark:border-dark-border pb-2">
                  <span className="font-display text-[13px] font-semibold">Daemon Connection</span>
                  <button
                    type="button"
                    onClick={() => setPopoverOpen(false)}
                    aria-label="Close"
                    className="text-light-on-surface-muted dark:text-dark-on-surface-muted hover:text-light-on-surface dark:hover:text-dark-on-surface"
                  >
                    <span className="material-symbols-outlined text-[16px]">close</span>
                  </button>
                </div>
                <label className="flex flex-col gap-1">
                  <span className="text-[12px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    Server URL
                  </span>
                  <input
                    type="text"
                    value={draftServerUrl}
                    onChange={(e) => setDraftServerUrl(e.target.value)}
                    className="w-full px-2.5 py-1.5 rounded-lg bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border font-mono text-[12px] focus:border-light-primary focus:outline-none"
                  />
                </label>
                <label className="flex flex-col gap-1">
                  <span className="text-[12px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    Admin Token (optional)
                  </span>
                  <input
                    type="password"
                    value={draftAdminToken}
                    onChange={(e) => setDraftAdminToken(e.target.value)}
                    placeholder="aeon_adm_••••••••"
                    className="w-full px-2.5 py-1.5 rounded-lg bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border font-mono text-[12px] focus:border-light-primary focus:outline-none"
                  />
                </label>
                <div className="flex justify-end pt-1">
                  <button
                    type="button"
                    onClick={handleApplyConfig}
                    className="px-3 py-1.5 rounded-lg bg-light-primary dark:bg-dark-primary text-light-on-primary text-[12px] font-medium hover:opacity-90"
                  >
                    Apply Config
                  </button>
                </div>
              </div>
            )}

            <div className="inline-flex items-center gap-2 px-3 py-1.5 rounded-lg bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-pill">
              <span className="text-[12px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                Auto 5s
              </span>
              <button
                type="button"
                role="switch"
                aria-checked={autoRefresh}
                aria-label="Auto refresh 5s"
                onClick={() => setAutoRefresh((v) => !v)}
                className={`relative inline-flex items-center w-8 h-4 rounded-full transition-colors ${
                  autoRefresh
                    ? "bg-light-primary dark:bg-dark-primary"
                    : "bg-light-border dark:bg-dark-border"
                }`}
              >
                <span
                  className={`inline-block w-3 h-3 rounded-full bg-light-on-primary transition-transform ${
                    autoRefresh ? "translate-x-4" : "translate-x-0.5"
                  }`}
                />
              </button>
            </div>

            <button
              type="button"
              onClick={() => void loadData()}
              disabled={loading}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-pill text-[12px] font-medium hover:bg-light-surface-subtle dark:hover:bg-dark-surface-subtle disabled:opacity-50 transition-colors"
            >
              <span
                className="material-symbols-outlined text-[15px] text-light-on-surface-muted dark:text-dark-on-surface-muted"
                aria-hidden="true"
              >
                refresh
              </span>
              <span>{loading ? "Syncing..." : "Refresh"}</span>
            </button>
          </div>
        </header>

        {/* Main Dashboard Body (scrolls independently while sidebar & header stay fixed) */}
        <main className="p-5 flex flex-col gap-4 flex-1 overflow-y-auto">
          {error && (
            <div className="rounded-2xl border border-light-status-error/30 dark:border-dark-status-error/40 bg-light-surface dark:bg-dark-surface px-5 py-3.5 shadow-card flex items-center justify-between gap-4">
              <div>
                <p className="text-[13px] font-medium text-light-status-error dark:text-dark-status-error">
                  Unable to reach AEON server: {error}
                </p>
                <p className="mt-0.5 font-mono text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                  Start the server locally with: cargo run -p aeon-server
                </p>
              </div>
              <button
                type="button"
                onClick={() => void loadData()}
                className="px-3 py-1.5 rounded-lg bg-light-primary text-light-on-primary text-[12px] font-medium shrink-0"
              >
                Retry
              </button>
            </div>
          )}

          {activeNav === "projects" && (
            <ProjectsPage
              projects={snapshot?.projects ?? []}
              onInspectProject={(pid) => {
                setSelectedProjectId(pid);
                setSelectedSeq(null);
                setActiveNav("change-feed");
              }}
            />
          )}

          {activeNav === "change-feed" && (
            <ChangeFeedPage
              changes={snapshot?.changes ?? []}
              projects={snapshot?.projects ?? []}
              selectedProjectId={selectedProjectId}
              onSelectProject={setSelectedProjectId}
            />
          )}

          {activeNav === "conflicts" && (
            <ConflictsPage
              conflicts={snapshot?.conflicts ?? []}
              serverUrl={serverUrl}
              adminToken={adminToken}
              onResolved={loadData}
            />
          )}

          {activeNav === "settings" && (
            <SettingsPage
              serverUrl={serverUrl}
              adminToken={adminToken}
              autoRefresh={autoRefresh}
              theme={theme}
              onSaveConnection={(url, token) => {
                setServerUrl(url);
                setAdminToken(token);
              }}
              onToggleAutoRefresh={() => setAutoRefresh((v) => !v)}
              onChangeTheme={setTheme}
            />
          )}

          {activeNav === "overview" && (
            <>
          {/* Unified 5-Column Metric Strip */}
          <section
            aria-label="Cluster telemetry summary"
            className="grid grid-cols-2 lg:grid-cols-5 rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card divide-y lg:divide-y-0 lg:divide-x divide-light-border dark:divide-dark-border"
          >
            <div className="px-5 py-4 flex flex-col gap-1.5">
              <span className="text-[12px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                Projects
              </span>
              <span className="font-display text-[28px] font-normal tracking-tight leading-none tabular-nums">
                {(snapshot?.overview.projects ?? 0).toLocaleString()}
              </span>
              <div className="flex items-center gap-1.5 pt-0.5">
                <span className="inline-flex items-center px-1.5 py-0.5 rounded bg-light-status-ready-bg dark:bg-dark-status-ready-bg text-light-status-ready dark:text-dark-status-ready text-[11px] font-medium">
                  isolated
                </span>
                <span className="text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                  per-tenant scope
                </span>
              </div>
            </div>

            <div className="px-5 py-4 flex flex-col gap-1.5">
              <span className="text-[12px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                Registered Devices
              </span>
              <span className="font-display text-[28px] font-normal tracking-tight leading-none tabular-nums">
                {(snapshot?.overview.devices ?? 0).toLocaleString()}
              </span>
              <div className="flex items-center gap-1.5 pt-0.5">
                <span className="inline-flex items-center px-1.5 py-0.5 rounded bg-light-status-ready-bg dark:bg-dark-status-ready-bg text-light-status-ready dark:text-dark-status-ready text-[11px] font-medium tabular-nums">
                  SQLite WAL
                </span>
                <span className="text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                  offline nodes
                </span>
              </div>
            </div>

            <div className="px-5 py-4 flex flex-col gap-1.5">
              <span className="text-[12px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                Server Records
              </span>
              <span className="font-display text-[28px] font-normal tracking-tight leading-none tabular-nums">
                {(snapshot?.overview.records ?? 0).toLocaleString()}
              </span>
              <div className="flex items-center gap-1.5 pt-0.5">
                <span className="inline-flex items-center px-1.5 py-0.5 rounded bg-light-status-info-bg dark:bg-dark-status-info-bg text-light-status-info dark:text-dark-status-info text-[11px] font-medium">
                  JSONB
                </span>
                <span className="text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                  authoritative state
                </span>
              </div>
            </div>

            <div className="px-5 py-4 flex flex-col gap-1.5">
              <span className="text-[12px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                Change Log
              </span>
              <span className="font-display text-[28px] font-normal tracking-tight leading-none tabular-nums">
                {(snapshot?.overview.changes ?? 0).toLocaleString()}
              </span>
              <div className="flex items-center gap-1.5 pt-0.5">
                <span className="inline-flex items-center px-1.5 py-0.5 rounded bg-light-primary-tint dark:bg-dark-primary-tint text-light-primary-text dark:text-dark-primary-text font-mono text-[11px] font-medium tabular-nums">
                  #{latestSeq}
                </span>
                <span className="text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                  latest seq
                </span>
              </div>
            </div>

            <div className="px-5 py-4 flex flex-col gap-1.5">
              <span className="text-[12px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                Processed Ops
              </span>
              <span className="font-display text-[28px] font-normal tracking-tight leading-none tabular-nums">
                {(snapshot?.overview.processed_operations ?? 0).toLocaleString()}
              </span>
              <div className="flex items-center gap-1.5 pt-0.5">
                <span className="inline-flex items-center px-1.5 py-0.5 rounded bg-light-status-ready-bg dark:bg-dark-status-ready-bg text-light-status-ready dark:text-dark-status-ready text-[11px] font-medium">
                  idempotent
                </span>
                <span className="text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                  deduped
                </span>
              </div>
            </div>
          </section>

          {/* Middle Analytical Row (7 / 5 Asymmetric Split) */}
          <section className="grid grid-cols-1 lg:grid-cols-12 gap-4">
            {/* Left (7 cols): Replication Throughput & Sync Pipeline */}
            <div className="lg:col-span-7 rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card p-5 flex flex-col justify-between gap-4">
              <div className="flex items-center justify-between gap-4">
                <div className="flex items-center gap-3">
                  <h2 className="font-display text-[15px] font-medium">Replication Pipeline</h2>
                  <span className="px-2 py-0.5 rounded-md bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border font-mono text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted tabular-nums">
                    at-least-once · idempotent
                  </span>
                </div>
                <div className="flex items-center gap-4">
                  <span className="inline-flex items-center gap-1.5 text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    <span className="w-2.5 h-2.5 rounded-sm bg-light-status-info dark:bg-dark-status-info" />
                    <span>Changes ({visibleChanges.length})</span>
                  </span>
                  <span className="inline-flex items-center gap-1.5 text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    <span className="w-2.5 h-2.5 rounded-sm bg-light-chart-pull dark:bg-dark-chart-pull" />
                    <span>
                      Conflicts (
                      {(snapshot?.conflicts ?? []).filter(
                        (c) => !selectedProjectId || c.project_id === selectedProjectId,
                      ).length}
                      )
                    </span>
                  </span>
                </div>
              </div>

              <div className="w-full">
                <svg
                  viewBox="0 0 560 116"
                  className="w-full h-[116px] overflow-visible"
                  aria-label="Live replication throughput chart"
                >
                  <defs>
                    <linearGradient id="pushFill" x1="0" y1="0" x2="0" y2="1">
                      <stop
                        offset="0%"
                        stopColor={theme === "dark" ? "#38BDF8" : "#0369A1"}
                        stopOpacity={theme === "dark" ? "0.22" : "0.16"}
                      />
                      <stop
                        offset="100%"
                        stopColor={theme === "dark" ? "#38BDF8" : "#0369A1"}
                        stopOpacity="0"
                      />
                    </linearGradient>
                    <linearGradient id="pullFill" x1="0" y1="0" x2="0" y2="1">
                      <stop
                        offset="0%"
                        stopColor={theme === "dark" ? "#A78BFA" : "#7C3AED"}
                        stopOpacity={theme === "dark" ? "0.18" : "0.12"}
                      />
                      <stop
                        offset="100%"
                        stopColor={theme === "dark" ? "#A78BFA" : "#7C3AED"}
                        stopOpacity="0"
                      />
                    </linearGradient>
                  </defs>
                  <line
                    x1="0"
                    y1="24"
                    x2="560"
                    y2="24"
                    stroke="currentColor"
                    strokeOpacity="0.1"
                    strokeDasharray="3 3"
                    className="text-light-on-surface-muted dark:text-dark-on-surface-muted"
                  />
                  <line
                    x1="0"
                    y1="68"
                    x2="560"
                    y2="68"
                    stroke="currentColor"
                    strokeOpacity="0.1"
                    strokeDasharray="3 3"
                    className="text-light-on-surface-muted dark:text-dark-on-surface-muted"
                  />
                  <polygon fill="url(#pushFill)" points={chartSvg.changes.area} />
                  <polyline
                    fill="none"
                    stroke={theme === "dark" ? "#38BDF8" : "#0369A1"}
                    strokeWidth="1.75"
                    points={chartSvg.changes.line}
                  />
                  <polygon fill="url(#pullFill)" points={chartSvg.conflicts.area} />
                  <polyline
                    fill="none"
                    stroke={theme === "dark" ? "#A78BFA" : "#7C3AED"}
                    strokeWidth="1.75"
                    points={chartSvg.conflicts.line}
                  />
                  {replicationBuckets.map((b, i) => (
                    <rect
                      key={i}
                      x={i * (560 / replicationBuckets.length)}
                      y={0}
                      width={560 / replicationBuckets.length}
                      height={116}
                      fill="transparent"
                    >
                      <title>
                        {`${b.label} — Changes: ${b.changes}, Conflicts: ${b.conflicts}`}
                      </title>
                    </rect>
                  ))}
                </svg>
                <div className="flex items-center justify-between pt-2 border-t border-light-border dark:border-dark-border font-mono text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted tabular-nums">
                  <span>{replicationBuckets[0]?.label ?? "—"}</span>
                  <span>{replicationBuckets[2]?.label ?? "—"}</span>
                  <span>{replicationBuckets[4]?.label ?? "—"}</span>
                  <span>{replicationBuckets[6]?.label ?? "—"}</span>
                  <span>{lastUpdated}</span>
                </div>
              </div>

              <div className="grid grid-cols-2 sm:grid-cols-4 gap-2.5 pt-1">
                <div className="px-3 py-2 rounded-xl bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border flex items-center justify-between">
                  <span className="text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    Ingested
                  </span>
                  <span className="font-mono text-[12px] font-semibold tabular-nums">
                    {snapshot?.overview.processed_operations ?? 0}
                  </span>
                </div>
                <div className="px-3 py-2 rounded-xl bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border flex items-center justify-between">
                  <span className="text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    Accepted
                  </span>
                  <span className="font-mono text-[12px] font-semibold text-light-status-ready dark:text-dark-status-ready tabular-nums">
                    {validatedPct}
                  </span>
                </div>
                <div className="px-3 py-2 rounded-xl bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border flex items-center justify-between">
                  <span className="text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    Stored
                  </span>
                  <span className="font-mono text-[12px] font-semibold tabular-nums">
                    {snapshot?.overview.records ?? 0}
                  </span>
                </div>
                <div className="px-3 py-2 rounded-xl bg-light-primary-tint dark:bg-dark-primary-tint border border-light-primary-border dark:border-dark-border flex items-center justify-between">
                  <span className="text-[11px] font-medium text-light-primary-text dark:text-dark-primary-text">
                    Devices
                  </span>
                  <span className="font-mono text-[12px] font-semibold text-light-primary-text dark:text-dark-primary-text tabular-nums">
                    {snapshot?.overview.devices ?? 0}
                  </span>
                </div>
              </div>
            </div>

            {/* Right (5 cols): Projects Directory */}
            <div className="lg:col-span-5 rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card p-5 flex flex-col gap-3">
              <div className="flex items-center justify-between gap-2">
                <h2 className="font-display text-[15px] font-medium">Projects</h2>
                <div className="flex items-center gap-2">
                  {selectedProjectId && (
                    <button
                      type="button"
                      onClick={() => {
                        setSelectedProjectId(null);
                        setSelectedSeq(null);
                      }}
                      className="text-[11px] font-medium text-light-primary-text dark:text-dark-primary-text hover:underline"
                    >
                      Clear filter
                    </button>
                  )}
                  <span className="font-mono text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted tabular-nums">
                    {snapshot?.overview.projects ?? 0} total
                  </span>
                </div>
              </div>

              <label className="relative flex items-center w-full">
                <span className="sr-only">Filter projects</span>
                <span
                  className="material-symbols-outlined absolute left-3 text-[15px] text-light-on-surface-muted dark:text-dark-on-surface-muted pointer-events-none"
                  aria-hidden="true"
                >
                  search
                </span>
                <input
                  type="search"
                  value={projectSearch}
                  onChange={(e) => setProjectSearch(e.target.value)}
                  placeholder="Filter project or ID..."
                  className="w-full pl-9 pr-3 py-1.5 rounded-lg bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border text-[12px] placeholder:text-light-on-surface-muted dark:placeholder:text-dark-on-surface-muted focus:border-light-primary focus:outline-none"
                />
              </label>

              <div className="flex flex-col gap-2 pt-0.5 max-h-[245px] overflow-y-auto pr-0.5">
                {filteredProjects.length === 0 ? (
                  <p className="py-8 text-center text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    No projects found. Create one via aeon-cli.
                  </p>
                ) : (
                  filteredProjects.slice(0, 12).map((p) => {
                    const isActive = p.project_id === selectedProjectId;
                    const pct = Math.max(8, Math.min(100, Math.round((p.record_count / maxRecords) * 100)));
                    return (
                      <button
                        key={p.project_id}
                        type="button"
                        onClick={() => {
                          setSelectedProjectId(isActive ? null : p.project_id);
                          setSelectedSeq(null);
                        }}
                        className={`w-full text-left px-3 py-2.5 rounded-xl border transition-all flex flex-col gap-1.5 ${
                          isActive
                            ? "bg-light-primary-tint dark:bg-dark-primary-tint border-light-primary-border dark:border-dark-border"
                            : "bg-light-canvas dark:bg-dark-canvas border-light-border dark:border-dark-border hover:bg-light-surface-subtle dark:hover:bg-dark-surface-subtle"
                        }`}
                      >
                        <div className="flex items-center justify-between gap-2">
                          <div className="flex items-center gap-2 min-w-0">
                            <span className="w-6 h-6 rounded-md bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border font-mono text-[10px] font-semibold flex items-center justify-center shrink-0">
                              {projectMonogram(p.name)}
                            </span>
                            <div className="min-w-0">
                              <div
                                className={`text-[12px] font-medium truncate ${
                                  isActive
                                    ? "text-light-primary-text dark:text-dark-primary-text"
                                    : ""
                                }`}
                              >
                                {p.name}
                              </div>
                              <div className="font-mono text-[10px] text-light-on-surface-muted dark:text-dark-on-surface-muted truncate">
                                {p.project_id}
                              </div>
                            </div>
                          </div>
                          <div className="flex items-center gap-2 font-mono text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted tabular-nums shrink-0">
                            <span>{p.device_count} dev</span>
                            <span>·</span>
                            <span className="text-light-on-surface dark:text-dark-on-surface font-medium">
                              {p.record_count} rec
                            </span>
                          </div>
                        </div>
                        <div className="w-full h-1 rounded-full bg-light-border dark:bg-dark-border overflow-hidden">
                          <div
                            className={`h-full rounded-full ${
                              isActive
                                ? "bg-light-primary dark:bg-dark-primary"
                                : "bg-light-status-info dark:bg-dark-status-info"
                            }`}
                            style={{ width: `${pct}%` }}
                          />
                        </div>
                      </button>
                    );
                  })
                )}
              </div>
            </div>
          </section>

          {/* Bottom Workspace: Ordered Change Feed (7 cols) + Payload Inspector (5 cols) */}
          <section className="grid grid-cols-1 lg:grid-cols-12 gap-4 items-stretch">
            <div className="lg:col-span-7 rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card flex flex-col overflow-hidden">
              <div className="px-5 py-3.5 border-b border-light-border dark:border-dark-border flex items-center justify-between gap-4">
                <div className="flex items-center gap-2.5 min-w-0">
                  <h2 className="font-display text-[15px] font-medium shrink-0">
                    Ordered Change Feed
                  </h2>
                  <span className="px-2 py-0.5 rounded-md border border-light-border dark:border-dark-border bg-light-canvas dark:bg-dark-canvas font-mono text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted truncate">
                    {selectedProjectId ?? "all_projects"}
                  </span>
                </div>
                <span className="font-mono text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted tabular-nums shrink-0">
                  {visibleChanges.length} changes
                </span>
              </div>

              <div className="w-full overflow-x-auto max-h-[360px] overflow-y-auto flex-1">
                <table className="w-full text-left border-collapse">
                  <thead className="sticky top-0 bg-light-surface dark:bg-dark-surface">
                    <tr className="border-b border-light-border dark:border-dark-border">
                      <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                        Sequence
                      </th>
                      <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                        Collection &amp; Record
                      </th>
                      <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                        Version
                      </th>
                      <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                        Timestamp
                      </th>
                      <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted text-right">
                        Activity
                      </th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-light-border dark:divide-dark-border">
                    {visibleChanges.length === 0 ? (
                      <tr>
                        <td
                          colSpan={5}
                          className="px-4 py-8 text-center text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted"
                        >
                          No committed changes found for this selection.
                        </td>
                      </tr>
                    ) : (
                      visibleChanges.map((c) => {
                        const isSelected = inspectedChange?.server_sequence === c.server_sequence;
                        const recKey = `${c.project_id}/${c.collection}/${c.record_id}`;
                        const versions = recordVersionHistory.get(recKey) ?? [c.result_version];
                        const maxVer = Math.max(1, ...versions);
                        return (
                          <tr
                            key={c.server_sequence}
                            aria-selected={isSelected}
                            onClick={() => setSelectedSeq(c.server_sequence)}
                            className={`cursor-pointer transition-colors ${
                              isSelected
                                ? "bg-light-primary-tint dark:bg-dark-primary-tint"
                                : "hover:bg-light-surface-subtle dark:hover:bg-dark-surface-subtle"
                            }`}
                          >
                            <td
                              className={`px-4 py-3 font-mono text-[12px] tabular-nums ${
                                isSelected
                                  ? "text-light-primary-text dark:text-dark-primary-text font-semibold"
                                  : "text-light-on-surface-muted dark:text-dark-on-surface-muted"
                              }`}
                            >
                              #{c.server_sequence}
                            </td>
                            <td className="px-4 py-3 font-mono text-[12px]">
                              {c.collection}/{c.record_id}
                            </td>
                            <td className="px-4 py-3 font-mono text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted tabular-nums">
                              v{c.result_version}
                            </td>
                            <td className="px-4 py-3 font-mono text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted tabular-nums">
                              {formatShortTime(c.created_at)}
                            </td>
                            <td className="px-4 py-3 text-right">
                              <div
                                className="inline-flex items-end gap-[2px] h-4"
                                title={`Version history: ${versions.map((v) => `v${v}`).join(" → ")}`}
                              >
                                {versions.map((v, i) => (
                                  <span
                                    key={i}
                                    className={`w-[3px] rounded-full ${
                                      v === c.result_version
                                        ? "bg-light-primary dark:bg-dark-primary"
                                        : "bg-light-status-ready dark:bg-dark-status-ready"
                                    }`}
                                    style={{
                                      height: `${Math.max(4, Math.round((v / maxVer) * 16))}px`,
                                    }}
                                  />
                                ))}
                              </div>
                            </td>
                          </tr>
                        );
                      })
                    )}
                  </tbody>
                </table>
              </div>
            </div>

            {/* Right (5 cols): Payload Inspector */}
            <div className="lg:col-span-5 rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card flex flex-col overflow-hidden">
              <div className="px-5 py-3.5 border-b border-light-border dark:border-dark-border flex items-center justify-between gap-3">
                <div className="flex items-center gap-2">
                  <span className="w-6 h-6 rounded-md bg-light-status-info-bg dark:bg-dark-status-info-bg text-light-status-info dark:text-dark-status-info flex items-center justify-center shrink-0">
                    <span className="material-symbols-outlined text-[14px]" aria-hidden="true">
                      data_object
                    </span>
                  </span>
                  <h2 className="font-display text-[15px] font-medium">Payload Inspector</h2>
                  {inspectedChange && (
                    <span className="px-1.5 py-0.5 rounded bg-light-primary-tint dark:bg-dark-primary-tint text-light-primary-text dark:text-dark-primary-text font-mono text-[11px] font-medium tabular-nums">
                      #{inspectedChange.server_sequence}
                    </span>
                  )}
                </div>
                <button
                  type="button"
                  disabled={!inspectedChange}
                  onClick={() => void handleCopyJson()}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted hover:text-light-on-surface dark:hover:text-dark-on-surface shadow-pill disabled:opacity-40"
                >
                  <span className="material-symbols-outlined text-[13px]" aria-hidden="true">
                    content_copy
                  </span>
                  <span>{copied ? "Copied" : "Copy JSON"}</span>
                </button>
              </div>

              {inspectedChange ? (
                <div className="p-4 flex flex-col gap-3 flex-1">
                  <div className="grid grid-cols-2 gap-2">
                    <div className="px-3 py-2 rounded-xl bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border flex flex-col gap-0.5">
                      <span className="text-[10px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted uppercase tracking-wider">
                        operation_id
                      </span>
                      <span className="font-mono text-[11px] truncate">
                        {inspectedChange.operation_id}
                      </span>
                    </div>
                    <div className="px-3 py-2 rounded-xl bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border flex flex-col gap-0.5">
                      <span className="text-[10px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted uppercase tracking-wider">
                        project_id
                      </span>
                      <span className="font-mono text-[11px] truncate">
                        {inspectedChange.project_id}
                      </span>
                    </div>
                  </div>
                  <JsonHighlighted value={inspectedChange.payload} />
                </div>
              ) : (
                <div className="p-8 text-center text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                  Select a change row to inspect its JSON payload.
                </div>
              )}
            </div>
          </section>
            </>
          )}
        </main>
      </div>
    </div>
  );
}

export default App;
