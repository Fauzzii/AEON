import { useMemo, useState } from "react";
import type { ProjectSummary } from "../api";

interface ProjectsPageProps {
  projects: ProjectSummary[];
  onInspectProject: (projectId: string) => void;
}

function monogram(name: string): string {
  const words = name
    .trim()
    .split(/[\s_-]+/)
    .filter(Boolean);
  if (words.length >= 2) return `${words[0][0]}${words[1][0]}`.toUpperCase();
  return name.slice(0, 2).toUpperCase() || "PR";
}

export function ProjectsPage({ projects, onInspectProject }: ProjectsPageProps) {
  const [query, setQuery] = useState("");

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return projects;
    return projects.filter(
      (p) => p.name.toLowerCase().includes(q) || p.project_id.toLowerCase().includes(q),
    );
  }, [projects, query]);

  return (
    <div className="flex flex-col gap-4">
      <div className="rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card p-5 flex flex-wrap items-center justify-between gap-4">
        <div>
          <h2 className="font-display text-[15px] font-medium">Registered Projects</h2>
          <p className="mt-0.5 text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
            Every project enforces strict tenant isolation across devices, records, and cursors.
          </p>
        </div>
        <div className="px-3 py-2 rounded-xl bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border font-mono text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
          cargo run -p aeon-cli -- project create --name &quot;My App&quot;
        </div>
      </div>

      <div className="rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card overflow-hidden">
        <div className="px-5 py-3.5 border-b border-light-border dark:border-dark-border flex flex-wrap items-center justify-between gap-3">
          <label className="relative flex items-center w-full sm:w-80">
            <span className="sr-only">Search projects</span>
            <span
              className="material-symbols-outlined absolute left-3 text-[15px] text-light-on-surface-muted dark:text-dark-on-surface-muted pointer-events-none"
              aria-hidden="true"
            >
              search
            </span>
            <input
              type="search"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search by project name or ID..."
              className="w-full pl-9 pr-3 py-1.5 rounded-lg bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border text-[12px] placeholder:text-light-on-surface-muted dark:placeholder:text-dark-on-surface-muted focus:border-light-primary focus:outline-none"
            />
          </label>
          <span className="font-mono text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted tabular-nums">
            {filtered.length} of {projects.length} shown
          </span>
        </div>

        <div className="overflow-x-auto">
          <table className="w-full text-left border-collapse">
            <thead>
              <tr className="border-b border-light-border dark:border-dark-border">
                <th className="px-5 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                  Project
                </th>
                <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                  Project ID
                </th>
                <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                  Devices
                </th>
                <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                  Records
                </th>
                <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                  Created At
                </th>
                <th className="px-5 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted text-right">
                  Action
                </th>
              </tr>
            </thead>
            <tbody className="divide-y divide-light-border dark:divide-dark-border">
              {filtered.length === 0 ? (
                <tr>
                  <td
                    colSpan={6}
                    className="px-5 py-10 text-center text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted"
                  >
                    No projects match your filter.
                  </td>
                </tr>
              ) : (
                filtered.map((p) => (
                  <tr
                    key={p.project_id}
                    className="hover:bg-light-surface-subtle dark:hover:bg-dark-surface-subtle transition-colors"
                  >
                    <td className="px-5 py-3">
                      <div className="flex items-center gap-2.5">
                        <span className="w-7 h-7 rounded-md bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border font-mono text-[10px] font-semibold flex items-center justify-center shrink-0">
                          {monogram(p.name)}
                        </span>
                        <span className="text-[13px] font-medium">{p.name}</span>
                      </div>
                    </td>
                    <td className="px-4 py-3 font-mono text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                      {p.project_id}
                    </td>
                    <td className="px-4 py-3 font-mono text-[12px] tabular-nums">{p.device_count}</td>
                    <td className="px-4 py-3 font-mono text-[12px] tabular-nums">{p.record_count}</td>
                    <td className="px-4 py-3 font-mono text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted tabular-nums">
                      {p.created_at.slice(0, 19)}
                    </td>
                    <td className="px-5 py-3 text-right">
                      <button
                        type="button"
                        onClick={() => onInspectProject(p.project_id)}
                        className="inline-flex items-center gap-1 px-2.5 py-1 rounded-lg bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border text-[11px] font-medium hover:border-light-primary dark:hover:border-dark-primary transition-colors"
                      >
                        <span>Inspect Feed</span>
                        <span className="material-symbols-outlined text-[13px]" aria-hidden="true">
                          arrow_forward
                        </span>
                      </button>
                    </td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </div>
      </div>
    </div>
  );
}
