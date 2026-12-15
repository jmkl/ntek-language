# Vectors (lists)

A `vec<str>` is a list of strings, a `vec<int>` a list of numbers,
and so on. Numbering starts at 0. You can read and change items by
their number.

```ntek
let nums: vec<int> = [3, 1, 2];

nums.push(4);
nums.sort();

print("len={} first={} third={}", nums.len(), nums[0], nums[2]);
```

Prints `len=4 first=1 third=3`. Reading past the end is an error,
not a silent surprise.

Handy list methods: `push(x)` (add at the end), `pop()` (take the
last one off), `insert(i, x)`, `remove(i)`, `extend(other)`,
`reverse()`, `sort()`, `clear()`, `len()`, `is_empty()`,
`contains(x)`, `index_of(x)`, `first()`, `last()`, `get(i)`
(the safe reader — gives "nothing" instead of erroring when the
index is out of range; see Errors).
