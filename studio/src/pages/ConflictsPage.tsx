import { useMemo, useState } from "react";
import {
  resolveConflict,
  type AdminConflictItem,
  type ConflictResolutionStrategy,
} from "../api";
import { JsonHighlighted } from "../components/JsonHighlighted";

interface ConflictsPageProps {
  conflicts: AdminConflictItem[];
  serverUrl: string;
  adminToken: string;
  onResolved: () => Promise<void>;
}

type StatusFilter = "all" | "open" | "resolved";

export function ConflictsPage({
  conflicts,
  serverUrl,
  adminToken,
  onResolved,
}: ConflictsPageProps) {
  const [filter, setFilter] = useState<StatusFilter>("all");
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [busyStrategy, setBusyStrategy] = useState<ConflictResolutionStrategy | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const openCount = useMemo(
    () => conflicts.filter((c) => c.status === "open").length,
    [conflicts],
  );

  const visibleConflicts = useMemo(() => {
    if (filter === "all") return conflicts;
    return conflicts.filter((c) => c.status === filter);
  }, [conflicts, filter]);

  const activeConflict = useMemo(() => {
    if (visibleConflicts.length === 0) return null;
    if (selectedId !== null) {
      const found = visibleConflicts.find((c) => c.conflict_id === selectedId);
      if (found) return found;
    }
    return visibleConflicts[0];
  }, [visibleConflicts, selectedId]);

  const handleResolve = async (strategy: ConflictResolutionStrategy) => {
    if (!activeConflict || activeConflict.status !== "open") return;
    setBusyStrategy(strategy);
    setActionError(null);
    try {
      await resolveConflict(serverUrl, adminToken, activeConflict.conflict_id, strategy);
      await onResolved();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : "Failed to resolve conflict");
    } finally {
      setBusyStrategy(null);
    }
  };

  return (
    <div className="flex flex-col gap-4">
      {/* Summary Header */}
      <div className="rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card px-5 py-4 flex flex-wrap items-center justify-between gap-4">
        <div className="flex items-center gap-3.5">
          <div
            className={`w-10 h-10 rounded-xl flex items-center justify-center shrink-0 ${
              openCount === 0
                ? "bg-light-status-ready-bg dark:bg-dark-status-ready-bg text-light-status-ready dark:text-dark-status-ready"
                : "bg-light-primary-tint dark:bg-dark-primary-tint text-light-primary-text dark:text-dark-primary-text"
            }`}
          >
            <span className="material-symbols-outlined text-[20px]" aria-hidden="true">
              {openCount === 0 ? "verified" : "merge_type"}
            </span>
          </div>
          <div>
            <h2 className="font-display text-[15px] font-semibold">
              {openCount === 0
                ? "Zero Unresolved Conflicts"
                : `${openCount} Open Conflict${openCount === 1 ? "" : "s"} Awaiting Resolution`}
            </h2>
            <p className="text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
              Compare stale client mutations against authoritative PostgreSQL state and resolve directly.
            </p>
          </div>
        </div>

        <div className="flex items-center gap-1.5 bg-light-canvas dark:bg-dark-canvas p-1 rounded-xl border border-light-border dark:border-dark-border">
          {(["all", "open", "resolved"] as StatusFilter[]).map((tab) => (
            <button
              key={tab}
              type="button"
              onClick={() => {
                setFilter(tab);
                setSelectedId(null);
              }}
              className={`px-3 py-1 rounded-lg text-[12px] font-medium capitalize transition-colors ${
                filter === tab
                  ? "bg-light-surface dark:bg-dark-surface text-light-on-surface dark:text-dark-on-surface shadow-pill"
                  : "text-light-on-surface-muted dark:text-dark-on-surface-muted hover:text-light-on-surface dark:hover:text-dark-on-surface"
              }`}
            >
              {tab}
            </button>
          ))}
        </div>
      </div>

      {actionError && (
        <div className="rounded-xl px-4 py-3 bg-red-500/10 border border-red-500/30 text-red-500 text-[12px] font-mono">
          {actionError}
        </div>
      )}

      {/* Split Table + Diff Inspector */}
      <div className="grid grid-cols-1 lg:grid-cols-12 gap-4 items-stretch">
        <div className="lg:col-span-5 rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card overflow-hidden">
          <div className="max-h-[560px] overflow-y-auto overflow-x-auto">
            <table className="w-full text-left border-collapse">
              <thead className="sticky top-0 bg-light-surface dark:bg-dark-surface border-b border-light-border dark:border-dark-border">
                <tr>
                  <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    Record
                  </th>
                  <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    Versions
                  </th>
                  <th className="px-4 py-2.5 text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted text-right">
                    Status
                  </th>
                </tr>
              </thead>
              <tbody className="divide-y divide-light-border dark:divide-dark-border">
                {visibleConflicts.length === 0 ? (
                  <tr>
                    <td
                      colSpan={3}
                      className="px-4 py-10 text-center text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted"
                    >
                      No conflict events match this filter.
                    </td>
                  </tr>
                ) : (
                  visibleConflicts.map((item) => {
                    const selected = activeConflict?.conflict_id === item.conflict_id;
                    return (
                      <tr
                        key={item.conflict_id}
                        onClick={() => {
                          setSelectedId(item.conflict_id);
                          setActionError(null);
                        }}
                        className={`cursor-pointer transition-colors ${
                          selected
                            ? "bg-light-primary-tint dark:bg-dark-primary-tint"
                            : "hover:bg-light-surface-subtle dark:hover:bg-dark-surface-subtle"
                        }`}
                      >
                        <td className="px-4 py-3">
                          <div className="font-mono text-[12px] font-medium">
                            {item.collection}/{item.record_id}
                          </div>
                          <div className="font-mono text-[10px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                            #{item.conflict_id} · {item.device_id}
                          </div>
                        </td>
                        <td className="px-4 py-3 font-mono text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted tabular-nums">
                          base v{item.base_version} → srv v{item.server_version}
                        </td>
                        <td className="px-4 py-3 text-right">
                          <span
                            className={`inline-flex px-2 py-0.5 rounded-md font-mono text-[10px] font-medium ${
                              item.status === "open"
                                ? "bg-light-primary-tint dark:bg-dark-primary-tint text-light-primary-text dark:text-dark-primary-text"
                                : "bg-light-status-ready-bg dark:bg-dark-status-ready-bg text-light-status-ready dark:text-dark-status-ready"
                            }`}
                          >
                            {item.status === "open" ? "open" : item.resolution ?? "resolved"}
                          </span>
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>
        </div>

        {/* Right: Side-by-Side Diff & Resolution Actions */}
        <div className="lg:col-span-7 rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card flex flex-col overflow-hidden">
          {activeConflict ? (
            <div className="p-5 flex flex-col gap-4 flex-1">
              <div className="flex flex-wrap items-center justify-between gap-3 border-b border-light-border dark:border-dark-border pb-3">
                <div>
                  <div className="font-mono text-[13px] font-semibold">
                    {activeConflict.collection}/{activeConflict.record_id}
                  </div>
                  <div className="font-mono text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    op {activeConflict.operation_id} · device {activeConflict.device_id}
                  </div>
                </div>

                {activeConflict.status === "open" ? (
                  <div className="flex items-center gap-2">
                    <button
                      type="button"
                      disabled={busyStrategy !== null}
                      onClick={() => void handleResolve("keep_server")}
                      className="px-3 py-1.5 rounded-xl bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border text-[12px] font-medium hover:border-light-primary transition-colors disabled:opacity-50"
                    >
                      {busyStrategy === "keep_server" ? "Saving..." : "Keep Server"}
                    </button>
                    <button
                      type="button"
                      disabled={busyStrategy !== null}
                      onClick={() => void handleResolve("force_client")}
                      className="px-3 py-1.5 rounded-xl bg-light-primary dark:bg-dark-primary text-white text-[12px] font-medium hover:opacity-90 transition-opacity disabled:opacity-50"
                    >
                      {busyStrategy === "force_client" ? "Applying..." : "Force Client"}
                    </button>
                  </div>
                ) : (
                  <span className="px-2.5 py-1 rounded-lg bg-light-status-ready-bg dark:bg-dark-status-ready-bg text-light-status-ready dark:text-dark-status-ready font-mono text-[11px] font-medium">
                    Resolved ({activeConflict.resolution})
                  </span>
                )}
              </div>

              <div className="grid grid-cols-1 md:grid-cols-2 gap-3 flex-1">
                <div className="flex flex-col gap-1.5">
                  <span className="text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    Client Mutation (base v{activeConflict.base_version})
                  </span>
                  <JsonHighlighted value={activeConflict.client_mutation} />
                </div>
                <div className="flex flex-col gap-1.5">
                  <span className="text-[11px] font-medium text-light-on-surface-muted dark:text-dark-on-surface-muted">
                    Server State (v{activeConflict.server_version})
                  </span>
                  <JsonHighlighted value={activeConflict.server_data} />
                </div>
              </div>
            </div>
          ) : (
            <div className="p-10 text-center text-[12px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
              Select a conflict event to inspect Client vs. Server payloads and resolve it.
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
