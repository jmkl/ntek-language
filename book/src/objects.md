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
with `option<...>` (give `none` when there is no value).

```ntek
json Address = { city: str, zip: option<str> };
json Person = { name: str, home: Address };

let p: Person = { name: "Ada", home: { city: "Paris", zip: null } };

print("{p.name} lives in {p.home.city}");
```

A plain `json` value is flexible data with no fixed shape — handy
for data coming from outside (files, network, other programs):

```ntek
fn show(): result<str, str> {
    let data: json = json_parse("{\"name\": \"Ada\", \"age\": 36}")?;
    return ok(format("{} {}", data.get("name"), data.get("age")));
}

print(show());
```

To turn json text into a typed shape, use
`decode<YourShape>(value)` or `deserialize<YourShape>(text)`; both
give a `result` (see Errors).
