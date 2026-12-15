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

Putting values in the declaration but handling them with `match`
means the checker reminds you if a new case is added and not yet
handled.
