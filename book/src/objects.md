# Objects and JSON

Describe a shape once with `json`, then build values of that shape
with `{...}`, and read parts with `.name`:

```ntek
json Person = { name: str, age: int };

let p: Person = { name: "Ada", age: 36 };

print("{p.name} is {p.age}");
```

Prints `Ada is 36`.

Bigger shapes can use smaller shapes, and a field can be optional
with `option<...>`:

```ntek
json Address = { city: str, zip: option<str> };
json Person = { name: str, home: Address };

let p: Person = { name: "Ada", home: { city: "Paris", zip: null } };

print("{p.name} lives in {p.home.city}");
```

`null` is accepted wherever an `option<T>` is expected (it means
`none`), and a plain value is accepted as `some`.

A plain `json` value is flexible data with no fixed shape — handy
for data coming from outside (files, network, other programs):

```ntek
fn show(): result<str, str> {
    let data: json = json_parse("{\"name\": \"Ada\", \"age\": 36}")?;
    return ok(format("{} {}", data.get("name"), data.get("age")));
}

print(show());
```

A dynamic object gains fields by assignment (`d.email = "...";`, or
`d["email"]`), and nested assignment works when the parents exist.

Options stored in a plain `json` value take their JSON form: `some(x)`
is stored as `x` and `none` as `null`, so dynamic data behaves like the
JSON it prints as:

```ntek
let o: option<int> = some(5);
let missing: option<int> = null;
let d: json = { a: o, b: missing };
print(d.a.as_int());   // some(5)
print(d.b);            // null
```

A typed `option<...>` slot (a variable, parameter, or schema field)
keeps the real option instead.

## json methods

| Method | Gives |
| --- | --- |
| `len()` | keys of an object / items of an array |
| `keys()` / `values()` | `vec<str>` / `vec<json>` |
| `has(k)` | `bool` |
| `get(k)` / `get(i)` | `option<json>` (never errors) |
| `remove(k)` | `option<json>` (the removed value) |
| `push(v)` | append to an array |
| `is_null()` | `bool` |
| `as_int()` `as_float()` `as_str()` `as_bool()` `as_vec()` | `option<...>` typed reads |

Reading a missing key with `d.k` / `d["k"]` is a runtime error; use
`has` / `get` for keys that may be absent.

## Text ↔ values

- `serialize(v)` → compact JSON `str`; `serialize_pretty(v)` →
  indented.
- `json_parse(text)` → `result<json, str>`.
- `decode<YourShape>(value)` and `deserialize<YourShape>(text)` turn
  json into a typed shape; both give a `result` that explains exactly
  where decoding failed (`$.address: missing field 'city'`).

```ntek
json User = { name: str, age: int };
let u: User = { name: "Ann", age: 30 };
let text: str = serialize(u);
if let ok(back) = deserialize<User>(text) {
    print("{} is {}", back.name, back.age);
}
```
