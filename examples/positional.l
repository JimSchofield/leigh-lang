// positional.l — single-field nodes can be constructed with a bare value.

node Counter: Integer

fn main -> Integer {
    c: Counter { 42 }
    print(c)             // -> Counter { value: 42 }
    print(c.value)       // -> 42
    print(c.hash)        // content hash of the node
    return 0
}
