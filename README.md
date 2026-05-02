# Leigh

A small statically-typed language that compiles to WebAssembly. Every value is a node with a content-addressed hash that bubbles up through containers on mutation — Merkle trees as a language primitive.

```
node Person {
    name: String,
    age: Integer,
}

fn main -> Integer {
    ada: Person { name: "Ada", age: 36 }
    print(ada)          // -> Person { name: "Ada", age: 36 }
    print(ada.hash)     // content hash

    ada.age = 37
    print(ada.hash)     // different hash, parent chain rehashed
    return 0
}
```

Read [`docs/syntax-and-semantics.md`](docs/syntax-and-semantics.md) for the language reference. Read [`CLAUDE.md`](CLAUDE.md) for design decisions and what's still open.

## Quick start

### Build the toolchain

```sh
cargo build
```

Needs Rust ≥ 1.86 (pinned via `rust-toolchain.toml`).

### Run an example

```sh
cargo run -p leigh-cli -- run examples/display.l
cargo run -p leigh-cli -- run examples/mutate.l
cargo run -p leigh-cli -- run examples/nested.l
```

The full set of examples lives in `examples/`. Each one is exercised by an end-to-end test.

### Build a `.wasm` (and its layouts sidecar)

```sh
cargo run -p leigh-cli -- build examples/display.l --out web/display.wasm
# writes:
#   web/display.wasm
#   web/display.layouts.json
```

### Run all e2e tests

```sh
cargo test -p leigh-cli
```

Compiles every example, runs each through `wasmtime`, asserts on stdout. Several tests independently re-derive expected hashes from the layout spec — these act as a lock against accidental changes to the hashing or memory layout.

### Run in a browser

```sh
# Build all examples into web/
for ex in hello node nested mutate string display positional list showcase; do
  cargo run -p leigh-cli -- build "examples/${ex}.l" --out "web/${ex}.wasm"
done

# Serve the directory
cd web && python3 -m http.server 8080
# then open http://localhost:8080/
```

`web/runtime.js` is a JS port of the Rust runtime. It computes byte-identical hashes — verify with:

```sh
cd web && node smoke.mjs
```

### CLI shorthand

```sh
leighc run foo.l       # compile + run
leighc build foo.l     # write foo.wasm + foo.layouts.json
```

(`leighc` is the binary produced by `cargo build -p leigh-cli`. Add `target/debug` to your PATH or run with `cargo run -p leigh-cli -- ...`.)

## Repo layout

```
crates/
  leighc/         compiler library (lex, parse, normalize, typecheck, codegen)
  leigh-runtime/  wasmtime host (host imports + Merkle hash machinery)
  leigh-cli/      `leighc` binary + e2e tests
docs/             user-facing language reference
examples/         .l programs (also driven by tests)
web/              browser harness + JS runtime + smoke tests
```

## Status

What works today:
- **Nodes**: full + single-value shorthand declarations (`node Counter: Integer`), positional construction (`Counter { 42 }`), full struct literals, named field access.
- **Primitives**: `Integer`, `Float`, `Bool`, `String` — each one name covering both the inline storage (in field positions) and the wrapper node type (in expressions). Strings are immutable + interned at compile time.
- **Lists**: `list Numbers<Integer>`, fixed-size construction, indexing, `.length`, content-addressed `.hash`. Read-only in v0.
- **Hashing**: FNV-1a 64-bit, content-addressed via Merkle child-hash substitution. Verified byte-identical across the Rust and JS runtimes.
- **Mutation**: `p.x = v` bubbles a rehash up the parent chain.
- **Functions**: zero or more node-shaped parameters, optional return type.
- **Auto-derived `print`**: integers, strings, booleans, nodes (`TypeName { field: value, ... }`), lists (`TypeName[elem, elem, ...]`).
- **WASM output**: portable enough to run via wasmtime *or* a browser-side JS host.

What doesn't yet:
- Iteration / `for` / `map` / `filter` / `reduce`, list element mutation, list resize, anonymous nodes, float printing, multi-owner nodes (DAG), user-overridable Display, block comments. See `CLAUDE.md` for which of these are designed-but-not-implemented vs. design-still-open.
