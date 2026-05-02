// nested.l — outer holds inner. Two outers with identical inner content
// must produce identical outer hashes (Merkle property).

node Inner {
    v: Integer,
}

node Outer {
    label: Integer,
    child: Inner,
}

fn main -> Integer {
    a: Outer { label: 7, child: Inner { v: 99 } }
    print(a.hash)
    print(a.child.hash)

    b: Outer { label: 7, child: Inner { v: 99 } }
    print(b.hash)
    print(b.child.hash)
    return 0
}
