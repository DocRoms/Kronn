interface TauriCoreBridge {
  invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
}

declare global {
  interface Window {
    __TAURI__?: { core?: TauriCoreBridge };
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && typeof window.__TAURI__?.core?.invoke === 'function';
}

export function isTauriAssetLocation(location: Pick<Location, 'protocol' | 'hostname'>): boolean {
  return location.protocol === 'tauri:' || location.hostname === 'tauri.localhost';
}

export function invokeTauri<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  const invoke = window.__TAURI__?.core?.invoke;
  if (!invoke) return Promise.reject(new Error('Tauri runtime is unavailable'));
  return invoke<T>(command, args);
}

/** Resolve the embedded service before React starts rendering. */
export async function getDesktopBackendUrl(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  return invokeTauri<string>('wait_for_backend');
}

/** Tell the desktop shell the UI language so its tray menu follows it. */
export async function syncDesktopLanguage(language: string): Promise<void> {
  if (!isTauriRuntime()) return;
  try {
    await invokeTauri('set_tray_language', { language });
  } catch (error) {
    console.warn('Failed to sync the tray language:', error);
  }
}

/** A page reload cannot restart the embedded Rust service. */
export async function retryDesktopStartup(): Promise<void> {
  if (isTauriRuntime()) {
    await invokeTauri('restart_app');
    return;
  }
  window.location.reload();
}
