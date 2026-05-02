// String.l — strings as first-class values, content-addressed.

node Greeting {
    text: String,
}

fn main -> Integer {
    g: Greeting { text: "hello world" }
    print(g.text)
    print(g.text.hash)
    print(g.hash)
    return 0
}
