# Leigh: Syntax & Semantics

This document describes the Leigh language as implemented today. If something is described here, it works. If it isn't here, it doesn't (yet).

Last updated against the codebase: see `git log -- docs/syntax-and-semantics.md`.

---

## Mental model

Leigh is a statically-typed language that compiles to WebAssembly. It has one core idea:

**Every value is a node.** A node is a struct of primitives and other nodes, plus a header carrying its content hash. The hash is computed automatically from the node's contents — change a field, and the runtime recomputes the hash and walks up the parent chain rehashing every container.

This makes every value content-addressed: two structurally identical values have identical hashes regardless of where they live in memory. This is the same property that powers Git, IPFS, and Merkle trees — Leigh leans into it as a language primitive.

There are no bare variables. You can't write `x = 5`. You write `x: Counter { 5 }` (or the shorthand `x: 5` against a single-value type). Every named binding is a node.

---

## Files

- Source files use the extension `.l`.
- One file is one compilation unit.
- The compiler entry point: `leighc build foo.l` produces `foo.wasm` and `foo.layouts.json`. `leighc run foo.l` compiles + runs in one shot.

---

## Comments

```
// Line comment, JavaScript-style.
```

Block comments aren't yet supported.

---

## Primitive types

Leigh has four primitive types, each with a single user-visible name. The same name covers two roles depending on syntactic position:

| Name      | In a type annotation         | In an expression                  |
|-----------|------------------------------|-----------------------------------|
| `Integer` | inline 64-bit signed integer | a wrapper node `Integer { value }` |
| `Float`   | inline IEEE 754 double       | a wrapper node `Float { value }`   |
| `Bool`    | inline boolean               | a wrapper node `Bool { value }`    |
| `String`  | inline string pointer (immutable, interned) | a wrapper node `String { value }` |

When you write `node Counter { value: Integer }`, `Integer` is a *type annotation* — the field stores 8 inline bytes. When you write `n: Integer { 5 }`, `Integer` is an *expression* — it constructs a wrapper node whose `.value` is 5 and whose `.hash` is the FNV-1a content hash. Both spellings refer to the same conceptual type; the compiler resolves which form is needed from the syntactic context.

There are no sized variants (no `i8`, `u32`, `f32`). This is intentional and not on the roadmap.

---

## Nodes

### Declaring a node type

```
node Person {
    name: String,
    age: Integer,
}
```

Fields are `name: type` separated by commas. Trailing commas are accepted.

### Single-value shorthand (declaration)

A node with one field named `value` can be declared with a colon:

```
node Counter: Integer
```

is exactly equivalent to

```
node Counter {
    value: Integer,
}
```

This is a syntactic shorthand applied during parsing. The two forms produce the same node type.

### Constructing a node

```
ada: Person { name: "Ada", age: 36 }
```

Format: `<binding_name>: <NodeType> { <field>: <value>, ... }`. Every field must be supplied; there are no default values.

### Single-value construction shorthand

When a node type has exactly one field, you can omit the field name and pass a positional value:

```
node Counter: Integer

c: Counter { 42 }                  // shorthand
c2: Counter { value: 42 }          // long form, identical
```

This is normalized to the long form before typechecking. Multi-field nodes always require labeled fields.

### Bare-instance shorthand

```
n: 42
```

This form binds `n` to whatever single-field-typed expression you provide. **Note**: this shorthand is parser-level and assumes the right-hand side is itself a node-shaped value or that there's a named type to attach. As of this writing it's chiefly used at top level for declarative bindings; in practice prefer the explicit `Name: TypeName { value }` form inside function bodies.

### Field access

```
ada.age          // -> 36
ada.name         // -> "Ada"
```

Field access is a static, type-checked lookup. Unknown fields are a compile-time error.

### Mutation

```
ada.age = 37
```

Assignment uses `=` (not `:`, to avoid colon overload). Statement-only — not an expression, no chaining.

When you assign to a field, three things happen at runtime:
1. The new value is written to memory.
2. The owning node's hash is recomputed.
3. The runtime walks up the `parent_ptr` chain to the root, recomputing every ancestor's hash. This is the bubble-up Merkle behavior.

You can mutate through a path:

```
outer.child.value = 100
```

This walks the path of pointers, stores `100` into `child.value`, and rehashes both `child` and `outer`.

### `.hash` — the magic field

Every node and every String has a `.hash` field of type `Integer`:

```
print(ada.hash)
print(ada.name.hash)   // strings have hashes too
```

You can read `.hash` but not write to it. Assigning to `.hash` is a compile error.

`.hash` is FNV-1a 64-bit. Identical content → identical hash, independent of memory location. For a node with sub-node fields, the hash uses the children's hashes (not their pointers) — that's how the Merkle property holds.

---

## Built-in printing (`print`)

`print(x)` is a built-in, polymorphic at compile time:

| Argument type | Behavior |
|---------------|----------|
| `Integer`     | Decimal form. |
| `Bool`        | `true` or `false`. |
| `String`      | The string contents (no quotes). |
| node          | Auto-derived Display: `TypeName { field: value, field: value, ... }`. Recursive. String fields are shown quoted. |
| `Float`       | Not yet implemented. |

Each `print(...)` call produces exactly one line of output.

There is no user-overridable Display yet (the "trait" form). It's a planned future feature; for now, the auto-derived rendering is what you get.

---

## Functions

### Declaring

```
fn add { x, y }: Pair -> Integer {
    return x + y
}
```

A function can take zero or more parameters. Each parameter is a destructured node:

```
fn name { field1, field2, ... }: NodeType -> ReturnType {
    // body — field1 and field2 are in scope as locals
}
```

The destructured names become the local variables inside the body. Their types are read from the `NodeType`'s field declarations.

### Multi-parameter functions

