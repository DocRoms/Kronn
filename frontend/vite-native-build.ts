import { lstatSync, readFileSync, unwatchFile, watchFile } from 'node:fs';
import type { Plugin } from 'vite';

// The old backend may predate this feature or be down during the swap.
// Keep the launcher path and build output server-side. Only named phases
// travel over Vite's existing socket, including for tabs opened mid-build.
export function nativeBuildPlugin(): Plugin {
  return {
    name: 'kronn-native-build',
    apply: 'serve',
    configureServer(server) {
      const session = process.env.KRONN_DEV_BACKEND_FAILURE_FILE;
      if (!session || process.env.KRONN_VITE_BACKEND_URL) return;
      const path = session + '.build';
      const event = 'kronn:build';
      let expiry: ReturnType<typeof setTimeout> | undefined;
      let phase = 'idle';
      const refresh = () => {
        clearTimeout(expiry);
        let next = 'idle';
        try {
          const stat = lstatSync(path);
          if (stat.isFile() && stat.size <= 32) {
            const value = readFileSync(path, 'utf8').trim();
            if (['building', 'restarting', 'failed', 'blocked'].includes(value)) next = value;
            // Keep the explanation briefly for browsers that reloaded during the swap.
            const remaining = stat.mtimeMs + 120_000 - Date.now();
            if (value === 'ready' && remaining > 0) {
              next = value;
              expiry = setTimeout(refresh, remaining);
            }
          }
        } catch { /* No marker when the check found no change. */ }
        if (phase === next) return;
        phase = next;
        server.ws.send(event, phase);
      };
      server.ws.on('kronn:build:get', (_, client) => client.send(event, phase));
      watchFile(path, { interval: 400, persistent: false }, refresh);
      refresh();
      server.httpServer?.once('close', () => {
        unwatchFile(path, refresh);
        clearTimeout(expiry);
      });
    },
  };
}
