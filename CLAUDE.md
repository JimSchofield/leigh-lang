# Leigh

A small statically-typed language that compiles to WASM, with a content-addressed Merkle-style hash on every value. The hash bubbles up through containing structs on mutation.

## Repo layout

```
crates/
  leighc/         compiler library: lexer, parser, AST, normalize, typecheck, codegen
  leigh-runtime/  wasmtime host with `print` + `__leigh_hash` + `__leigh_rehash_chain`
  leigh-cli/      `leighc build foo.l` and `leighc run foo.l`. e2e tests live in tests/
examples/         .l files exercising language features (also driven by e2e tests)
docs/             user-facing language reference (start with syntax-and-semantics.md)
web/              browser harness: JS port of the runtime + smoke tests
rust-toolchain.toml  pins to stable (need >=1.86 for icu/ar_archive_writer)
```

Pipeline: source → `lexer::lex` → `parser::parse` → **`normalize::normalize`** → `typecheck::check` → `codegen::emit`. Normalize is a small AST rewriting pass — currently only used to resolve positional node-literal shorthand to real field names (see below). Anything that reduces "one of N surface forms" to "one canonical AST" should live here, not in typecheck or codegen.

`leighc::compile(src) -> Compiled { wasm, layouts }`. The runtime needs both — `layouts` is a `HashMap<type_id, NodeLayout>` describing payload size and which payload offsets are node pointers, used by the runtime to substitute child hashes when computing parent hashes.

## Language design (locked decisions)

These have been agreed with the user; do not relitigate without asking.

- **Files**: `.l`. Language is "Leigh".
- **Everything is a node.** No bare variables. `node Foo { x: Integer }` is a struct type.
- **Shorthand single-value nodes**: `node MyThing: Integer` ⟺ `node MyThing { value: Integer }`. Same for instance: `Var: 5` ⟺ `Var { value: 5 }`.
- **Positional construction**: for any node with exactly one field, `Foo { value_expr }` (no field name) is shorthand for `Foo { fieldname: value_expr }`. Implemented in the `normalize` pass: parser emits a `__positional` sentinel, normalize rewrites it to the real field name. Multi-field nodes still require labeled fields. **Display does NOT unwrap** — `print(c)` of a `Counter: Integer` shows `Counter { value: 42 }`, not `42`. Same rule applies to built-in wrappers: `print(Integer { 5 })` shows `Integer { value: 5 }`. To get the bare value, write `print(c.value)`. (User decision: explicit is better than magical.)
- **Lists**: `list MyList<MyThing>` declares; `MyList[1, 2, 3]` constructs. Lists not yet implemented — design it the same shape as nodes.
- **Anonymous nodes**: `___` placeholder name. Parser supports it; typechecker rejects (TODO).
- **Functions**: take one OR more node-shaped parameters, each `{ field1, field2 }: NodeType`. Multiple params separated by commas. Zero-param fns are OK (e.g. `fn main -> Integer`). The destructure names become the local variable names inside the body.
- **Mutation**: `p.x = 5` (we picked `=`, not `:`, to avoid colon overload). Statement-only, no chaining.
- **Mutation model**: mutable with eager rehash. On mutation, the runtime walks `parent_ptr` to root, recomputing each ancestor's hash. **Currently: single parent (tree), unique ownership ASSUMED but NOT ENFORCED.** Multi-owner / DAG is on the table — see "open design questions" below.
- **Iteration**: every node is implicitly iterable as a length-1 list. Not yet implemented; runtime-level (`for x in y` works), not type-level (passing a `T` where `List<T>` is expected still requires explicit lift).
- **Primitives (v0)**: `Integer` (i64 inline), `Float` (f64 inline), `Bool`, `String` (interned ptr). Each name has a dual meaning per Option-4: in *type-annotation position* (field types, fn params, fn return, list element types) it resolves to inline storage; in *expression position* (`Integer { 5 }`) it constructs a wrapper node of the same name. The four wrapper node types are pre-registered in `TypeEnv` at init with stable type_ids 1..4, before any user types. Auto-lift in list literals: bare `1` in `Numbers[1, 2, 3]` lifts to `Integer { value: 1 }`. No sized variants (`i32`, `u8`, etc.) — explicit user decision, do not add.
- **Hash**: FNV-1a 64-bit. Computed over `(type_id_le_bytes || payload_bytes)`, but for any payload offset that's a node-pointer field, the host substitutes the child node's stored 8-byte hash for the 4 bytes of the pointer. This is the Merkle property: identical content ⇒ identical hash regardless of memory location.
- **Ownership**: see open questions below. Currently single-parent.

## Memory layout

Every node has a 16-byte header followed by contiguous payload:

