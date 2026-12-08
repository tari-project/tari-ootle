//  Copyright 2026. The Tari Project
//  SPDX-License-Identifier: BSD-3-Clause

export function formatConnectionsError(err: unknown): string {
  if (typeof err === "string" && err.trim().length > 0) {
    return err;
  }
  if (err && typeof err === "object" && "message" in err && typeof err.message === "string" && err.message.trim()) {
    return err.message;
  }
  return "Failed to fetch peer connections";
}

export interface ConnectionsPollerOptions<T> {
  fetchConnections: () => Promise<T>;
  onSuccess: (data: T) => void;
  onError: (message: string) => void;
  intervalMs: number;
  setTimeoutFn?: (cb: () => void, ms: number) => ReturnType<typeof setTimeout>;
  clearTimeoutFn?: (id: ReturnType<typeof setTimeout>) => void;
}

export function startConnectionsPoller<T>({
  fetchConnections,
  onSuccess,
  onError,
  intervalMs,
  setTimeoutFn = globalThis.setTimeout,
  clearTimeoutFn = globalThis.clearTimeout,
}: ConnectionsPollerOptions<T>): () => void {
  let cancelled = false;
  let timeoutId: ReturnType<typeof setTimeout> | undefined;

  const run = async () => {
    try {
      const data = await fetchConnections();
      if (!cancelled) {
        onSuccess(data);
      }
    } catch (err) {
      if (!cancelled) {
        onError(formatConnectionsError(err));
      }
    } finally {
      if (!cancelled) {
        timeoutId = setTimeoutFn(() => {
          void run();
        }, intervalMs);
      }
    }
  };

  void run();

  return () => {
    cancelled = true;
    if (timeoutId !== undefined) {
      clearTimeoutFn(timeoutId);
      timeoutId = undefined;
    }
  };
}
