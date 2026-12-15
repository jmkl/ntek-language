# Closures and list helpers

A small anonymous function is written with `|...|`. It can be
stored in a variable and called like a normal function:

```ntek
let inc: fn(int) -> int = |x| x + 1;

print("{}", inc(41));
```

Prints `42`.

Four built-in helpers work on a list plus a small function like
that:

- `map(list, f)` — apply `f` to every item, collect the results
- `filter(list, f)` — keep only items where `f` says true
- `fold(list, start, f)` — combine all items into one value
- `sort_by(list, f)` — sort by the value `f` returns per item

```ntek
let nums: vec<int> = [1, 2, 3, 4];

let doubled: vec<int> = map(nums, |x| x * 2);
let evens: vec<int> = filter(nums, |x| x % 2 == 0);
let total: int = fold(nums, 0, |acc, x| acc + x);

print("{} {} {}", doubled[3], evens[1], total);
```

Prints `8 4 10`.