```
offset  0: hash       (i64 LE)
offset  8: parent_ptr (i32 LE, 0 = root/none)
offset 12: type_id    (i32 LE, 1-based; 0 reserved for null)
offset 16+: fields contiguous, 8-byte aligned for i64/f64
```

Field sizes: `i64`/`f64` = 8, `bool` = 4, node-ptr = 4, string-ptr = 4, list-ptr = 4. Field offsets are computed once during typecheck (`NodeInfo::field_offsets`) and reused at codegen.

Bump allocator: `BUMP_GLOBAL` (global 0) starts at 16 (so 0 == null). Allocation is inline `global.get; global.get; i32.const SIZE; i32.add; global.set`. Free is a no-op. Real allocator is post-MVP.

## Host imports

Indices in the WASM module's import section are stable; the codegen tracks them in `fn_indices`:

- `env.print(i64) -> ()` — write a number to stdout.
- `env.__leigh_hash(node_ptr: i32, type_id: i32, payload_size: i32) -> ()` — compute and write the hash for a freshly-constructed node. type_id and payload_size are passed but the runtime reads them back from the header / layout table for consistency with the rehash chain path.
- `env.__leigh_rehash_chain(node_ptr: i32) -> ()` — rehash this node, then walk `parent_ptr` to 0 and rehash each ancestor. Hard-cap at 4096 hops as a safety net.

