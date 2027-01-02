# Language Specification

**Status:** Current — describes the language as implemented\
**Version:** 0.3 (qualified module namespaces, Section 12; spawned
threads and `task<T>`, Section 11.6)

This specification defines a small, statically typed, Rust-inspired
scripting language designed for embedding in Rust applications and built
around producing and consuming JSON. It uses a tree-walking interpreter,
infers variable types when no annotation is given, supports automatic
integer-to-float conversion, declares named object types with `json`
and also provides a dynamic `json` type, and supports default function
arguments, `enum`/`match`, modules (`import`), and a standard library
of string, vector, and JSON methods.

The terms **MUST**, **MUST NOT**, **SHOULD**, and **MAY** are normative.

## 1. Language fundamentals

Property Specification

---

Typing Static
Execution Tree-walking interpreter
Variable declarations Type annotation optional; inferred from the initializer
Mutability `let` mutable, `const` immutable
Integer type `int` --- signed 64-bit
Float type `float` --- 64-bit floating point
String type `str`
Boolean type `bool`
Collections `vec<T>`, dynamic `json` arrays/objects
Object types Named schemas using `json`, plus the dynamic `json` type
Enums `enum` declarations, matched with `match`
Modules `import a::b;` loads `a/b.ntek` as module `b`, accessed qualified (`b::f()`); `import a::{x};` selectively imports items
Functions `fn`, with optional default arguments
Blocks `{ ... }`
Statement terminator `;`

The interpreter MUST parse and perform static type checking before
executing a program. Programs with syntax or type errors MUST NOT begin
execution.

## 2. Lexical conventions

Identifiers begin with a letter or underscore and may contain letters,
digits, and underscores.

Keywords:

```text
let const fn return try if else for in while json true false typeof
match enum import
```

The following words are ordinary identifiers that are resolved
contextually, not keywords: the type names `int` `float` `bool` `str`
`void` `vec` `option` `result` (the first four may also be used as
values, e.g. `typeof(x) == int`); `null` (the JSON null value); `some`
`ok` `err` `none` in patterns, `ok(..)`/`err(..)`/`some(..)` as
constructor expressions when followed by `(`; bare `none` as a
constructor expression (Section 10.6); and
`decode`/`deserialize` when followed
by `<Type>(...)`. The built-in names `print`, `format`, `serialize`,
`serialize_pretty`, and `json_parse` are likewise contextual.

Whitespace separates tokens. Newlines are generally insignificant except
inside multiline string literals. Statements MUST end with `;`.

Comments:

```rust
// Single-line comment

/*
   Multi-line comment
*/
```

Leading `#!...` lines (before the first token) are skipped: the
shebang line plus any further `#!` lines (`#!/usr/bin/env ntek`
plus `chmod +x` makes a script directly executable on Unix); a `#`
anywhere else is an error. Limit flags written as tokens on those
lines (`#!/usr/bin/env ntek --unlimited`, `--unlimited` or
`--untrusted`) are honored by the `ntek` CLI when no explicit limit
options were given — the CLI reads the lines itself, so this works
identically where the OS ignores the shebang (Windows: `ntek
associate` registers a per-user `.ntek` file association —
double-click, `.\script.ntek`, and bare `script` via PATHEXT) and
where `env` passes the flags as arguments (Unix).

## 3. Types

### 3.1 Primitive types

Type Description Runtime representation

---

`int` Signed integer `i64`
`float` Floating-point number `f64`
`bool` Boolean `bool`
`str` UTF-8 string Rust `String`
`void` No return value No value
`json` Dynamic JSON value JSON value (see Section 6.5)

`void` is only valid as a function return type. It MUST NOT be used as a
variable type.

### 3.2 Generic types

```rust
vec<int>
vec<str>
vec<json>
```

The initial generic types are:

- `vec<T>` --- dynamically sized, homogeneous array.
- `option<T>` --- optional value.
- `result<T, E>` --- success or error value.
- `fn(T1, T2) -> R` --- a lambda (closure) value type (Section 10.6).

`vec<T>` elements MUST have the declared element type. An empty vector
requires an explicit element type.

### 3.3 Type annotations are optional for variables

A `let` or `const` declaration MAY omit its type annotation. The type
is then inferred from the initializer and stays fixed for the lifetime
of the binding; reassigning a value of another type is a type error.

```rust
let age: int = 25;      // annotated
let name = "John";      // inferred: str
let active = true;      // inferred: bool
let scores = [10, 20];  // inferred: vec<int>
let body = { ok: true }; // inferred: json (a dynamic object)
```

An annotation is required when the initializer alone does not determine
the intended type — for example an empty vector (`let list: vec<int> =
[];`), a named schema (`let u: User = { ... };`), or an `option`
slot (`let slot: option<int> = null;`).

Type annotations remain required for function parameters and for the
fields of a `json` schema declaration.

### 3.4 Numeric compatibility

Automatic conversion from `int` to `float` is allowed.

```rust
let count: int = 10;
let value: float = count;
let result: float = count + 2.5;
```

Conversion from `float` to `int` MUST NOT happen implicitly.

```rust
let value: float = 10.5;
let count: int = value; // Type error
```

The implicit conversion does not apply inside generic types:
`vec<int>` is not assignable to `vec<float>`.

Explicit conversions are provided by the standard library: `int(x)`
(truncates a float), `float(x)`, and `str(x)` (any value to text).
See Section 11.3.

Integer division between two integers produces an integer. Division
involving at least one float produces a float.

## 4. Variables and constants

### 4.1 Mutable variables

`let` declares a mutable variable.

```rust
let age: int = 20;
age = 21;
age += 1;
```

Reassignment MUST preserve the declared (or inferred) type, subject to
the permitted `int`-to-`float` conversion.

### 4.2 Immutable constants

`const` declares an immutable binding.

```rust
const APP_NAME: str = "Ntek";
const MAX_ITEMS: int = 100;
```

Reassignment to a constant MUST produce a compile-time error.

### 4.3 Assignment operators

```rust
x = 10;
x += 5;
x -= 2;
x *= 3;
x /= 2;
```

Compound assignment follows the same type compatibility rules as its
corresponding arithmetic operation.

## 5. Collections

### 5.1 Vector declaration

```rust
let names: vec<str> = ["John", "Jane"];
let numbers: vec<int> = [10, 20, 30];
let empty: vec<int> = [];
```

Vectors are zero-indexed.

```rust
let first: int = numbers[0];
numbers[1] = 25;
```

Out-of-range indexing MUST produce a runtime error rather than undefined
behavior.

### 5.2 Vector operations

The following built-in operations are defined:

```rust
numbers.push(40);
let length: int = numbers.len();
```

- `push(value)` appends an element.
- `len()` returns the number of elements, `is_empty()` whether it is empty.
- `pop()` removes and returns the last element as `option<T>`.
- `insert(index, value)`, `remove(index)` (returns the element),
  `extend(other)`, `reverse()`, `sort()` (int/float/str elements only),
  and `clear()` modify the vector.
- `contains(x)`, `index_of(x)`, `first()`, `last()`, and `get(index)`
  query the vector; `slice(start, end)` returns a sub-vector with
  clamped indexes, and `join(sep)` joins the elements into a string.
- The slice syntax `v[a..b]` (bounds optional: `v[a..]`, `v[..b]`,
  `v[..]`) is a half-open sub-vector; unlike `.slice()` the bounds
  MUST be in range and `a <= b`, otherwise it is a runtime error. It
  applies to `vec<T>` (the result keeps the element type) and to
  dynamic `json` arrays; strings use `.slice(a, b)` instead.
- `choice()` returns a random element as `option<T>` (none when
  empty), and `shuffle()` reorders the vector in place (a random
  helper, see Section 11.3).
- The higher-order helpers of Section 10.6 are also methods:
  `v.map(f)`, `v.filter(f)`, `v.fold(init, f)` and `v.sort_by(f)`
  (exactly the free `map(v, f)` / `filter(v, f)` / `fold(v, init, f)`
  / `sort_by(v, f)` forms; they return a new value and never
  change the receiver).

Methods that change a vector require a mutable (`let`) place; calling
them on a `const` binding is a type error. Values are copied on
assignment and on function arguments (no aliasing).

## 6. Named object types

### 6.1 Declaration syntax

