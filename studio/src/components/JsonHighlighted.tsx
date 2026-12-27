import { useMemo } from "react";

export function JsonHighlighted({ value }: { value: Record<string, unknown> }) {
  const lines = useMemo(() => JSON.stringify(value, null, 2).split("\n"), [value]);

  return (
    <pre className="flex-1 p-3.5 rounded-xl bg-light-canvas dark:bg-dark-canvas border border-light-border dark:border-dark-border font-mono text-[12px] leading-relaxed text-light-on-surface dark:text-dark-on-surface whitespace-pre overflow-x-auto">
      {lines.map((line, idx) => {
        const keyVal = line.match(/^(\s*)(".*?")(: )(.*)$/);
        if (!keyVal) {
          return (
            <div key={idx} className="text-light-on-surface-muted dark:text-dark-on-surface-muted">
              {line}
            </div>
          );
        }
        const [, indent, key, colon, rawVal] = keyVal;
        const isString = rawVal.startsWith('"');
        return (
          <div key={idx}>
            <span>{indent}</span>
            <span className="text-light-on-surface-muted dark:text-dark-on-surface-muted">{key}</span>
            <span className="text-light-on-surface-muted dark:text-dark-on-surface-muted">{colon}</span>
            <span
              className={
                isString
                  ? "text-light-status-ready dark:text-dark-status-ready"
                  : "text-light-primary-text dark:text-dark-primary-text"
              }
            >
              {rawVal}
            </span>
          </div>
        );
      })}
    </pre>
  );
}
