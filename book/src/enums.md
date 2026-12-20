# Enums

An enum is a type that can be one of a few named values — like a
traffic light that is red, green, or blue, never purple.

```ntek
enum Color { Red, Green, Blue }

let c: Color = Color::Green;

let name: str = match c {
    Color::Red => "red",
    Color::Green => "green",
    Color::Blue => "blue",
};

print(name);
```

Prints `green`.

Because `match` on an enum must be exhaustive, the checker reminds
you when a new variant is added and not yet handled (see Match and
patterns for the full pattern language).

Other things enums do:

- Compare with `==`: `Color::Red == Color::Red`.
- Print as the variant name: `print(c)` shows `Green`.
- Serialize as JSON strings: `serialize(Color::Red)` is `"Red"`,
  and `deserialize<Color>("\"Red\"")` / `decode<Color>(json)` read
  them back.
- Be declared only at the top level of a file (like schemas and
  functions).

In an imported module they are reached through the module name:
`mod::Color::Green` (see Modules).
