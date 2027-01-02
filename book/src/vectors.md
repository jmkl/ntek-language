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

## Changing a vector

These need a `let` variable (not a `const`):

| Method | Does |
| --- | --- |
| `push(x)` | add at the end |
| `pop()` | take the last one off → `option<T>` |
| `insert(i, x)` | put `x` before position `i` |
| `remove(i)` | delete and return position `i` |
| `extend(other)` | append every item of another vector |
| `reverse()` | flip the order |
| `sort()` | sort int, float or str items |
| `clear()` | remove everything |

## Reading a vector

| Method | Gives |
| --- | --- |
| `len()` / `is_empty()` | `int` / `bool` |
| `contains(x)` / `index_of(x)` | `bool` / `option<int>` |
| `first()` / `last()` / `get(i)` | `option<T>` (safe, never errors) |
| `slice(start, end)` | a sub-vector, indexes clamped |

## Slices

`v[a..b]` is a sub-vector from `a` (inclusive) to `b` (exclusive);
either bound may be omitted (`v[a..]`, `v[..b]`, `v[..]` for a copy).
Unlike `.slice()`, out-of-range or reversed bounds are errors, not
clamped:

```ntek
let v: vec<int> = [0, 1, 2, 3, 4];
print(v[1..3]);    // [1, 2]
print(v[3..]);     // [3, 4]
print(v[..2]);     // [0, 1]
```

Slices work on `vec<T>` (the result keeps the element type) and on
dynamic `json` arrays; strings use `.slice(a, b)` instead.

## List helpers

`map(v, f)`, `filter(v, f)`, `fold(v, start, f)` and `sort_by(v, f)`
take a small function; they also work as methods:
`v.map(f).filter(g)` (see Closures).

```ntek
let words = ["bb", "a", "ccc"];
print(words.sort_by(|w| w.len()).join("-"));   // a-bb-ccc
print([1, 2, 3].join(", "));                    // 1, 2, 3
```
