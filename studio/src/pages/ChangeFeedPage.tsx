import { useMemo, useState } from "react";
import type { AdminChangeItem, ProjectSummary } from "../api";
import { JsonHighlighted } from "../components/JsonHighlighted";

interface ChangeFeedPageProps {
  changes: AdminChangeItem[];
  projects: ProjectSummary[];
  selectedProjectId: string | null;
  onSelectProject: (projectId: string | null) => void;
}

export function ChangeFeedPage({
  changes,
  projects,
  selectedProjectId,
  onSelectProject,
}: ChangeFeedPageProps) {
  const [search, setSearch] = useState("");
  const [selectedSeq, setSelectedSeq] = useState<number | null>(null);
  const [copied, setCopied] = useState(false);

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase();
    return changes.filter((c) => {
      if (selectedProjectId && c.project_id !== selectedProjectId) return false;
      if (!q) return true;
      return (
        c.collection.toLowerCase().includes(q) ||
        c.record_id.toLowerCase().includes(q) ||
        c.operation_id.toLowerCase().includes(q) ||
        String(c.server_sequence).includes(q)
      );
    });
  }, [changes, selectedProjectId, search]);

  const inspected = useMemo(() => {
    if (filtered.length === 0) return null;
    if (selectedSeq !== null) {
      const match = filtered.find((c) => c.server_sequence === selectedSeq);
      if (match) return match;
    }
    return filtered[0];
  }, [filtered, selectedSeq]);

  const handleCopy = async () => {
    if (!inspected) return;
    await navigator.clipboard.writeText(JSON.stringify(inspected.payload, null, 2));
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1500);
  };

  return (
    <div className="flex flex-col gap-4">
      <div className="rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card px-5 py-3.5 flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap items-center gap-3">
          <label className="relative flex items-center w-64">
            <span className="sr-only">Search change feed</span>
            <span
              className="material-symbols-outlined absolute left-3 text-[15px] text-light-on-surface-muted dark:text-dark-on-surface-muted pointer-events-none"
              aria-hidden="true"
            >
              search
            </span>
            <input
              type="search"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder="Search collection, record, or op ID..."
              className="w-full pl-9 pr-3 py-1.5 rounded-lg bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border text-[12px] focus:border-light-primary focus:outline-none"
            />
          </label>

          <select
            value={selectedProjectId ?? ""}
            onChange={(e) => {
              onSelectProject(e.target.value || null);
              setSelectedSeq(null);
            }}
            className="px-3 py-1.5 rounded-lg bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border font-mono text-[12px] focus:border-light-primary focus:outline-none"
          >
            <option value="">All Projects ({projects.length})</option>
            {projects.map((p) => (
              <option key={p.project_id} value={p.project_id}>
                {p.name} ({p.project_id.slice(0, 14)}...)
              </option>
            ))}
          </select>
        </div>

        <span className="font-mono text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted tabular-nums">
          {filtered.length} committed changes
        </span>
      </div>

      <div className="grid grid-cols-1 lg:grid-cols-12 gap-4 items-stretch">
        <div className="lg:col-span-7 rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card overflow-hidden">
          <div className="max-h-[600px] overflow-y-auto overflow-x-auto">
            <table className="w-full text-left border-collapse">
              <thead className="sticky top-0 bg-light-surface dark:bg-dark-surface">
                <tr className="border-b border-light-border dark:border-dark-border">
                  <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    Seq
                  </th>
                  <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    Collection &amp; Record
                  </th>
                  <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    Ver
                  </th>
                  <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    Created At
                  </th>
                </tr>
              </thead>
              <tbody className="divide-y divide-light-border dark:divide-dark-border">
                {filtered.length === 0 ? (
                  <tr>
                    <td
                      colSpan={4}
                      className="px-4 py-10 text-center text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted"
                    >
                      No changes match this filter.
                    </td>
                  </tr>
                ) : (
                  filtered.map((c) => {
                    const active = inspected?.server_sequence === c.server_sequence;
                    return (
                      <tr
                        key={c.server_sequence}
                        onClick={() => setSelectedSeq(c.server_sequence)}
                        className={`cursor-pointer transition-colors ${
                          active
                            ? "bg-light-primary-tint dark:bg-dark-primary-tint"
                            : "hover:bg-light-surface-subtle dark:hover:bg-dark-surface-subtle"
                        }`}
                      >
                        <td
                          className={`px-4 py-3 font-mono text-[12px] tabular-nums ${
                            active
                              ? "text-light-primary-text dark:text-dark-primary-text font-semibold"
                              : "text-light-on-surface-muted dark:text-dark-on-surface-muted"
                          }`}
                        >
                          #{c.server_sequence}
                        </td>
                        <td className="px-4 py-3 font-mono text-[12px]">
                          <div>
                            {c.collection}/{c.record_id}
                          </div>
                          <div className="text-[10px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                            {c.project_id}
                          </div>
                        </td>
                        <td className="px-4 py-3 font-mono text-[12px] tabular-nums text-light-on-surface-muted dark:text-dark-on-surface-muted">
                          v{c.result_version}
                        </td>
                        <td className="px-4 py-3 font-mono text-[11px] tabular-nums text-light-on-surface-muted dark:text-dark-on-surface-muted">
                          {c.created_at.slice(0, 19)}
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>
        </div>

        <div className="lg:col-span-5 rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card flex flex-col overflow-hidden">
          <div className="px-5 py-3.5 border-b border-light-border dark:border-dark-border flex items-center justify-between gap-2">
            <div className="flex items-center gap-2">
              <h2 className="font-display text-[15px] font-medium">Payload Inspector</h2>
              {inspected && (
                <span className="px-1.5 py-0.5 rounded bg-light-primary-tint dark:bg-dark-primary-tint text-light-primary-text dark:text-dark-primary-text font-mono text-[11px] font-medium tabular-nums">
                  #{inspected.server_sequence}
                </span>
              )}
            </div>
            <button
              type="button"
              disabled={!inspected}
              onClick={() => void handleCopy()}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted hover:text-light-on-surface dark:hover:text-dark-on-surface shadow-pill disabled:opacity-40"
            >
              <span className="material-symbols-outlined text-[13px]" aria-hidden="true">
                content_copy
              </span>
              <span>{copied ? "Copied" : "Copy JSON"}</span>
            </button>
          </div>

          {inspected ? (
            <div className="p-4 flex flex-col gap-3 flex-1">
              <div className="grid grid-cols-2 gap-2">
                <div className="px-3 py-2 rounded-xl bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border">
                  <span className="block text-[10px] uppercase tracking-wider text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    operation_id
                  </span>
                  <span className="font-mono text-[11px] break-all">{inspected.operation_id}</span>
                </div>
                <div className="px-3 py-2 rounded-xl bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border">
                  <span className="block text-[10px] uppercase tracking-wider text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    project_id
                  </span>
                  <span className="font-mono text-[11px] break-all">{inspected.project_id}</span>
                </div>
              </div>
              <JsonHighlighted value={inspected.payload} />
            </div>
          ) : (
            <div className="p-10 text-center text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
              Select a change from the feed to inspect its payload.
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
