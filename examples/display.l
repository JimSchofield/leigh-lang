// display.l — auto-derived Display: print(node) renders TypeName { field: value, ... }.

node Person {
    name: String,
    age: Integer,
}

node Pair {
    a: Person,
    b: Person,
}

fn main -> Integer {
    p: Person { name: "Ada", age: 36 }
    print(p)

    pp: Pair { a: Person { name: "Ada", age: 36 }, b: Person { name: "Linus", age: 54 } }
    print(pp)
    return 0
}
