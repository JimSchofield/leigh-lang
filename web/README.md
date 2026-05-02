# Leigh in the browser

A JS-side reimplementation of the Leigh runtime that can load a `.wasm` + `.layouts.json` pair compiled by `leighc` and execute it the same way `leighc run` does natively. Hashes match byte-for-byte between the Rust and JS runtimes.

## Build & run

From the project root:

```sh
# Compile every example .l file into web/
for ex in hello node nested mutate string display; do
  cargo run -p leigh-cli -- build "examples/${ex}.l" --out "web/${ex}.wasm"
done

# Serve the directory with anything that serves static files
cd web && python3 -m http.server 8080
# then open http://localhost:8080/
```

## Smoke test (no browser)

```sh
cd web && node smoke.mjs
```

Runs every bundled module under Node's WebAssembly + the JS runtime, compares output against the same expectations as the native e2e tests. If this passes, the browser harness will too.

## Files

- `runtime.js` — JS port of `leigh-runtime/src/lib.rs`. Mirrors the Rust runtime's hashing and host imports exactly. **Any change to Leigh's hashing or memory layout has to land in BOTH places.**
- `index.html` — minimal UI: pick a module, see output.
- `smoke.mjs` — Node-based regression test.
- `dump.mjs` — print one module's stdout (for native-vs-JS diffing).
- `*.wasm` + `*.layouts.json` — produced by `leighc build`.

## Layout JSON shape

```json
{
  "by_type_id": {
    "1": {
      "name": "Person",
      "payload_size": 16,
      "node_ptr_offsets": [0]
    }
  }
}
```

This sidecar is needed because the WASM module doesn't yet bundle layout info itself. Eventually we'll emit it as a static data section so any Leigh-aware host can run the module standalone — see CLAUDE.md "Open design questions".
