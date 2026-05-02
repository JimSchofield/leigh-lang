// showcase.l — a tour of Leigh.
//
// Runs through the language's surface area: every primitive wrapper, every
// kind of node and list construction, mutation bubbling up the parent chain,
// and content-addressed hashing.
//
// Run with: leighc run examples/showcase.l

// ============================================================================
// 1. Built-in primitive wrappers (Integer, Float, Bool, String).
// These are real, named, hash-bearing node types — usable without declaring
// any user types. Think of them as the "untyped" form of Leigh values.
// ============================================================================

// `node X: T` is shorthand for `node X { value: T }`.
node Counter: Integer
node Title: String

// User-defined multi-field node.
node Person {
    name: String,
    age: Integer,
}

// A nested tree.
node Address {
    street: String,
    city: String,
}

node Citizen {
    person: Person,
    address: Address,
}

// Lists of various element types.
list Numbers<Integer>          // list of Integer wrappers (auto-lifted from primitives)
list Words<String>             // list of String wrappers
list People<Person>            // list of user nodes

// ============================================================================

fn main -> Integer {
    // ------------------------------------------------------------------------
    // PRIMITIVE WRAPPERS — directly, without any user types.
    // Each Integer/Float/Bool/String { ... } is a real node with a content hash.
    // ------------------------------------------------------------------------

    a: Integer { 7 }
    print(a)                              // -> Integer { value: 7 }
    print(a.value)                        // -> 7
    print(a.hash)                         // content hash — same for any Integer { 7 }

    a2: Integer { 7 }
    print(a.hash == a2.hash)              // -> true (content-addressed equality)

    s: String { "hi" }
    print(s)                              // -> String { value: "hi" }
    print(s.value)                        // -> hi

    b: Bool { true }
    print(b)                              // -> Bool { value: true }
    print(b.value)                        // -> true

    // ------------------------------------------------------------------------
    // USER WRAPPER NODES — same pattern, with a custom label.
    // Single-value shorthand at both declaration AND construction.
    // ------------------------------------------------------------------------

    c: Counter { 42 }                     // positional: shorthand for { value: 42 }
    print(c)                              // -> Counter { value: 42 }
    print(c.value)                        // -> 42

    t: Title { "Leigh in 60 lines" }
    print(t)
    print(t.value)

    // Hash distinguishes by type label even when contents match.
    raw: Integer { 42 }
    print(c.hash == raw.hash)             // -> false: Counter and Integer differ

    // ------------------------------------------------------------------------
    // MULTI-FIELD NODES + NESTED TREES.
    // ------------------------------------------------------------------------

    ada: Person { name: "Ada", age: 36 }
    print(ada)                            // -> Person { name: "Ada", age: 36 }

    home: Address { street: "1 Lovelace Lane", city: "London" }
    citizen: Citizen { person: Person { name: "Ada", age: 36 }, address: home }
    print(citizen)
    print(citizen.person.name)
    print(citizen.address.city)

    // ------------------------------------------------------------------------
    // MUTATION BUBBLES UP THE PARENT CHAIN.
    // Every assignment recomputes the owner's hash and walks up to the root.
    // ------------------------------------------------------------------------

    before_root: citizen.hash
    before_addr: citizen.address.hash

    citizen.address.city = "Cambridge"

    print(before_root == citizen.hash)    // -> false (root rehashed)
    print(before_addr == citizen.address.hash)  // -> false (address rehashed)
    print(citizen.address.city)           // -> Cambridge

    // ------------------------------------------------------------------------
    // LISTS — fixed-size, content-addressed.
    // ------------------------------------------------------------------------

    // Primitive auto-lift: bare integers get wrapped into Integer { value: N }.
    xs: Numbers[1, 2, 3]
    print(xs.length)                      // -> 3
    print(xs[0].value)                    // -> 1
    print(xs[2].value)                    // -> 3
    print(xs)

    // The same content produces the same hash regardless of memory location.
    ys: Numbers[1, 2, 3]
    print(xs.hash == ys.hash)             // -> true

    // Different content -> different hash.
    zs: Numbers[1, 2, 4]
    print(xs.hash == zs.hash)             // -> false

    // List of strings.
    motto: Words["leigh", "is", "merkle"]
    print(motto)
    print(motto[1].value)                 // -> is

    // List of user nodes — no auto-lift, build them explicitly.
    crowd: People[
        Person { name: "Ada", age: 36 },
        Person { name: "Linus", age: 54 },
        Person { name: "Grace", age: 79 },
    ]
    print(crowd.length)                   // -> 3
    print(crowd[1].name)                  // -> Linus
    print(crowd)

    // You can also pass already-constructed wrappers into a primitive list.
    explicit: Numbers[Integer { 10 }, Integer { 20 }]
    print(explicit)                       // -> Numbers[Integer { value: 10 }, Integer { value: 20 }]

    // ------------------------------------------------------------------------
    // HASH PROPAGATION ACROSS NESTED LISTS-IN-NODES.
    // Any change anywhere in the tree produces a new root hash.
    // ------------------------------------------------------------------------

    snapshot1: citizen.hash
    citizen.person.age = 37
    snapshot2: citizen.hash
    print(snapshot1 == snapshot2)         // -> false

    return 0
}
