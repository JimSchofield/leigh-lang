// list.l — fixed-size lists with auto-wrapped primitives, content-addressed.

list Numbers<Integer>

fn main -> Integer {
    xs: Numbers[1, 2, 3]

    print(xs.length)         // -> 3
    print(xs[0].value)       // -> 1
    print(xs[2].value)       // -> 3
    print(xs)                // -> Numbers[Integer { value: 1 }, ...]
    print(xs.hash)

    // Identical content -> identical hash, regardless of memory location.
    ys: Numbers[1, 2, 3]
    print(ys.hash)
    return 0
}
