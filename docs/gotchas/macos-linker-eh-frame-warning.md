# macOS linker: « __eh_frame section too large »

**Symptom.** A development build on macOS ends with:

```text
ld: __eh_frame section too large (max 16MB) to encode dwarf unwind offsets in
compact unwind table, performance of exception handling might be affected
```

**Cause.** The linker stores the offset of a function's DWARF unwind data in
24 bits. Above 16 MB it leaves the offset out, and the unwinder searches the
section instead. Unoptimized builds hold many more functions, so only they
pass the limit.

**Measured on 2026-12-24** (macOS 27.2, arm64, ld 27106.1, rustc 1.100.1,
`size -m`):

| Binary | Profile | `__eh_frame` |
|---|---|---|
| Released desktop app 0.15.4, arm64 | release | 7.5 MB |
| Backend | dev | 34.2 MB |
| Desktop app | dev | 38.0 MB |
| Test binaries of the backend | test | up to 38.6 MB |

**Effect.** The released app is below the limit. In a test binary of 18.4 MB,
a real panic is caught and its trace names every function, file and line. The
whole Rust suite passes with the warning. Only the speed of a panic in a
development build can suffer.

**Rule.** Ignore the warning in development. Do not disable unwind tables or
silence the linker: a panic would lose its trace. If a release build prints it,
measure the released binary with `size -m` before changing anything.
