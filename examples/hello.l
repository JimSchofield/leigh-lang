// hello.l — String is a built-in node type wrapping the string primitive.
// Positional construction works on any single-value node, including built-ins.

fn main -> Integer {
    n: String { "world" }
    print(n)
    return 0
}
