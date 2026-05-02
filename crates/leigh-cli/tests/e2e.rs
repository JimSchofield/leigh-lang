use std::path::PathBuf;

fn example(name: &str) -> Vec<String> {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.pop();
    path.pop();
    path.push(format!("examples/{name}"));
    let src = std::fs::read_to_string(&path).unwrap();
    let compiled = leighc::compile(&src).expect("compile failed");
    let rt = leigh_runtime::Runtime::new();
    rt.run(&compiled.wasm, compiled.layouts).expect("run failed")
}

const FNV_OFFSET: u64 = 0xcbf29ce484222325;
const FNV_PRIME: u64 = 0x100000001b3;

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h = FNV_OFFSET;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

#[test]
fn hello_prints_string_wrapper() {
    // hello.l demonstrates positional-construction shorthand:
    //   node String: string
    //   n: String { "world" }
    //   print(n)        // -> String { value: "world" }
    assert_eq!(
        example("hello.l"),
        vec!["String { value: \"world\" }".to_string()]
    );
}

#[test]
fn node_constructs_and_hashes() {
    let lines = example("node.l");
    assert_eq!(lines.len(), 3, "expected 3 prints, got {lines:?}");
    assert_eq!(lines[0], "3");
    assert_eq!(lines[1], "4");
    let mut buf = Vec::new();
    // type_ids 1..=4 are reserved for the built-in primitive wrapper nodes
    // Integer/Float/Bool/String. The first user node (`Point`) gets id 5.
    buf.extend_from_slice(&5u32.to_le_bytes());
    buf.extend_from_slice(&3i64.to_le_bytes());
    buf.extend_from_slice(&4i64.to_le_bytes());
    let expected = fnv1a(&buf) as i64;
    assert_eq!(lines[2], expected.to_string());
}

#[test]
fn mutation_bubbles_hash_up() {
    let lines = example("mutate.l");
    assert_eq!(lines.len(), 4, "expected 4 prints, got {lines:?}");
    let outer_before = &lines[0];
    let inner_before = &lines[1];
    let outer_after = &lines[2];
    let inner_after = &lines[3];

    assert_ne!(
        inner_before, inner_after,
        "inner hash must change after mutation"
    );
    assert_ne!(
        outer_before, outer_after,
        "outer hash must change because of bubble-up rehash"
    );
}

#[test]
fn strings_first_class_and_hashed() {
    let lines = example("string.l");
    assert_eq!(lines.len(), 3, "expected 3 prints, got {lines:?}");
    assert_eq!(lines[0], "hello world");
    // Independently compute string's hash: type_id || length || bytes.
    let s = "hello world";
    let mut buf = Vec::new();
    buf.extend_from_slice(&0x8000_0001u32.to_le_bytes());
    buf.extend_from_slice(&(s.len() as u32).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
    let str_hash = fnv1a(&buf) as i64;
    assert_eq!(lines[1], str_hash.to_string(), "string content hash mismatch");
    // Outer Greeting hash should not equal the string's own hash.
    assert_ne!(lines[1], lines[2]);
}

#[test]
fn positional_construction_shorthand() {
    let lines = example("positional.l");
    assert_eq!(lines.len(), 3, "expected 3 prints, got {lines:?}");
    assert_eq!(lines[0], "Counter { value: 42 }");
    assert_eq!(lines[1], "42");
    // hash is content-determined; just verify it's some integer
    assert!(lines[2].parse::<i64>().is_ok(), "hash should be an integer, got {:?}", lines[2]);
}

#[test]
fn showcase_runs_end_to_end() {
    let lines = example("showcase.l");
    assert!(lines.len() > 30, "showcase output suspiciously short: {}", lines.len());
    // Spot-check key invariants by counting boolean comparisons.
    let bool_lines = lines.iter().filter(|l| *l == "true" || *l == "false").count();
    assert!(
        bool_lines >= 5,
        "expected multiple boolean comparisons, got {bool_lines}"
    );
}

#[test]
fn list_constructs_indexes_and_hashes() {
    let lines = example("list.l");
    assert_eq!(lines.len(), 6, "expected 6 prints, got {lines:?}");
    assert_eq!(lines[0], "3", "length");
    assert_eq!(lines[1], "1", "xs[0].value");
    assert_eq!(lines[2], "3", "xs[2].value");
    assert_eq!(
        lines[3],
        "Numbers[Integer { value: 1 }, Integer { value: 2 }, Integer { value: 3 }]",
        "Display"
    );
    // Same-content lists produce the same hash.
    assert_eq!(lines[4], lines[5], "list hash is content-addressed");
}

#[test]
fn display_renders_nested_nodes() {
    let lines = example("display.l");
    assert_eq!(lines.len(), 2, "expected 2 prints, got {lines:?}");
    assert_eq!(lines[0], "Person { name: \"Ada\", age: 36 }");
    assert_eq!(
        lines[1],
        "Pair { a: Person { name: \"Ada\", age: 36 }, b: Person { name: \"Linus\", age: 54 } }"
    );
}

#[test]
fn nested_node_is_content_addressed() {
    // examples/nested.l constructs two outer nodes whose inner contents are
    // structurally identical. Their outer hashes must match even though the
    // inner-pointer values differ.
    let lines = example("nested.l");
    assert_eq!(lines.len(), 4, "expected 4 prints, got {lines:?}");
    let outer_a_hash = &lines[0];
    let inner_a_hash = &lines[1];
    let outer_b_hash = &lines[2];
    let inner_b_hash = &lines[3];

    assert_eq!(
        inner_a_hash, inner_b_hash,
        "inner nodes have identical content -> identical hashes"
    );
    assert_eq!(
        outer_a_hash, outer_b_hash,
        "outer nodes' hashes should match because inner contents (not pointers) drive the hash"
    );
}
