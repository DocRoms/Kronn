# A sandboxed macOS task worker cannot launch Chromium

Inside a Kronn task worker's macOS sandbox, Playwright's Chromium (and its
headless shell) dies at start-up:

```
FATAL:base/apple/mach_port_rendezvous_mac.cc:159] Check failed: kr == KERN_SUCCESS.
bootstrap_check_in org.chromium.Chromium.MachPortRendezvousServer.<pid>: Permission denied (1100)
```

The sandbox refuses the Mach bootstrap registration Chromium needs, so
`page.screenshot()` captures (see
[pull-requests.md](../conventions/pull-requests.md#how-to-capture-locally)) are
not possible from such a worker, even though Vite starts fine on
`$VITE_DEV_PORT`. Say so in the delivery's `limitations` and leave the captures
to the principal or a run outside the sandbox (seen on KT-2255, 2026-12-05).

`pnpm` itself may also refuse to run there (it verifies its own signature
against `registry.npmjs.org`, which the sandbox denies): call the binaries in
`frontend/node_modules/.bin` directly (`vitest`, `tsc`, `oxlint`).