Named object types MUST use the `json` declaration form:

```rust
json Person = {
    name: str,
    age: int
};
```

This declares a named, statically typed object schema. It does not
create a runtime instance.

### 6.2 Object construction

```rust
let person: Person = {
    name: "John",
    age: 25
};
```

Object literals MUST contain all required fields. Fields MUST match
their declared types. Unknown fields MUST produce a type error.

For a field of type `option<T>`, `null` means `none` and a plain `T`
value is accepted as `some`. Object literals must still contain the
field (write `zip: null`); a _missing_ `option` field counts as `none`
only when decoding JSON text (Section 6.7).

A literal MAY end with a spread `..base` (struct update): the result
has `base`'s fields, overridden by the fields written before the
spread. `base` MUST have the schema being built (so
`let q: Point = { x: 10, ..p };` needs `p: Point`); with no expected
schema the base's schema decides the shape, and in a dynamic `json`
literal any object merges. Spreading a non-object is a runtime error.

```rust
let q: Point = { x: 10, ..p };
let d: json = { extra: true, ..p };
```

### 6.3 Field access and mutation

```rust
let name: str = person.name;
person.age = 26;
```

Field assignment MUST respect the declared field type and the mutability
of the containing binding.

### 6.4 Vectors of objects

```rust
let people: vec<Person> = [
    { name: "John", age: 25 },
    { name: "Jane", age: 30 }
];
```

### 6.5 Dynamic JSON

The `json` runtime type represents dynamic JSON data, distinct from a
named object declaration.

```rust
let data: json = {
    name: "John",
    age: 25
};
```

Dynamic JSON values do not receive the same compile-time field
guarantees as named object types. The `json` data model is `null`,
`bool`, numbers (`int`/`float`), `str`, arrays (which MAY mix element
types), and objects with string keys (written as identifiers or string
literals). Object keys are stored sorted, so output is deterministic.
New fields MAY be added by assignment, and nested assignment requires
the parent values to exist:

```rust
let d: json = { name: "Ann", tags: ["a", 1, true] };
d.email = "ann@example.com";
d["tags"][0] = "z";
d.tags.push(false);
```

Everything read out of a `json` value is itself `json`. Reading a
missing key with `d.k` or `d["k"]`, or indexing out of range, is a
runtime error; use `has`/`get` for optional access. A `json` slot
accepts any value, and a typed schema instance MAY be stored in a
`json` value. The methods available on `json` values are `len`,
`keys`, `values`, `has`, `get`, `remove`, `push`, `is_null`, `as_int`,
`as_float`, `as_str`, `as_bool`, and `as_vec` (the `as_*` methods
return `option<T>`). Mutating methods require a mutable binding.

An `option<T>` value stored in a `json` slot takes its JSON form:
`some(v)` is stored as `v` and `none` as `null`, so dynamic data never
hides an option wrapper (`d.a.as_str()` on `{ a: some("x") }` gives
`some("x")`, and `{ a: none }` reads back as `null`). A typed
`option<T>` slot (a variable, parameter, function return or schema
field declared `option<..>`) keeps the real option value.

### 6.6 Enums

Enums are declared at the top level:

```rust
enum Color { Red, Green, Blue }

let c = Color::Green;
```

Variants are written `Color::Green`. Enum values compare with `==`,
print as their variant name, and unit variants are represented in
JSON as their variant-name string. See Section 9.5 for `match`.

A variant MAY carry data, either tuple-style or with named fields:

```rust
enum Value {
    Int(int),
    Pair(int, str),
    Named { key: str, value: Value },
    Unit,
}
```

Tuple-style and named-style fields MUST NOT mix in one variant, and
named fields MUST have distinct names. A variant MAY reference its
own enum (values nest to any depth; the payload is heap-allocated).

Data variants are constructed Rust-style: tuple-style with a call
(`Value::Int(42)`), named-style with braces (`Shape::Rect { w: 1 }`);
the enum name is required (a bare `Value::Int` without arguments is a
type error for a data variant). Construction arguments are checked
against the declared field types; named construction MUST supply
exactly the declared fields. Patterns take the payload apart
(Section 9.5); matching a data variant by its bare name ignores its
payload.

In JSON a data variant is a tagged object: one tuple field is the
value itself (`{"Int": 42}`), several are an array
(`{"Pair": [1, "x"]}`), named fields are an object
(`{"Named": {"key": "k"}}`). `deserialize`/`decode` read all these
forms back (a one-field tuple also accepts the `[value]` array form)
and reject a bare variant-name string for a variant that carries
data; unit variants keep the bare-string form.

### 6.7 Serialize and deserialize

`serialize(v)` converts a typed or `json` value to compact JSON text,
`serialize_pretty(v)` to indented text. `json_parse(text)` parses JSON
text into a `json` value, returning `result<json, str>`.

`deserialize<T>(text)` and `decode<T>(j)` validate JSON text (or an
existing `json` value) against any JSON-shaped type `T` — primitives,
`vec<..>`, `option<..>`, schemas, enums, or `json` — and return
`result<T, str>`. Decoding is strict and error messages name the
failing path, e.g. `$.address: missing field 'city'`. Extra keys are
ignored; `float` accepts integers; `option<T>` accepts `null` or a
missing field.

## 7. Expressions and operators

### 7.1 Arithmetic

```text
+  -  *  /  %
```

### 7.2 Comparison

```text
==  !=  <  >  <=  >=
```

Comparison expressions return `bool`.

### 7.3 Logical operators

```text
&&  ||  !
```

Logical operators accept and return `bool`. They MUST use short-circuit
evaluation.

### 7.4 Ternary operator

```rust
let status: str = age >= 18 ? "adult" : "minor";
```

Both branches MUST produce compatible types. The expression's result is
the common type of the branches.

### 7.5 Operator precedence

From highest to lowest:

    Precedence Operators

---

             1 `()` `[]` `.`
             2 Unary `!` `-`
             3 `*` `/` `%`
             4 `+` `-`
             5 `<` `>` `<=` `>=`
             6 `==` `!=`
             7 `&&`
             8 `||`
             9 `?:`
            10 `=` `+=` `-=` `*=` `/=`

Assignment operators are right-associative. Other binary operators are
left-associative unless otherwise specified.

### 7.6 Range operators

`..` (exclusive upper bound) and `..=` (inclusive upper bound) form
integer ranges, used by `for` loops (Section 9.3). Range bounds MUST
be integers.

## 8. Strings

### 8.1 Standard strings

```rust
let message: str = "Hello World";
let another: str = 'Hello World';
```

Both quote styles represent string literals. They are single-line:
a raw newline in `"..."` or `'...'` is a lex error. The recognized
escapes are `\n` `\t` `\r` `\0` `\\` `\"` `\'`, plus `\e` (ESC,
U+001B), `\xNN` (exactly two hex digits) and `\uNNNN` (exactly four
hex digits) for writing control characters such as ANSI colour codes:
`"\e[31m"`, `"\x1b[31m"` and `"\u001B[31m"` are the same string. Any
other escape is a lex error.

### 8.2 Multiline template strings

Backticks define multiline template strings. There is no
triple-quoted (`"""`) string form.

```rust
let data = 12;
let result = `
console.log(${data})
`;
```

Inside a backtick string, `${expr}` interpolates any expression
(evaluated where the string literal appears), JS-style. Everything
else — including lone `{`, `}`, and `$` — is literal text, so embedded
JavaScript or JSON needs no brace escaping. No escape sequences are
processed (a backslash is an ordinary character). An empty `${}` or
an unclosed `${` is a parse error, and a literal `${` sequence cannot
be written directly (`$${x}` yields a literal `$` followed by the
value of `x`). Newline characters MUST be preserved, with CRLF line
endings normalized to LF. The only string forms are `"..."`, `'...'`,
and `` `...` ``; plain `"..."`/`'...'` strings never interpolate.

A backtick template cannot contain another backtick template inside an
interpolation (the first closing backtick ends the template); use a
`"..."/'...'` string inside `${...}` instead. Interpolating a `void`
value is a type error. Separately, `print`/`format` literals use
`{}`/`{name}` placeholders (Section 11.1); `{1 + 2}` is an error there
but valid as `${1 + 2}` in a backtick template.

### 8.3 String concatenation and methods

```rust
let message: str = "Hello " + "World";
```

