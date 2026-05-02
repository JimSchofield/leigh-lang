// node.l — construct a node, read a field, read .hash.

node Point {
    x: Integer,
    y: Integer,
}

fn main -> Integer {
    p: Point { x: 3, y: 4 }
    print(p.x)
    print(p.y)
    print(p.hash)
    return 0
}