The runtime computes hashes via a single `rehash_node` function used by both `__leigh_hash` and `__leigh_rehash_chain`. It uses the `Layouts` passed at `Runtime::run` time (NOT a WASM-side descriptor table; that's a future "make modules self-contained" change).

## Compiler/runtime split

- **Compiler** does NOT bake layout info into the WASM module. Instead, `compile()` returns `Compiled { wasm, layouts }`, and `Runtime::run` takes both.
- This is a pragmatic shortcut. The "right" answer is to emit a static descriptor table in the data section so the module is self-contained and runnable by any Leigh-aware host. Defer until it actually matters (e.g. when we write `.wasm` to disk and want to run it from a different host).

## Codegen pointers (how things lower)

- **Node literal `Foo { x: 1, y: 2 }`**: alloc(16+payload) → stash ptr in fresh local → write parent=0, type_id, each field. For node-typed fields, also set the child's `parent_ptr` to this node. Then `call __leigh_hash`. Leaves ptr on stack.
- **Field access `p.x`**: load ptr, then `i64.load offset=field_offset` (or i32/f64 depending on type).
- **`.hash`**: typechecks as `integer` on any node; lowers to `i64.load offset=0`.
- **Assignment `p.x = v` or `p.a.b.c = v`**: walk the path of i32 loads to compute *owner ptr* (the node whose field gets stored), `LocalTee` it, compile RHS, store at field offset, restitch parent_ptr if assigning a node, `call __leigh_rehash_chain` on the owner.
- **`if`**: only a statement (no value yet). Typed-if-as-expression is a future task.
- **Locals**: identifiers map to `(local_idx, ValType)` in `FnCtx::locals`, plus `typed_locals: HashMap<String, Ty>` for field-access type lookup.

## Tests

`cargo test -p leigh-cli` runs the e2e suite (`crates/leigh-cli/tests/e2e.rs`). Each test compiles an example .l file, runs it via wasmtime, and asserts on stdout. Several tests independently re-derive expected hash values from the layout spec — this is intentional and acts as a spec lock.

## Open design questions (deferred — DO NOT DECIDE WITHOUT THE USER)

1. **Single vs multi-parent ownership.**
   - **Today**: `parent_ptr` is a single i32. Compiler does NOT enforce uniqueness — silent bug if a node is shared between two parents (only the most recent parent's hash gets bubbled).
   - **Multi-parent option**: turn `parent_ptr` into a list. Rehash walks all parents (DAG, not tree). Cost: per-node memory, mutation cost can blow up if heavily shared, cycles become possible (need detection), freeing becomes refcounting.
   - **Linear/unique enforcement option**: typechecker tracks consumed state of node-typed locals (Rust-style). Rejects programs that would share. Simpler runtime, more restrictive surface.
   - **Middle path**: ship unique-ownership semantics now, keep the runtime API such that multi-parent is a runtime-only upgrade later. Concrete shape: header field name stays `parent_ptr`; if we later upgrade, it points to a list-of-parents node and the host walks it.
   - Tied to question of cycle detection (typechecker vs runtime).
   - User has explicitly asked to think on this. Do not decide unilaterally.

2. **Anonymous nodes (`___`)**. Parser supports placement; typecheck rejects. Need to define how their type identity works (each `___` site is its own type? structurally typed?) before implementing.

3. **WASM module self-containment**. Currently `Layouts` is passed at run-time alongside the wasm bytes. Eventually emit as a data section so any host can run a `.wasm` standalone.

4. **String mutability is locked: immutable / interned.** Layout: same shape as nodes (`[hash][parent][type_id=STRING][length][bytes]`), with a reserved type_id (high bit set so it can't collide with user nodes). Identical literals deduplicated at codegen time.

5. **Display trait analogue**: implement Layer 1 (auto-derived `print` for nodes/primitives, prints `TypeName { f: v, ... }`) NOW. Layer 2 (user-overrideable via magic-named function) and Layer 3 (real traits) deferred — explicit user decision.

## Conventions / things to keep in mind

- **Use pnpm not npm** if/when we add JS tooling. (Global preference.)
- **Browser deploy story (Netlify-ish)**: the user mentioned wanting to deploy `web/` to Netlify eventually. `web/*.wasm` and `web/*.layouts.json` are gitignored as build artifacts. When deploy time comes, the right shape is a `netlify.toml` with a build command that runs `cargo build` + the per-example `leighc build` loop. Don't pre-add the netlify config until the deploy plan is concrete.
- Don't add features the user didn't ask for. The codebase is small intentionally.
- Don't write speculative comments or docs. The code + this file are the spec.
- Don't bake unique-ownership assumptions deeper into the typechecker without revisiting question #1.
- When changing the hash function or memory layout, the e2e tests that re-derive hashes will fail loudly — that's the lock, fix the spec in both places.
- Builds need rustc >=1.86 (icu transitive deps). `rust-toolchain.toml` pins stable.

## Open todos at last session

DONE: strings (immutable, interned at compile time, content-addressed via the same hash machinery as nodes) + auto-derived Display-style `print` for nodes (Layer 1).

Polymorphic `print` is a compiler builtin: `print(x)` lowers based on the static type of `x`. Integer → `print` host import. String → `__leigh_print_str`. Bool → widen to i64 and use int print. Node → emit a sequence of host calls forming `TypeName { field: value, ... }`, with string fields wrapped in quotes. Recursive. Each top-level `print(x)` ends with `__leigh_flush()` to emit one stdout line. Field names and node type names are auto-interned alongside user string literals.

DONE: browser runtime in `web/`. `leighc build` now writes a sidecar `foo.layouts.json` next to `foo.wasm`. `web/runtime.js` is a JS port of `leigh-runtime` with bit-identical FNV-1a + Merkle-substitution hashing — verified by `web/smoke.mjs` (Node) and visually via `web/index.html`. **Any change to hashing or memory layout has to land in BOTH `leigh-runtime/src/lib.rs` and `web/runtime.js`.** A future "make modules self-contained" change would emit layouts as a static data section so the JSON sidecar goes away.

DONE: lists. `list X<T>` declares a fixed-size, homogeneous list. Primitive elements are auto-lifted into the corresponding built-in wrapper node (`Integer`/`Float`/`Bool`/`String`). Layout: `[hash:i64][parent:i32][type_id:i32][length:i32][ptr:i32; length]`. List type_ids share the same numbering space as nodes (`TypeEnv.next_type_id`). The runtime distinguishes lists from nodes via `LayoutKind` in the `Layouts` JSON. Hashing for lists: `type_id || length || child_hash[i] for each i`. `xs[i]`, `xs.length`, `xs.hash` work; element mutation does not (deliberate v0 scope). Display renders lists uniformly: `print(Numbers[1, 2, 3])` → `Numbers[Integer { value: 1 }, Integer { value: 2 }, Integer { value: 3 }]`. List Display in codegen uses real WASM `loop`/`block`/`br_if` instructions — first instance of generated loops in the language.

DONE: Option-4 primitive renaming. `integer/float/bool/string` (lowercase keywords) → `Integer/Float/Bool/String` (capitalized identifiers). The four wrapper node types are pre-registered in `TypeEnv::check` and consume type_ids 1..=4 before any user types — meaning user types start at id 5 (this affects e2e tests that re-derive hashes). The lexer no longer treats these as keywords; they're plain identifiers, dual-resolved by context: parser maps them to `TypeRef::Primitive` (which `resolve_type` returns as inline `Ty::Integer/etc.`), and `Integer { 5 }` in expression position parses as a regular `NodeLiteral` looking up the pre-registered node. The Display unwrap hack for synthesized wrappers is gone — Display is now uniform.

**Gotcha that bit me:** `LayoutKind` originally had `#[serde(tag = "kind")]` which produced nested JSON `kind: { kind: "List" }`, which the JS host didn't match against — so list-hashing in the browser was silently using the node code path with `payload_size: 0` and producing a deterministic-but-wrong hash. Now plain enum, JSON is `"kind": "List"`. If you change `LayoutKind`'s shape, eyeball the smoke test output to make sure native and JS hashes still agree.

Running open questions remain unchanged. Ownership decision (single vs multi-parent) is the next big fork the user wants to think on. Iteration / `for` / `map` / `filter` / `reduce` are the next big surface area to add now that lists exist.
