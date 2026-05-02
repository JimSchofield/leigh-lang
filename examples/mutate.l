// mutate.l — verify that mutating a deep field rehashes the owner AND walks
// up the parent chain to rehash containers.

node Inner {
    v: Integer,
}

node Outer {
    label: Integer,
    child: Inner,
}

fn main -> Integer {
    a: Outer { label: 7, child: Inner { v: 99 } }
    print(a.hash)         // outer hash before
    print(a.child.hash)   // inner hash before

    a.child.v = 100

    print(a.hash)         // outer hash after — must differ
    print(a.child.hash)   // inner hash after — must differ
    return 0
}