The `+` operator concatenates strings when both operands are `str`
(`+=` is also allowed). String lengths and indexes count characters.
Indexing a string, `s[i]`, yields the i-th character as a
one-character `str`; a negative or out-of-range index is a runtime
error. Indexing is read-only: assigning through a string index
(`s[i] = ..`, including `+=`) is a type error.
The methods available on `str` values are `len`, `is_empty`,
`to_upper`, `to_lower`, `trim`, `trim_start`, `trim_end`, `contains`,
`starts_with`, `ends_with`, `find` (returns `option<int>`),
`replace`, `split`, `chars`, `slice` (indexes clamped), `repeat`,
`to_int`, and `to_float` (the last two return `option<..>`). The
single-character class methods `is_digit`, `is_alphabet`, `is_alnum`,
`is_whitespace`, `is_upper`, and `is_lower` return `bool`; each is
`false` unless the receiver is exactly one character of that class
(`is_digit` is ASCII-only, matching the `%d` pattern class; the rest
are Unicode-aware). Nothing mutates a string.

Four more methods match [Lua-style patterns](https://www.lua.org/pil/20.1.html)
against the string — a small backtracking matcher, not regular
expressions: `find_pat(pat)` returns `option<int>` (character index of
the first match), `match_pat(pat)` returns `option<str>` (the matched
text), `captures(pat)` returns `vec<str>` (the `(...)` capture groups of
the first match, or the whole match when the pattern has no groups;
empty when nothing matches), and `matches(pat)` returns `bool`. Pattern
syntax: literal characters, `.` (any char), `%a %c %d %l %p %s %u %w %x
%z` classes (uppercase negates; `%` plus a non-alphanumeric character is
that literal), `[...]` sets with ranges, `^`/`$` anchors, `(...)`
captures, and the quantifiers `*` (greedy 0+), `+` (greedy 1+), `-`
(lazy 0+), `?` (0 or 1) applied to the preceding atom (a quantifier with
no preceding atom is a literal character). Invalid patterns are runtime
errors, and matching is capped by a step limit derived from the
execution limits, so pathological patterns fail fast instead of hanging.
There are no backreferences and no balanced-match/frontier patterns.

## 9. Control flow

### 9.1 If / else

```rust
if age >= 18 {
    print("Adult");
} else if age >= 13 {
    print("Teen");
} else {
    print("Minor");
}
```

`else if` chains are allowed. Conditions MUST evaluate to `bool`.

`if` is also an expression: `let x = if c { 1 } else { 2 };`. In value
position an `else` is REQUIRED and each branch block MUST produce the
value (its tail expression, Section 10.4) or return on every path;
both branches MUST agree on one type (an expected slot, such as an
annotated binding or a return position, types them both). An
`if let` is a statement only.

```rust
let label: str = if n >= 0 { "non-negative" } else { "negative" };
```

### 9.2 While loops

```rust
let count: int = 0;

while count < 10 {
    count += 1;
}
```

The condition is evaluated before every iteration.

`break;` exits the innermost enclosing loop, and `continue;` skips to
its next iteration. Both are statements usable in `while`, range-`for`,
and collection-`for` bodies (including inside nested blocks and `match`
arms in the body), and MUST NOT appear outside a loop — a function or
lambda body starts a fresh loop context, so a `break` there does not
refer to a caller's loop. `break`/`continue` do not affect `return` or
`?` propagation, which still exit the enclosing function.

### 9.3 For loops

The language supports range-based iteration.

```rust
for x in 0..10 {
    print("{}", x);
}
```

`..` defines an exclusive upper bound.

```rust
for x in 0..=10 {
    print("{}", x);
}
```

`..=` defines an inclusive upper bound.

The range endpoints MUST be integers. The loop variable is immutable
within the loop body.

Collections may also be iterated:

```rust
for x in vec { }
for i, x in vec { }        // index, element
for x in json_array { }
for key, value in json_object { }
```

Loop variables are immutable and the two variables MUST be distinct.
The collection is iterated as a snapshot taken at loop entry, so
modifying it in the body does not affect the iteration. Iterating a
`json` value of the wrong kind is a runtime error.

### 9.4 If-let pattern matching

`if let` conditionally matches a value against a pattern.

```rust
if let some(name) = maybe_name {
    print("Hello {name}");
}
```

For result values:

```rust
if let ok(value) = operation() {
    print("{}", value);
} else {
    print("Operation failed");
}
```

Supported patterns:

Pattern Matches

---

`some(value)` `option<T>` containing a value
`none` Empty `option<T>`
`ok(value)` Successful `result<T, E>`
`err(error)` Failed `result<T, E>`
`name` Any value; binds it to `name`
`(p, q)` A tuple, element-wise (also `(p,)` for a 1-tuple; against a
dynamic `json` value, an array) - patterns nest, so
`if let (some(a), ok(b)) = ..` works
`Circle(p)` / `Circle(p, q)` A data variant; the payload is matched
against the patterns (Section 6.6)
`Rect { w }` / `Rect { w: x }` / `Rect { .. }` A named-style data
variant: bind, rename, or ignore the remaining fields

The binding introduced by a successful pattern is scoped to its
corresponding block. An `if let` may be followed by `else if ..`,
`else if let ..`, or a plain `else` block, exactly like `if`.

A plain `str` or other ordinary value MUST NOT be matched with `ok()` or
`some()`.

### 9.5 Match

`match` may be used as a statement or as an expression.

```rust
enum Color { Red, Green, Blue }

fn name(c: Color): str {
    return match c {
        Color::Red => "r",
        Color::Green | Color::Blue => "gb",
    };
}
```

`{` directly after `=>` always starts a **block** arm (in statement
and expression matches alike), so an arm returning an object literal
needs parentheses: `_ => ({ a: 1 })`. In a `match` used as a value a
block arm contributes the block's tail value (Section 10.4), so both
styles are fine where a value is expected:

```rust
fn run_label(label: str): bool {
    return match label {
        "a" => { do_a(); true }
        _ => false,
    };
}
```

Patterns are `_` (matches anything), a name (binds the value),
`Enum::Variant` (a bare variant name also works when the value's enum
type is known), data-variant payloads `Circle(p, q)` and named-style
`Rect { w }` / `Rect { w: x }` / `Rect { .. }` (Section 6.6; matching
a data variant by its bare name ignores its payload),
integer/string/bool literals, `none`, `some(p)`, `ok(p)`, `err(p)`,
tuple patterns `(p, q)` (also `(p,)` for a 1-tuple; against a dynamic
`json` value a tuple pattern matches an array element-wise), and
alternatives `A | B`. Alternatives MUST NOT bind variables, including
inside a tuple alternative. A `match` MUST be exhaustive: every variant of an enum MUST
be covered, or a catch-all (`_` or a binding name) MUST be present;
matching a `json` value therefore needs a catch-all. Exhaustiveness
is checked statically.

## 10. Functions

### 10.1 Function declaration

```rust
fn do_stuff() {
    print("void");
}
```

A function name MAY be prefixed with a type (`fn Point::len(p: Point)`)
to declare a **method** of that schema: `p.len()` then calls it with `p`
as the first argument, and `Point::len(p)` calls it directly. The
receiver is an ordinary parameter (there is no `self`); the first
parameter's type MUST match the receiver. A method MUST NOT reuse the
name of a built-in method of its type (`vec::len`, `str::len`,
`Point::len` since a schema value is json, ...) - that is a type error.
Values are copied, so a method cannot mutate its receiver in place.

A function without a return type annotation returns `void`.

A function that returns a value MUST declare its return type —
returning a value from a function annotated `void` (explicitly or by
omission) is a type error:

```rust
fn get_age(): int {
    return 18;
}
```

### 10.2 Function parameters

All function parameters MUST have explicit type annotations.

```rust
fn greet(name: str) {
    print("Hello {name}");
}
```

### 10.3 Default arguments

Function parameters MAY specify default values.

```rust
fn greet(name: str, prefix: str = "Hello") {
    print("{prefix} {name}");
}
```

Calls:

```rust
greet("John");
greet("John", "Welcome");
```

Rules:

1.  Parameters with default values MAY be omitted at the call site.
2.  Parameters without default values MUST be supplied.
3.  Default values MUST be compatible with the parameter type.
4.  Parameters with default values MUST appear after parameters without
    defaults.
5.  Default expressions MUST be evaluated when the function is called,
    not when the function is declared.
6.  A caller MUST NOT skip an earlier optional positional parameter
    while supplying a later one. Named arguments are not part of the
    language.

### 10.4 Return values

```rust
fn get_message(): str {
    return "Hello";
}
```

A non-void function MUST return a compatible value on every reachable
execution path. Returning a value from a void function MUST produce a
type error.

The last expression of a function body MAY omit its `;`: its value is
the function's return value (implicit return, Rust-style):

```rust
fn pick(flag: bool): int {
    match flag {
        true => 1,
        false => 0,
    }
}

fn maybe(flag: bool): result<bool, str> {
    if flag {
        return ok(true);
    }
    ok(false)
}
```

The same applies to `if` and `match` as the final statement: an `if`
used as a value MUST have an `else`, both branches MUST produce the
return type (or return), and a `match` used as a value uses expression
arms (Section 9.5). In a `void` function a tail expression's value is
discarded. A block nested as the final statement contributes its own
tail value. `return expr;` keeps working everywhere and is still
required inside branches that do not end the function.

### 10.5 Function calls

```rust
let age: int = get_age();
do_stuff();
```

Functions are statically checked against their declared parameter and
return types.

Any argument may be labeled with its parameter name
(`move_to(y: 200, x: 10)`). Positional arguments fill the next
unbound parameters in declaration order; labeled arguments bind by
name in any order, and each argument is type-checked against the
parameter it binds to. Unknown labels, duplicate bindings, and
missing required parameters are type errors; unbound parameters
with defaults take their defaults (so a defaulted middle parameter
can be skipped). Labels are supported for script-defined functions
only — host functions, built-ins, methods, and function values
reject them (host registrations carry no parameter names).

`fn`, `json`, and `enum` declarations are only allowed at the top
level. Functions may be called before their declaration appears
(forward references) and may recurse; call depth is bounded by the
execution limits (Section 14.1). Values are copied into parameters.
`main()` is not called automatically.

### 10.6 Error propagation with `?`, and closures

The postfix `?` operator unwraps a `result<T, E>` or `option<T>`
operand (Rust-style propagation):

```rust
fn load(s: str): result<json, str> {
    let v: json = json_parse(s)?;
    return v;
}
```

On `ok(value)`/`some(value)` the expression yields the inner value. On
`err(e)` the enclosing function returns `err(e)` immediately (its
declared return type MUST be a `result` with the same error type); on
`none` it returns `none` (the declared return type MUST be an
`option`). A plain `T` returned from a `result<T, E>` (or `option<T>`)
function is wrapped as `ok(T)` (resp. `some(T)`), as in slots elsewhere.
A `json` operand is checked dynamically: `?` on a non-result/non-option
json value, or propagating `err` from an `option` function (resp.
`none`/null from a `result` function), is a runtime error. At script
top level `?` is a type error. Raised runtime errors (including host
errors) are _not_ caught by `?` — they abort the evaluation.

Scripts originate `result`/`option` values with the constructor
expressions `ok(expr)`, `err(expr)`, and `some(expr)`. `some(..)` infers
`option<T>` freely. `ok(..)` and `err(..)` are type-directed: they need
an expected `result<T, E>` slot (an annotated variable, a return
position, or a parameter), because the other type parameter cannot be
inferred from the argument alone; using them without such a slot is a
type error. Against a `json` slot they build the corresponding dynamic
value. The bare word `none` is likewise a type-directed constructor
expression for the empty option: it needs an expected `option<T>`
slot (or a `json` slot), and using it without one is a type error;
a qualified `mod::none` stays an ordinary path.

`option<T>` and `result<T, E>` values have one method:
`unwrap_or(fallback)` yields the inner value for `some(v)` / `ok(v)`,
and `fallback` (which MUST be a `T`) for `none` / `err(e)`. The
fallback is evaluated eagerly, like any argument.

The prefix `try` expression converts a _raised_ error into a value:
`try expr` evaluates `expr` and yields `result<T, str>` — `ok(value)`
on success, `err(message)` when evaluation raises. It composes with
`?`: `let text: str = (try read_file(p))?;`. Early returns (`?`, `return`)
inside the operand are not caught. In an expected `result<T, str>` slot
the operand is checked against `T`; `try` where the expected error type
is not `str` is a type error. There are no `try/catch` statements
(Section 18).

Because the ternary operator also uses `?`, postfix `?` is only
recognised when the following token cannot start a then-expression
(binary operators other than unary `-`, `.`, closers, `,`, `;`, `:`, or
a block-opening `{` as in `for x in f()? { ... }`). Continuations with
`[`, `(`, or unary `-` — `opt?[0]`, `opt?()`, `opt? - 1` — therefore
need parentheses around the `?` operand, e.g. `(opt?)[0]`; likewise a
ternary whose then-branch is an object literal needs parens:
`cond ? ({...}) : alt`.

Lambda expressions create closure values:

```rust
let inc: fn(int) -> int = |x| x + 1;
let add: fn(int, int) -> int = |a: int, b: int| a + b;
let five = || 5;
let apply: fn(fn(int) -> int, int) -> int = |f, x| f(x);
```

Parameter types may be omitted when an expected function type is known
(an annotated slot, a parameter of fn type, or a higher-order builtin);
otherwise every parameter MUST be annotated. The return type is the
expected type's when known, else inferred from an expression body, or
from the first `return expr;` of a block body (`|x: int| { ... }`); a
block that returns no value is `void`. Variables visible at the creation point are captured **by
value** as a snapshot: later mutation outside does not leak in, and
mutation inside does not leak out. Inside a lambda, `return` and `?`
refer to the lambda, and `break`/`continue` refer only to loops within
its body. Function values are callable like named functions, may be
stored in variables and passed as arguments, but cannot be serialized
to JSON.

The higher-order built-ins (soft built-ins, Section 11.3) take a
vector and a lambda:

- `map(vec, f)` — `f` applied to each element; returns a new vector.
- `filter(vec, pred)` — elements where `pred` returns `true`.
- `fold(vec, init, f)` — left fold: `f(acc, x)` per element from `init`.
- `sort_by(vec, key)` — stable ascending sort by the lambda's key;
  keys MUST be `int`, `float`, `str`, or `bool` (numbers compare across
  int/float).

## 11. Built-in functions

### 11.1 Print and format

`print` and `format` take a string literal with Rust-style
placeholders. The placeholders are checked when the script is compiled.

```rust
print("Hello World");
print("Hello {name}");
print("{} + {} = {}", 1, 2, 1 + 2);
print("{user.name} lives in {user.address.city}");
print("{{literal braces}} and {n}");
print("100%");            // % is an ordinary character in a {} template

let s = format("{name} is {n}");   // like print, but returns the string
```

- `{}` takes the next argument (any expression); `{name}` and
  `{a.b.c}` embed a variable or field path. Anything else (`{1 + 2}`,
  `{0}`, type characters like `{:?}`) is an error: pass the
  expression as an argument. A padding/precision spec is allowed.
- A placeholder MAY carry a Rust-style spec — `{}`, `{name}`,
  `{name:spec}`, `{:spec}` — with
  `spec = [fill][align][sign][width] [ "." precision ]` (no type
  characters). `align` is `<`, `>` or `^`; the default is left for
  strings and right for other values. A leading `0` before `width`
  zero-pads; any other `fill` MUST be followed by an `align`.
  `sign` (`+`/`-`) applies to numbers only (`+` forces the sign on
  positives). `precision` applies to floats (decimal places) and
  strings (truncate to that many characters); on any other value it
  is a runtime error. `width`/`precision` are bounded (100000); a
  malformed spec is a compile error. Text at least as wide as
  `width` is emitted unchanged.
- `{{` and `}}` are literal braces. The number of placeholders MUST
  match the number of supplied arguments exactly; unused or missing
  arguments are compile errors.
- Vectors, objects, and `null` print as (spaced) JSON; strings print
  as-is. Interpolating a `void` value is a type error.
- `print(value)` with a single non-literal argument prints it
  unchanged, so text held in a variable is never re-interpreted as a
  template: `let s = "100% {not a placeholder}"; print(s);` prints
  `s` verbatim. `format` requires a string literal first argument
  (`fmt` is an accepted alias spelling of `format` everywhere).
- Backtick template strings (Section 8.2) may span lines and
  interpolate `${expr}` directly, which makes them good templates for
  JSON or code (braces need no escaping), e.g.
  `` `{"id": ${id}, "name": ${serialize(name)}}` ``.
  `format` applied to a backtick template returns it unchanged and
  takes no extra arguments; `print` of a backtick template prints the
  interpolated string.

### 11.2 Type inspection

```rust
if typeof(age) == int {
    print("Integer");
}
```

`typeof(value)` returns a type descriptor, not a string. Type
descriptors MAY be compared with built-in type names.

For generic types, the returned descriptor MUST retain the generic type
information where available, such as `vec<int>`.

### 11.3 Conversions and math functions

`int(x)` converts a float to an int (truncating toward zero) and
accepts an int unchanged; `float(x)` converts an int or float;
`str(x)` converts any value to text. Method-style conversions also
exist: `x.to_int()` and `x.to_float()` on strings return `option<..>`.

The math functions are `abs`, `min`, `max`, `floor`, `ceil`, `round`,
`sqrt`, `pow`, `sin`, `cos`, and `atan2(y, x)` (angle in radians).
`rand()` returns a uniform float in [0, 1),
`rand_int(n)` a uniform int in [0, n) (`n` must be positive; a
non-positive max is a runtime error), `rand_range(lo, hi)` a uniform
int and `rand_float(lo, hi)` a uniform float in [lo, hi) (an empty
range is a runtime error); `v.choice()` and `v.shuffle()` are the
vector forms (Section 5.2). All are soft built-ins backed by a small
per-thread PRNG: not cryptographic, and not reproducible across runs.

Text encoding helpers: `base64_encode(text)` / `hex_encode(text)`
return encoded text, `base64_decode(text)` / `hex_decode(text)` return
`result<str, str>` (decoded bytes must be valid UTF-8),
`utf8_bytes(text)` returns the UTF-8 bytes as `vec<int>`, and
`utf8_from_bytes(bytes)` returns `result<str, str>`.

Character helpers for hand-written lexers and parsers: `ord(c)` returns
the Unicode code point of a one-character string (any other string is
a runtime error), and `chr(n)` returns the character for a code point
as `option<str>` (`none` when `n` is not a valid scalar value,
including surrogates and negatives).

The higher-order functions `map`, `filter`, `fold`,
and `sort_by` (Section 10.6) are likewise soft built-ins. The math,
random, encoding and higher-order names MAY be shadowed by user or
host functions; `print`, `format`, `typeof`, `int`, `float`, `str`,
`serialize`, `serialize_pretty`, `json_parse`, `decode`, and
`deserialize` are reserved and MUST NOT be redefined.

### 11.4 JSON functions

`json_parse(text)` returns `result<json, str>`; `serialize(v)` and
`serialize_pretty(v)` return JSON text. `deserialize<T>(text)` and
`decode<T>(j)` are described in Section 6.7. `decode` and
`deserialize` are the only names followed by a `<Type>` argument.

### 11.5 IO functions (host-registered)

The interpreter core is pure computation. Effectful functions are
*host* functions, registered by the embedder — canonically by
`ntek::register_io_fns` with `IoOptions` (used by the `ntek` CLI, which
enables all of them). A script evaluated by an engine without them
cannot call them (`unknown function` at compile time). Fallible IO
functions return `result<_, str>` with the OS error in the message, so
they compose with `?` (Section 10.6).

| Function | Signature | Notes |
|---|---|---|
| `read_file(path)` | `result<str, str>` | Whole file as UTF-8 text |
| `write_file(path, content)` | `result<void, str>` | Creates parent directories |
| `append_file(path, content)` | `result<void, str>` | Creates the file if missing |
| `read_lines(path)` | `result<vec<str>, str>` | Lines without terminators |
| `list_dir(path)` | `result<vec<str>, str>` | Entry names, sorted |
| `file_exists(path)` | `bool` | |
| `is_dir(path)` | `bool` | |
| `make_dir(path)` | `result<void, str>` | Recursive, like `mkdir -p` |
| `remove_file(path)` | `result<void, str>` | |
| `remove_dir(path)` | `result<void, str>` | Recursive delete |
| `move_path(src, dst)` | `result<void, str>` | Rename a file or directory; creates the destination's parent |
| `copy_file(src, dst)` | `result<void, str>` | Binary-safe file copy; creates the destination's parent |
| `copy_dir(src, dst)` | `result<void, str>` | Recursive binary-safe directory copy |
| `file_info(path)` | `result<json, str>` | `{size: int, modified_ms: int, is_dir: bool}` |
| `touch(path)` | `result<void, str>` | Create if missing; update access/modified times |
| `temp_dir()` | `result<str, str>` | New unique empty directory (under the IO root when set) |
| `temp_file()` | `result<str, str>` | New unique empty file (under the IO root when set) |
| `which(program)` | `option<str>` | Resolve a bare program name via `PATH` (with `PATHEXT` on Windows) |
| `env(name)` | `option<str>` | `none` when unset (empty stays `some`) |
| `cwd()` | `result<str, str>` | Current working directory (absolute) |
| `args()` | `vec<str>` | Script arguments (host-supplied) |
| `read_stdin()` | `str` | All of stdin to EOF |
| `read_line()` | `option<str>` | One line, terminator stripped; `none` at EOF |
| `eprint(text)` | `void` | Write text plus a newline to stderr |
| `now_ms()` | `int` | Milliseconds since the Unix epoch |
| `sleep_ms(ms)` | `void` | |
| `exit(code)` | `void` (never returns) | Only when the host opts in |
| `exec(argv)` | `result<str, str>` | Only when the host opts in; stdout on success, error text (exit code + stderr) otherwise; child stdin is empty |
| `exec_with(argv, opts)` | `result<str, str>` | `exec` with an options object `{stdin: str, cwd: str, env: {str: str}}` (all optional; `env` merges over the parent environment, unknown keys are errors); `cwd` resolves inside the IO root |
| `exec_detached(argv)` | `result<int, str>` | Only when the host opts in; starts the program without waiting and returns its process id (output discarded) |
| `kill_process(image)` | `result<bool, str>` | Only when the host opts in; kills processes by image name (`ok(true)` if one was killed, `ok(false)` if none ran) |
| `exec_lines(argv, on_line)` | `result<int, str>` | Only when the host opts in; calls `on_line(out, err)` for each stdout or stderr line as it arrives; the unused stream is `""`, ANSI color escapes are preserved, and the error text carries the exit code and stderr |
| `path_join(parts)` | `str` | Lexical join (pure, no IO root); `/`-separated output |
| `path_dirname(path)` | `str` | Parent directory (`""` when none) |
| `path_basename(path)` | `str` | Final component (`""` for root/empty) |
| `path_ext(path)` | `str` | Extension without dot (`""` when none) |
| `path_with_ext(path, ext)` | `str` | Replace/add extension (`""` removes it; leading dot optional) |
| `glob(pattern)` | `result<vec<str>, str>` | `*`/`?` per segment, `**` any depth; sorted relative or absolute paths in the pattern's style; symlinked dirs not descended |
| `now_iso()` | `str` | Current UTC time as `YYYY-MM-DDTHH:MM:SS.sssZ` |
| `format_iso(ms)` | `str` | Epoch milliseconds formatted like `now_iso()` |
| `parse_iso(text)` | `option<int>` | Parse ISO 8601 (`YYYY-MM-DDTHH:MM[:SS[.fff]](Z\|±HH:MM)`) to epoch ms; `none` when invalid; missing zone means UTC |

When the host sets an IO root directory, every filesystem path above is
resolved inside it (lexically normalised; escapes are errors, and
existence checks outside the root read as absent; `temp_dir`/`temp_file`
are created under the root). `which` is PATH metadata lookup and may
return a host path outside the root, although file operations on that
path are still resolved against the root. There is deliberately
no `set_env`: scripts cannot mutate the host's environment.

An opt-in _terminal_ host library exists behind the `terminal`
Cargo feature (`register_terminal_fns`; default builds link no
terminal crate). It registers `term_enter()` / `term_leave()`
(`result<void, str>`; raw mode + alternate screen + hidden cursor,
and the inverse restore), `term_clear()` (`result<void, str>`),
`term_at(x, y, text)` (`result<void, str>`),
`term_size()` (`result<vec<int>, str>`, `[cols, rows]`), and
`key_in(timeout_ms)` (`option<str>`; key names such as `"w"`,
`"up"`, `"enter"`, `"esc"`, `"ctrl-c"`, `none` on timeout). Scripts
must call `term_leave()` on every exit path. Two ready-made select
menus are included: `menu(title, items)` (`option<str>`) picks one
item and `menu_multi(title, items)` (`option<vec<str>>`) toggles
items with SPACE and confirms with Enter; arrows/j/k move, and
q/esc/ctrl-c cancels to `none`.

Editors always know this standard IO surface: the language server
generates it from the same registry the `ntek` CLI registers, so it
cannot drift. Host-_specific_ signatures (beyond the standard IO set)
come from the host's app manifest: a host that names itself with
`Engine::set_app_name` gets `<global module dir>/hosts/<name>.json`
written on every file compile (before checking), containing the app
name, the roots (folders of scripts compiled so far that still
exist), host types, and `hostFunctions` generated from its live
registry. The language server applies a manifest only to scripts
under one of its roots (most specific root wins, ties merge),
re-reads it per request, and lets app declarations win collisions;
app manifests are data-only (`hostFunctionsCommand` inside one is
never executed). The `ntek` CLI prints its IO declarations via
`ntek dump-hosts`. The older manual mechanisms — a hand-written
`ntek-lsp.json` (searched upward from the edited file), editor
`initializationOptions` declarations, a manifest
`hostFunctionsCommand`, and `extraManifestDirs` — are deprecated
and subject to deletion.

### 11.6 Threads: `spawn`, `task<T>`, and `sleep_ms`

`spawn(closure)` and `thread::spawn(closure)` run a zero-argument
closure on a new thread and return a `task<T>`, where `T` is the
closure's return type. `task.join()` waits for the thread and
returns `result<T, str>`: `ok(v)` on success, `err(message)` when
the task raised a runtime error. Joining is idempotent — every
clone of a handle yields the same result. Spawn all tasks first,
then join them, for parallelism; results are deterministic because
each is read through its own handle.

Tasks are structured: threads never outlive their run. A task that
is never joined is joined implicitly when the run — or the owning
task — finishes; if such a task failed, the run fails with a
runtime error naming the spawn site. The number of concurrently
running tasks is capped by `Limits::max_threads`; spawning beyond
the cap is a runtime error. All tasks share the run's step, time,
and output budgets (Section 14.1), and host cancellation stops
them at their next tick like any evaluation.

Closures capture by value (Section 10.6), so a task shares no
mutable script data with its parent: mutations inside the task do
not leak back. The one shared mutable state is the `@global`
store: a task starts from a snapshot (its captures, then the
store), and flushes its `@global` values to the store when it
finishes; `join()` refreshes the parent's bindings from the store,
in join order. Concurrent writes to the same `@global` from
sibling tasks are a last-finisher-wins race the programmer avoids
by joining in order.

With no expected function type, a block lambda's return type is
inferred from its first direct `return expr;` when that
type-checks against the parameters alone, falling back to `json`;
expression lambdas infer from their body as before.

`sleep_ms(ms)` (also `thread::sleep_ms(ms)`) sleeps for `ms`
milliseconds on the current thread; negative values sleep zero
times. It sleeps in short slices, so host cancellation and the
wall-clock limit interrupt it promptly, raising the same errors
as a step tick. `spawn` and `sleep_ms` are soft built-ins
(Section 11.3): a user or host function of the same bare name
shadows the flat spelling, never the `thread::` spelling.
`thread` is a built-in module name and MUST NOT be imported or
declared by user code.

## 12. Scope and name resolution

- Variables declared inside a block are scoped to that block.
- Function parameters are scoped to the function body.
- Inner scopes MAY shadow outer variables, and a `let`/`const` MAY
  shadow an earlier declaration of the same name in the same scope
  (Rust-style rebinding). The newest declaration wins from that
  point on: lookups, assignment and mutability checks use it, while
  anything that already copied the old value (a closure's capture,
  a stored `@global`) keeps it (values are copied, never aliased).
- A variable MUST be declared before it is referenced.
- Duplicate declarations in the same scope MUST produce a compile-time
  error.
- A function's local variables MUST NOT be accessible outside that
  function. Top-level variables ARE visible (and, if `let`, mutable)
  inside functions.
- Loop variables are scoped to the loop body and are immutable.

Modules: `import another;` loads `another.ntek`, and
`import utils::strings;` loads `utils/strings.ntek`, resolved from the
directory of the script being run, falling back to the per-user global
module directory (`%APPDATA%\ntek\` on Windows, `$XDG_CONFIG_HOME/ntek`
or `~/.config/ntek` elsewhere; `$NTEK_MODULE_DIR` overrides the
location) — so a personal library (`import fancylib;`) is importable
from any script. Host-provided loaders (an embedding app's own module
resolution, e.g. QuickRestore's) are unaffected by the global directory.
Each imported file is a module with its own namespace.
`import myutils;` binds the module name `myutils` in the importing
file; its items are accessed qualified: `myutils::do_task()`,
`myutils::BASE`, `myutils::Point` (as a type), `myutils::Op::Add`
(enum variant). `import util::strings;` loads `util/strings.ntek`
and binds the last segment, `strings`. A selective import
`import myutils::{do_task, other};` brings just those items into
the importing file's unqualified scope (the braces distinguish an
item from the file path `myutils::do_task`, which would load
`myutils/do_task.ntek`).

Inside a module file, its own declarations are referenced
unqualified, and its imports follow the same rules — they are not
re-exported to the importer (no transitive visibility). Two
modules may declare the same name; only collisions *within* one
file are errors: a duplicate module binding, a selective name
that collides with the file's own declarations or an earlier
import, or two declarations of one name in one module. Built-in
and host functions live in the unqualified (prelude) scope of
every file; the built-in `thread` module (Section 11.6) needs no
import. An imported file MAY contain only `import`, `fn`, `json`,
`enum`, `let`, `const`, and `@js` declarations; each file is
loaded once. Errors inside a module are reported with that
module's name and location.

## 13. Static type checking

The interpreter MUST validate:

- Variable declarations and assignments.
- Function argument counts and types, including defaults.
- Function return types and return paths.
- Object construction and field access.
- Vector element types and indexing expressions.
- Boolean conditions.
- Operator operand compatibility.
- `if let` pattern compatibility.
- Type conversions.
- Method existence, argument counts, and mutability of the receiver.
- `print`/`format` placeholder counts and embedded paths.
- `match` exhaustiveness and arm type compatibility.
- Enum variants, and the `<Type>` argument of `decode`/`deserialize`.
- Imports, qualified paths (`mod::item`, `mod::Enum::Variant`,
  qualified type names), and duplicate declarations within a module.

Type errors MUST be reported before program execution begins; nothing
runs if type checking fails. Compilation reports the first error
only (recovery is per top-level declaration: editors and
`ntek check` collect one error per broken declaration and report
them all; errors within a declaration still stop at the first).

The only implicit conversion is `int` to `float` (not inside generic
types). A `json` slot accepts any value; per-field guarantees for
dynamic JSON are runtime checks, not type errors.

## 14. Runtime behavior and errors

The interpreter MUST avoid undefined behavior.

Runtime errors include:

- Out-of-range vector or JSON-array indexing.
- Division by zero and integer overflow.
- Missing fields in dynamic JSON, and invalid field/index access on
  a `json` value of the wrong kind.
- Calling a method on a value of the wrong kind (reachable through
  dynamic `json`).
- Call-stack overflow, and exceeding an execution limit (Section 14.1).
- Calling a function with invalid runtime values through host-provided
  APIs.

Errors MUST include source location information (file, line, and
column, rendered with a caret under the offending span). Errors are
structured values (`ntek::Error`); malformed input and hostile scripts
produce errors, never panics or undefined behavior.

### 14.1 Execution limits

Every engine runs scripts under configurable `Limits`. A script that
exceeds a limit stops with a runtime error instead of hanging or
exhausting memory:

Limit Default Untrusted preset

---

`max_steps` 10,000,000 1,000,000
`max_duration` (none) 1 s
`max_call_depth` 128 64
`max_string_len` 16 MiB 256 KiB
`max_collection_len` 1,000,000 10,000
`max_value_depth` 64 32
`max_output_bytes` 16 MiB 64 KiB
`max_source_len` 4 MiB 256 KiB
`max_nesting` 200 100

The budgets are per run/call. In addition, JSON text is parsed with a
depth limit, and hostile nesting in source text is a parse error, not
a crash. There is no global memory cap beyond the per-value limits;
host functions are trusted and are not interrupted by these limits.

The Rust embedding layer MUST be able to receive and handle interpreter
errors without panicking.

## 15. Rust embedding requirements

The language is designed to be embedded in Rust applications.

The host API (`Engine`) supports:

- Registering Rust functions as script-callable functions
  (`register_fn`, arity 0–4), taking/returning `i64`, `f64`, `bool`,
  `String`, `Vec<T>`, `Option<T>`, `Result<T, E>`,
  `HashMap<String, T>`, `BTreeMap<String, T>`, and `json` values.
  A registered function may carry a documentation string
  (`set_host_doc`) that editor tooling shows on hover; it rides
  along in `host_signatures` and dump-hosts output as the `doc`
  field.
- Compiling source (`compile`), running it (`run`), and calling a
  compiled script function from Rust (`call_fn`), including
  file-based variants (`compile_file`/`run_file`) that resolve
  `import`s from disk; in-memory scripts use a module loader.
- Calling a closure value from Rust (`call_value`): a script can hand
  a function to the host (an event handler, a comparator) through a
  host function, and the host invokes it later with `Engine::call_value`,
  with the same top-level initialisation and `@global` persistence as
  `call_fn`.
- Re-entrant callbacks: host functions registered with
  `register_callback_fn` receive a `HostCtx` and may call script
  closures *while the script runs* (`ctx.call(&value, args)`), e.g. a
  host `each(items, |x| ...)`; the nested calls share the run's
  limits, abort flag and `@global` store. A callback host function
  called directly from Rust (`call_host_fn`) without a running
  interpreter is an error.
- Boilerplate-free registration with the `#[ntek_fn]` attribute
  macro (the `derive` feature): it generates `register_<name>(engine)`,
  converts parameters like `register_fn`, supports `&mut HostCtx` and
  `Callback` parameters, and turns `///` comments into host docs.
  Registration lists bind as a builder step:
  `engine.register(ntek::reg![f, g]).register(ntek::reg![h]);`
  (`register_all!(&mut engine, f, g);` is the imperative form). The
  macros are sugar over the APIs above; nothing requires them.
- Passing values between Rust and the interpreter (`Value`,
  `Value::from_json`, `value.to_json()`), including whole JSON trees.
- Setting execution `Limits`, and receiving printed output lines.
- Cooperative cancellation of long-running evaluations beyond the
  step/time limits: `engine.abort_handle()` returns a shareable
  token; `abort()` makes running evaluations fail at their next
  interpreter tick with a "cancelled by host" runtime error
  (sticky until `reset()`; per-engine, so a shared engine's
  concurrent runs cancel together; a host function blocked in its
  own work is not interrupted mid-call).
- Naming the app (`set_app_name`) so file compiles publish an editor
  manifest (`hosts/<name>.json` in the global module dir) with the
  app's roots, host types, and registry-generated signatures for the
  language server. Writing `ntek-lsp.json` manifests by hand
  (`write_host_manifest`) is the deprecated predecessor, subject to
  deletion.
- Declaring opaque host-defined types (`register_host_type`) that
  scripts use nominally in annotations (`let w: Window = ...`).
  Values cross via `Value::host(name, rust_value)` /
  `downcast_host`; the host type implements `Typed` (returning
  `Type::Host(name)`), `IntoValue`, and `FromValue`. Host values
  have no fields, methods, or operators (applying one is a type
  error), compare by identity, print as `<Name>`, and cannot be
  serialized to JSON. Registering a duplicate/invalid name panics
  (a host programming error).
- Receiving structured lex/parse/type/runtime errors (`ntek::Error`).

Host functions MUST declare their parameter and return types (inferred
from the Rust closure signature). Host-provided values MUST be checked
against the language's type system: a user script cannot redefine a
registered host function, and argument mismatches are type errors at
compile time or structured errors at runtime, never panics.

Registering host-defined types/objects for use inside scripts is not
supported. The interpreter MUST NOT require arbitrary native code
execution or unrestricted access to Rust internals.

## 16. Normative grammar (EBNF)

The following grammar defines the core syntax of the language as
implemented. It is intentionally limited to the features specified
above.

```ebnf
program          = { declaration | statement } ;

declaration      = variable_decl
                 | object_decl
                 | enum_decl
                 | import_stmt
                 | function_decl ;

variable_decl    = ( "let" | "const" ) identifier
                   [ ":" type ] "=" expression ";" ;

object_decl      = "json" identifier "="
                   "{" [ field_decl { "," field_decl } [ "," ] ] "}"
                   ";" ;

field_decl       = identifier ":" type ;

enum_decl        = "enum" identifier "{"
                   [ enum_variant { "," enum_variant } [ "," ] ] "}" ;

enum_variant     = identifier
                   [ "(" type { "," type } [ "," ] ")"          (* tuple-style *)
                   | "{" identifier ":" type
                        { "," identifier ":" type } [ "," ] "}" ] ;
                   (* named-style; the two forms MUST NOT mix *)

import_stmt      = "import" identifier { "::" identifier }
                     [ "::" "{" identifier { "," identifier } "}" ] ";" ;

function_decl    = "fn" identifier "(" [ parameters ] ")"
                   [ ":" type ] block ;

parameters       = parameter { "," parameter } ;

parameter        = identifier ":" type [ "=" expression ] ;

type             = primitive_type
                 | generic_type
                 | function_type
                 | identifier { "::" identifier } ;

primitive_type   = "int" | "float" | "bool" | "str"
                 | "json" | "void" ;

generic_type     = "vec" "<" type ">"
                 | "option" "<" type ">"
                 | "task" "<" type ">"
                 | "result" "<" type "," type ">" ;

function_type    = "fn" "(" [ type { "," type } ] ")" "->" type ;

statement        = variable_decl
                 | expression_stmt
                 | tail_expression
                 | return_stmt
                 | break_stmt
                 | continue_stmt
                 | if_stmt
                 | while_stmt
                 | for_stmt
                 | match_stmt
                 | block ;

expression_stmt = expression ";" ;

(* only as the last statement of a block: the block's value *)
tail_expression  = expression ;

return_stmt      = "return" [ expression ] ";" ;

break_stmt       = "break" ";" ;

continue_stmt    = "continue" ";" ;

if_stmt          = "if" expression block
                   [ "else" ( block | if_stmt ) ]
                 | "if" "let" pattern "=" expression block
                   [ "else" ( block | if_stmt ) ] ;

pattern          = pattern_alt { "|" pattern_alt } ;

pattern_alt      = identifier
                 | "_"
                 | identifier { "::" identifier }
                 | integer_literal
                 | "-" integer_literal
                 | string_literal
                 | boolean_literal
                 | "none"
                 | identifier { "::" identifier }
                     "(" pattern { "," pattern } ")"   (* some/ok/err,
                                                          data-variant payloads *)
                 | identifier { "::" identifier }
                     "{" [ pattern_binding
                           { "," pattern_binding } [ "," ] ] "}"
                 | "(" pattern ")"                    (* grouping *)
                 | "(" pattern { "," pattern } [ "," ] ")" ;

pattern_binding  = identifier                         (* shorthand: { w } *)
                 | identifier ":" identifier          (* rename:   { w: x } *)
                 | ".." ;                             (* rest:     { .. } *)

while_stmt       = "while" expression block ;

for_stmt         = "for" identifier [ "," identifier ] "in"
                   for_iterable block ;

for_iterable     = range_expr | expression ;

range_expr       = expression ( ".." | "..=" ) expression ;

match_stmt       = "match" expression "{"
                   { match_arm } "}" ;

match_expr       = "match" expression "{"
                   { match_arm_expr } "}" ;

match_arm        = pattern "=>" ( block | expression ) [ "," ] ;

match_arm_expr   = pattern "=>" ( block | expression ) [ "," ] ;
                (* `{` after "=>" is always a block; parenthesize
                   object literals: `_ => ({ a: 1 })` *)

block            = "{" { statement | declaration } "}" ;

expression       = assignment ;

assignment       = conditional
                 | postfix assignment_op assignment ;

assignment_op    = "=" | "+=" | "-=" | "*=" | "/=" ;

conditional      = logical_or
                   [ "?" expression ":" expression ] ;

logical_or       = logical_and { "||" logical_and } ;
logical_and      = equality { "&&" equality } ;

equality         = comparison { ( "==" | "!=" ) comparison } ;

comparison       = additive
                   { ( "<" | ">" | "<=" | ">=" ) additive } ;

additive         = multiplicative { ( "+" | "-" ) multiplicative } ;

multiplicative   = unary { ( "*" | "/" | "%" ) unary } ;

unary            = ( "!" | "-" | "try" ) unary
                 | postfix ;

postfix          = primary
                   { "(" [ arguments ] ")"
                   | "[" expression "]"
                   | "[" [ expression ] ".." [ expression ] "]"
                   | "." identifier
                   | "?"
                   | identifier { "::" identifier } "{"   (* named variant
                       identifier ":" expression            construction;
                       { "," identifier ":" expression }    the enum name is
                       [ "," ] "}" } ;                      required *)

arguments        = expression { "," expression } ;

primary          = integer_literal
                 | float_literal
                 | string_literal
                 | boolean_literal
                 | "null"
                 | identifier
                 | identifier { "::" identifier }
                 | "(" expression ")"
                 | array_literal
                 | object_literal
                 | match_expr
                 | lambda_expr
                 | decode_expr
                 | ( "ok" | "err" | "some" ) "(" expression ")"
                 | "none" ;

lambda_expr      = "|" [ lambda_params ] "|" lambda_body
                 | "||" lambda_body ;

lambda_params    = lambda_param { "," lambda_param } ;

lambda_param     = identifier [ ":" type ] ;

lambda_body      = block | binary_expr ;

decode_expr      = ( "decode" | "deserialize" ) "<" type ">"
                   "(" expression ")" ;

array_literal    = "[" [ expression { "," expression } ] "]" ;

object_literal   = "{"
                   [ object_field { "," object_field } [ "," ] ]
                   "}" ;

object_field     = ( identifier | string_literal ) ":" expression ;

boolean_literal  = "true" | "false" ;

string_literal   = double_quoted | single_quoted | raw_string ;
(* double_quoted / single_quoted: single-line, with escapes;
   raw_string: backtick-delimited template, may span lines, no escapes;
   `${expr}` interpolations; other braces/dollars are literal (Section 8.2).
   There is no triple-quoted string form. *)
```

Trailing commas are accepted in object literals and `json`
declarations; elsewhere they are errors. A generic type directly
followed by `=` lexes as `>` then `=`, so `vec<int>= []` is accepted.

Lexical rules for numeric and string literals, identifiers, and comments
are defined in Sections 2 and 8.

## 17. Conformance rules

An implementation claiming compatibility with this specification MUST
satisfy these requirements:

1.  Accept inferred variable types; require annotations on function
    parameters and `json` schema fields.
2.  Support mutable `let` and immutable `const`.
3.  Support `int`, `float`, `bool`, `str`, `void`, and dynamic `json`
    (including the `null` literal).
4.  Support `vec<T>`, `option<T>`, and `result<T, E>`.
5.  Support named object schemas using `json Name = { ... };`, `enum`
    declarations, and `match` with static exhaustiveness checking.
6.  Permit implicit `int`-to-`float` conversion, but not implicit
    `float`-to-`int`.
7.  Support functions with typed parameters, optional return types, and
    trailing default arguments.
8.  Support `if`/`else if`/`else`, `if let`, `while`, range- and
    collection-based `for`, and `match` as a statement and expression.
9.  Support `import` modules with per-file namespaces and
    qualified access (Section 12).
10. Support `print`/`format` with `{}`/`{name}` placeholders checked at
    compile time (`%` is not a placeholder), plus the standard library
    methods and JSON functions named in Sections 5, 6, 8, and 11.
11. Support the operators and precedence defined in Section 7, and the
    string forms of Section 8 (backtick for multi-line; no `"""` form).
12. Perform static type checking before execution; nothing runs when
    checking fails.
13. Enforce configurable execution limits (Section 14.1) as structured
    runtime errors.
14. Report runtime errors safely, without undefined behavior or
    interpreter panics.

## 18. Explicitly out of scope

The following features are not part of the language:

- Classes and inheritance.
- Interfaces and traits.
- Nested named function declarations (`fn`/`json`/`enum` are
  top-level only; lambdas are expressions, Section 10.6).
- Async/await (structured threads are in scope, Section 11.6).
- Generators and coroutines.
- Channels and other shared-memory primitives between tasks.
- Named function arguments.
- Variadic function parameters.
- Interpolation inside plain `"..."`/`'...'` strings (backtick
  templates and `print`/`format` literals interpolate; see Sections
  8.2 and 11.1), and nested backtick templates inside an interpolation
  (`null` is `none` where an `option<T>` is expected).
- User-defined operator overloading.
- Implicit `float`-to-`int` conversion.
- C-style `for` loops.
- `try/catch` statements (the `try` _expression_ of Section 10.6 is the
  error catcher; there is no catch block), and regular-expression
  engines (the Lua-style patterns of Section 8.3 cover core matching;
  a regex engine belongs in a host-registered library).
- Host-defined types usable inside scripts.

These features should not be added implicitly by an implementation
claiming compatibility with this specification.

## 19. Canonical examples

```rust
const APP_NAME: str = "Ntek";

json Person = {
    name: str,
    age: int
};

fn greet(person: Person, prefix: str = "Hello") {
    print("{}, {}", prefix, person.name);
}

fn get_age(): int {
    return 18;
}

fn is_adult(age: int): bool {
    return age >= 18;
}

fn main() {
    let person: Person = {
        name: "John",
        age: get_age()
    };

    let people: vec<Person> = [
        person,
        { name: "Jane", age: 25 }
    ];

    greet(person);
    greet(person, "Welcome");

    let count: int = 0;
    let ratio: float = count + 2.5;

    for i in 0..=10 {
        print("Index: {}", i);
    }

    while count < 5 {
        count += 1;
    }

    if is_adult(person.age) {
        print("Adult");
    } else {
        print("Minor");
    }

    let status: str = person.age >= 18
        ? "adult"
        : "minor";
}
```

The runnable file `examples/spec_example.ntek` expands the program
above to exercise the rest of the language — string/vector/JSON
methods, dynamic `json`, enums and `match` patterns, collection
loops, `format` templates, `serialize`/`deserialize`/`decode` error
paths, conversions, and the math functions. Modules are covered by
`examples/modules/pan.ntek`, and JSON payloads by
`examples/payload.ntek`.

## 20. Implementation note

The grammar describes the intended syntax. The parser and type checker
MUST additionally enforce semantic restrictions that EBNF cannot
express, especially parameter default ordering, assignment targets,
return-path completeness, and `if let` pattern compatibility.

The `json` keyword is interpreted as a named object declaration when
followed by an identifier and `=`, while `json` in a type position
denotes the dynamic JSON type.

`main()` is not called automatically; a program that wants one calls
it explicitly (as in Section 19). A top-level `return expr;` makes
`expr` the script's result. When a host calls a compiled script
function, top-level `let`/`const` declarations are re-initialized
first; other top-level statements are not re-run. The exception is
`@global NAME = expr;` (top level only, SCREAMING_SNAKE_CASE name,
always mutable): its value is seeded from the engine's persistent
global store — the initializer runs only when no value is stored —
and mutations are written back when the run or call finishes, so
`@global` values survive across executions on one engine.
`@js name(p: T, ...) { ... }@` (top level only) declares a raw
JavaScript snippet: the body is captured verbatim up to `}@` and is
not tokenized or checked. Calling the declaration binds
checker-validated positional arguments and yields a `js` value;
`serialize` renders it as an `async function` definition (with
runtime type guards for `bool`/`str`/`int`/`float`/`vec`
parameters) plus an awaited invocation with JSON-literal arguments.
`serialize` of the bare name renders the definition alone.

This completes the normative specification.
