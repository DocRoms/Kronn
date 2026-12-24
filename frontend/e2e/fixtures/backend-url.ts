// The backend the specs talk to directly. A task worker's lane names its own
// backend in KRONN_VITE_BACKEND_URL; KRONN_BACKEND_URL there is the host Kronn
// its MCP bridge uses, which a spec must never drive.
const target = process.env.KRONN_VITE_BACKEND_URL ?? process.env.KRONN_BACKEND_URL;
if (!target?.trim() || (!process.env.KRONN_VITE_BACKEND_URL && new URL(target).port === '3140')) {
  throw new Error(
    'Set KRONN_VITE_BACKEND_URL to your isolated E2E backend before starting Playwright. '
    + 'Use scripts/e2e-sandbox-backend.sh to start one.',
  );
}

export const E2E_BACKEND_URL = target;
