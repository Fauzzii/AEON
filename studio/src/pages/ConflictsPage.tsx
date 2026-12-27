export function ConflictsPage() {
  return (
    <div className="flex flex-col gap-4">
      <div className="rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card p-6 flex flex-col sm:flex-row sm:items-center justify-between gap-4">
        <div className="flex items-start gap-3.5">
          <div className="w-10 h-10 rounded-xl bg-light-status-ready-bg dark:bg-dark-status-ready-bg text-light-status-ready dark:text-dark-status-ready flex items-center justify-center shrink-0">
            <span className="material-symbols-outlined text-[20px]" aria-hidden="true">
              verified
            </span>
          </div>
          <div>
            <h2 className="font-display text-[16px] font-semibold">Zero Unresolved Conflicts</h2>
            <p className="mt-1 text-[13px] text-light-on-surface-muted dark:text-dark-on-surface-muted max-w-2xl">
              AEON evaluates every incoming mutation against the server&apos;s authoritative
              record version using row-level locking (<code className="font-mono text-[12px]">FOR UPDATE</code>).
              Stale writes are returned immediately as <code className="font-mono text-[12px]">STALE_BASE_VERSION</code> without
              silently overwriting committed data.
            </p>
          </div>
        </div>
        <span className="px-3 py-1 rounded-lg bg-light-primary-tint dark:bg-dark-primary-tint border border-light-primary-border dark:border-dark-border font-mono text-[12px] font-medium text-light-primary-text dark:text-dark-primary-text shrink-0">
          Policy: reject_stale
        </span>
      </div>

      <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
        <div className="rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card p-5 flex flex-col gap-2">
          <div className="flex items-center justify-between">
            <span className="font-mono text-[12px] font-semibold text-light-primary-text dark:text-dark-primary-text">
              reject_stale (default)
            </span>
            <span className="px-2 py-0.5 rounded bg-light-status-ready-bg dark:bg-dark-status-ready-bg text-light-status-ready dark:text-dark-status-ready text-[11px] font-medium">
              Active
            </span>
          </div>
          <p className="text-[12px] leading-relaxed text-light-on-surface-muted dark:text-dark-on-surface-muted">
            Rejects any update or delete whose <code className="font-mono">base_version</code> differs
            from the current PostgreSQL version. Clients receive <code className="font-mono">current_version</code> and
            pull the latest change feed to resolve explicitly.
          </p>
        </div>

        <div className="rounded-2xl bg-light-surface dark:bg-dark-surface border border-light-border dark:border-dark-border shadow-card p-5 flex flex-col gap-2">
          <div className="flex items-center justify-between">
            <span className="font-mono text-[12px] font-semibold">last_write_wins</span>
            <span className="px-2 py-0.5 rounded bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border text-[11px] text-light-on-surface-muted dark:text-dark-on-surface-muted">
              Available in aeon-conflict
            </span>
          </div>
          <p className="text-[12px] leading-relaxed text-light-on-surface-muted dark:text-dark-on-surface-muted">
            Merges JSON patches using deterministic server-authoritative ordering (never client
            wall-clock timestamps) for collections where last-accepted overwrite is acceptable.
          </p>
        </div>
      </div>
    </div>
  );
}