Parameters are separated by commas:

```
fn transfer { from, amount }: Account, { to }: Account -> Receipt {
    // ...
}
```

Each `{...}: Type` is one positional parameter.

### Zero-parameter functions

```
fn main -> Integer {
    print(42)
    return 0
}
```

When a function takes no parameters, omit the param syntax entirely; go straight to `->` (or `{` if no return type).

### Return type

```
fn name { ... }: T -> ReturnType { ... }   // explicit return type
fn name { ... }: T { ... }                 // no return value (Unit)
```

Function bodies are statement blocks. Use `return expr` to produce a value.

### Calling

```
add(myPair)                              // node argument
transfer(checkingAccount, savingsAccount)  // multiple positional node args
```

Function arguments are positional. Each argument is a single node; the destructure happens inside the function.

---

## Built-in `main`

If you define a function called `main`, it's exported as the WASM module's entry point and called automatically by `leighc run`. Convention: return `Integer` (typically `0`).

---

## Statements

A function body is a sequence of statements. The supported forms:

| Form                  | Example                              |
|-----------------------|--------------------------------------|
| Instance binding      | `n: Counter { 5 }`                   |
| Bare expression       | `print(x)`                           |
| Mutation              | `n.value = 6`                        |
| Return                | `return 42`                          |

There is no explicit `let` keyword. Bindings use `name: <expr>`.

---

## Expressions

### Literals

```
42          // Integer
3.14        // Float
true / false
"hello"     // String
```

### Arithmetic

```
a + b   a - b   a * b   a / b
```

Operands must have matching types (both Integer, or both Float).

### Comparison

```
a == b   a != b   a < b   a <= b   a > b   a >= b
```

Result is `Bool`. Both operands must have matching types.

### Conditional

```
if cond {
    print("then branch")
} else {
    print("else branch")
}
```

Currently a statement, not an expression — `if`-as-value is not yet implemented. The condition must be `Bool`.

### Field access

```
node.field
node.subfield.deeper
```

### Function call

```
fn_name(arg1, arg2)
```

---

## Lists

### Declaring

```
list Numbers<Integer>
list People<Person>
```

`list X<T>` declares a fixed-size, homogeneously-typed list. List elements are always nodes — the auto-wrapping happens automatically when the element type is a primitive. `list Numbers<Integer>` is a list of `Integer` wrapper nodes; `list People<Person>` is a list of user-declared `Person` nodes.

### Constructing

```
xs: Numbers[1, 2, 3]
```

The list takes its size from the construction. There is no resize, append, or remove in v0.

### Indexing

```
xs[0]              // -> the element at index 0
xs[0].value        // -> 1 (the underlying integer, after auto-wrap)
```

Index expressions take an `Integer` index. Out-of-bounds indexing is undefined behavior in v0 (no runtime check).

### Length

```
xs.length          // -> 3
```

`.length` is `Integer`.

### Hashing

```
xs.hash            // content hash — same as another Numbers[1, 2, 3] anywhere in memory
```

A list hashes the same way nodes do, with element hashes substituted for element pointers. Two structurally identical lists hash identically regardless of memory location.

### Display

```
print(xs)          // -> Numbers[Integer { value: 1 }, Integer { value: 2 }, Integer { value: 3 }]
```

Display renders every node uniformly as `TypeName { field: value, ... }`, including the built-in primitive wrappers. To get the bare value for a primitive-wrapped element, dereference: `print(xs[0].value)` → `1`.

### Element mutation

Not supported in v0. `xs[0] = 99` is a parse error.

---

## What's deliberately not here yet

These are documented elsewhere or coming soon. Don't assume any of them work:

- **Iteration**: `for x in y`. Not yet — once it lands, every node will be implicitly iterable as a length-1 list.
- **`map` / `filter` / `reduce`** as builtins.
- **Element mutation** on lists: `xs[i] = v`.
- **Resizable / appendable lists.**
- **Anonymous nodes**: `___`. Parser accepts; typechecker rejects.
- **Float printing.** Compiler error if you try.
- **Block comments.**
- **Multi-owner / DAG-shaped node ownership.** Today every node has at most one parent (a tree). Sharing a node between two parents is silently allowed by the compiler but produces stale hashes — the design discussion is open.
- **User-overridable Display.**

---

## Hashing semantics, in detail

This section is more spec-y than the rest. Skip unless you care.

A node in memory has this layout:

```
offset  0: hash       (i64 LE)         — content hash, written by the runtime
offset  8: parent_ptr (i32 LE)         — 0 if no parent (root), else owner's address
offset 12: type_id    (i32 LE)         — assigned by the compiler, 1-based
offset 16+: fields contiguous, 8-byte aligned for i64/f64
```

Strings have an identical header shape with a reserved `type_id = 0x80000001` and payload `[length: i32][bytes...]`.

Hash computation (FNV-1a 64-bit):

1. Start with the bytes of `type_id` (4 bytes, little-endian).
2. Append the field bytes in declaration order.
3. **Substitution**: for any field that's a node-pointer or String-pointer, the runtime substitutes the *child node's stored hash* (8 bytes) for the *4 bytes of the pointer*. This is how the Merkle property propagates: a parent's hash incorporates its children's hashes, not the (incidental) memory addresses they live at.
4. FNV-1a over the resulting byte stream.

Mutation rehashes the owner first, then walks `parent_ptr` to root and rehashes each ancestor.

---

## Tooling cheat sheet

```sh
leighc run foo.l          # compile + run via wasmtime
leighc build foo.l        # writes foo.wasm + foo.layouts.json
```

The `.layouts.json` sidecar describes which payload offsets are pointers, used by non-Rust hosts (e.g. the browser harness in `web/`) to compute hashes correctly. Eventually this will be embedded in the WASM as a static descriptor table.
