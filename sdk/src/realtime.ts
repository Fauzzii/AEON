import type { AutoSyncOptions, SyncReport } from "./types.js";

export function buildWebSocketUrl(serverUrl: string, token: string): string {
    const clean = serverUrl.replace(/\/+$/, "");
    const wsBase = clean.startsWith("https://")
        ? `wss://${clean.slice("https://".length)}`
        : clean.startsWith("http://")
            ? `ws://${clean.slice("http://".length)}`
            : clean;
    return `${wsBase}/v1/sync/ws?token=${encodeURIComponent(token)}`;
}

export class WsAutoSyncController {
    private ws: WebSocket | null = null;
    private stopped = true;
    private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
    private attempt = 0;
    private syncing = false;
    private syncQueued = false;

    constructor(
        private readonly serverUrl: string,
        private readonly token: string,
        private readonly runSync: () => Promise<SyncReport>,
        private readonly options: AutoSyncOptions = {},
    ) {}

    start(): void {
        if (!this.stopped) return;
        this.stopped = false;
        this.attempt = 0;
        this.connect();
    }

    stop(): void {
        this.stopped = true;
        if (this.reconnectTimer !== null) {
            clearTimeout(this.reconnectTimer);
            this.reconnectTimer = null;
        }
        if (this.ws) {
            try {
                this.ws.close();
            } catch {
                // ignore close errors
            }
            this.ws = null;
        }
    }

    private connect(): void {
        if (this.stopped) return;
        const url = buildWebSocketUrl(this.serverUrl, this.token);
        const socket = new WebSocket(url);
        this.ws = socket;

        socket.addEventListener("open", () => {
            this.attempt = 0;
            if (this.options.syncOnConnect !== false) {
                void this.triggerSync();
            }
        });

        socket.addEventListener("message", (event) => {
            try {
                const raw = typeof event.data === "string" ? event.data : String(event.data);
                const parsed = JSON.parse(raw) as { type?: string };
                if (parsed.type === "changes_available") {
                    void this.triggerSync();
                }
            } catch {
                // ignore malformed frames
            }
        });

        socket.addEventListener("error", (err) => {
            this.options.onError?.(err);
        });

        socket.addEventListener("close", () => {
            this.ws = null;
            if (!this.stopped) {
                this.scheduleReconnect();
            }
        });
    }

    private scheduleReconnect(): void {
        const base = this.options.reconnectBaseMs ?? 1000;
        const max = this.options.reconnectMaxMs ?? 30_000;
        const delay = Math.min(max, base * 2 ** Math.min(this.attempt, 6));
        this.attempt += 1;
        this.reconnectTimer = setTimeout(() => {
            this.reconnectTimer = null;
            this.connect();
        }, delay);
    }

    private async triggerSync(): Promise<void> {
        if (this.syncing) {
            this.syncQueued = true;
            return;
        }
        this.syncing = true;
        try {
            do {
                this.syncQueued = false;
                const report = await this.runSync();
                this.options.onSync?.(report);
            } while (this.syncQueued && !this.stopped);
        } catch (err) {
            this.options.onError?.(err);
        } finally {
            this.syncing = false;
        }
    }
}
