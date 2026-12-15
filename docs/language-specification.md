# Language Specification

**Status:** Current — describes the language as implemented\
**Version:** 0.2 (revised; type annotations are optional, see Section 3.3)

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

  Property                Specification
  ----------------------- ---------------------------------------
  Typing                  Static
  Execution               Tree-walking interpreter
  Variable declarations   Type annotation optional; inferred from the initializer
  Mutability              `let` mutable, `const` immutable
  Integer type            `int` --- signed 64-bit
  Float type              `float` --- 64-bit floating point
  String type             `str`
  Boolean type            `bool`
  Collections             `vec<T>`, dynamic `json` arrays/objects
  Object types            Named schemas using `json`, plus the dynamic `json` type
  Enums                   `enum` declarations, matched with `match`
  Modules                 `import a::b;` loads `a/b.ntek` into a shared namespace
  Functions               `fn`, with optional default arguments
  Blocks                  `{ ... }`
  Statement terminator    `;`

The interpreter MUST parse and perform static type checking before
executing a program. Programs with syntax or type errors MUST NOT begin
execution.

## 2. Lexical conventions

Identifiers begin with a letter or underscore and may contain letters,
digits, and underscores.

Keywords:

``` text
let const fn return if else for in while json true false typeof
match enum import
```

The following words are ordinary identifiers that are resolved
contextually, not keywords: the type names `int` `float` `bool` `str`
`void` `vec` `option` `result` (the first four may also be used as
values, e.g. `typeof(x) == int`); `null` (the JSON null value); `some`
`ok` `err` `none` in patterns; and `decode`/`deserialize` when followed
by `<Type>(...)`. The built-in names `print`, `format`, `serialize`,
`serialize_pretty`, and `json_parse` are likewise contextual.

Whitespace separates tokens. Newlines are generally insignificant except
inside multiline string literals. Statements MUST end with `;`.

Comments:

``` rust
// Single-line comment

/*
   Multi-line comment
*/
```

## 3. Types

### 3.1 Primitive types

  Type      Description             Runtime representation
  --------- ----------------------- ------------------------
  `int`     Signed integer          `i64`
  `float`   Floating-point number   `f64`
  `bool`    Boolean                 `bool`
  `str`     UTF-8 string            Rust `String`
  `void`    No return value         No value
  `json`    Dynamic JSON value      JSON value (see Section 6.5)

`void` is only valid as a function return type. It MUST NOT be used as a
variable type.

### 3.2 Generic types

``` rust
vec<int>
vec<str>
vec<json>
```

The initial generic types are:

-   `vec<T>` --- dynamically sized, homogeneous array.
-   `option<T>` --- optional value.
-   `result<T, E>` --- success or error value.

`vec<T>` elements MUST have the declared element type. An empty vector
requires an explicit element type.

### 3.3 Type annotations are optional for variables

A `let` or `const` declaration MAY omit its type annotation. The type
is then inferred from the initializer and stays fixed for the lifetime
of the binding; reassigning a value of another type is a type error.

``` rust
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

``` rust
let count: int = 10;
let value: float = count;
let result: float = count + 2.5;
```

Conversion from `float` to `int` MUST NOT happen implicitly.

``` rust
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

``` rust
let age: int = 20;
age = 21;
age += 1;
```

Reassignment MUST preserve the declared (or inferred) type, subject to
the permitted `int`-to-`float` conversion.

### 4.2 Immutable constants

`const` declares an immutable binding.

``` rust
const APP_NAME: str = "PhotoCraft";
const MAX_ITEMS: int = 100;
```

Reassignment to a constant MUST produce a compile-time error.

### 4.3 Assignment operators

``` rust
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

``` rust
let names: vec<str> = ["John", "Jane"];
let numbers: vec<int> = [10, 20, 30];
let empty: vec<int> = [];
```

Vectors are zero-indexed.

``` rust
let first: int = numbers[0];
numbers[1] = 25;
```

Out-of-range indexing MUST produce a runtime error rather than undefined
behavior.

### 5.2 Vector operations

The following built-in operations are defined:

``` rust
numbers.push(40);
let length: int = numbers.len();
```

-   `push(value)` appends an element.
-   `len()` returns the number of elements, `is_empty()` whether it is empty.
-   `pop()` removes and returns the last element as `option<T>`.
-   `insert(index, value)`, `remove(index)` (returns the element),
  `extend(other)`, `reverse()`, `sort()` (int/float/str elements only),
  and `clear()` modify the vector.
-   `contains(x)`, `index_of(x)`, `first()`, `last()`, and `get(index)`
  query the vector; `slice(start, end)` returns a sub-vector with
  clamped indexes, and `join(sep)` joins the elements into a string.

Methods that change a vector require a mutable (`let`) place; calling
them on a `const` binding is a type error. Values are copied on
assignment and on function arguments (no aliasing).

## 6. Named object types

### 6.1 Declaration syntax

Named object types MUST use the `json` declaration form:

``` rust
json Person = {
    name: str,
    age: int
};
```

This declares a named, statically typed object schema. It does not
create a runtime instance.

### 6.2 Object construction

``` rust
let person: Person = {
    name: "John",
    age: 25
};
```

Object literals MUST contain all required fields. Fields MUST match
their declared types. Unknown fields MUST produce a type error.

For a field of type `option<T>`, `null` means `none` and a plain `T`
value is accepted as `some`. Object literals must still contain the
field (write `zip: null`); a *missing* `option` field counts as `none`
only when decoding JSON text (Section 6.7).

### 6.3 Field access and mutation

``` rust
let name: str = person.name;
person.age = 26;
```

Field assignment MUST respect the declared field type and the mutability
of the containing binding.

### 6.4 Vectors of objects

``` rust
let people: vec<Person> = [
    { name: "John", age: 25 },
    { name: "Jane", age: 30 }
];
```

### 6.5 Dynamic JSON

The `json` runtime type represents dynamic JSON data, distinct from a
named object declaration.

``` rust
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

``` rust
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

### 6.6 Enums

Enums are declared at the top level:

``` rust
enum Color { Red, Green, Blue }

let c = Color::Green;
```

Variants are written `Color::Green`. Enum values compare with `==`,
print as their variant name, and are represented in JSON as their
variant-name string. See Section 9.5 for `match`.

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

``` text
+  -  *  /  %
```

### 7.2 Comparison

``` text
==  !=  <  >  <=  >=
```

Comparison expressions return `bool`.

### 7.3 Logical operators

``` text
&&  ||  !
```

Logical operators accept and return `bool`. They MUST use short-circuit
evaluation.

### 7.4 Ternary operator

``` rust
let status: str = age >= 18 ? "adult" : "minor";
```

Both branches MUST produce compatible types. The expression's result is
the common type of the branches.

### 7.5 Operator precedence

From highest to lowest:

    Precedence Operators
  ------------ -------------------------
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

``` rust
let message: str = "Hello World";
let another: str = 'Hello World';
```

Both quote styles represent string literals. They are single-line:
a raw newline in `"..."` or `'...'` is a lex error. The recognized
escapes are `\n` `\t` `\r` `\0` `\\` `\"` `\'`; any other escape is a
lex error.

### 8.2 Multiline template strings

Backticks define multiline template strings. There is no
triple-quoted (`"""`) string form.

``` rust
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

``` rust
let message: str = "Hello " + "World";
```

The `+` operator concatenates strings when both operands are `str`
(`+=` is also allowed). String lengths and indexes count characters.
The methods available on `str` values are `len`, `is_empty`,
`to_upper`, `to_lower`, `trim`, `trim_start`, `trim_end`, `contains`,
`starts_with`, `ends_with`, `find` (returns `option<int>`),
`replace`, `split`, `chars`, `slice` (indexes clamped), `repeat`,
`to_int`, and `to_float` (the last two return `option<..>`). Nothing
mutates a string.

## 9. Control flow

### 9.1 If / else

``` rust
if age >= 18 {
    print("Adult");
} else if age >= 13 {
    print("Teen");
} else {
    print("Minor");
}
```

`else if` chains are allowed. Conditions MUST evaluate to `bool`.

### 9.2 While loops

``` rust
let count: int = 0;

while count < 10 {
    count += 1;
}
```

The condition is evaluated before every iteration.

### 9.3 For loops

The language supports range-based iteration.

``` rust
for x in 0..10 {
    print("{}", x);
}
```

`..` defines an exclusive upper bound.

``` rust
for x in 0..=10 {
    print("{}", x);
}
```

`..=` defines an inclusive upper bound.

The range endpoints MUST be integers. The loop variable is immutable
within the loop body.

Collections may also be iterated:

``` rust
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

``` rust
if let some(name) = maybe_name {
    print("Hello {name}");
}
```

For result values:

``` rust
if let ok(value) = operation() {
    print("{}", value);
} else {
    print("Operation failed");
}
```

Supported patterns:

  Pattern         Matches
  --------------- --------------------------------
  `some(value)`   `option<T>` containing a value
  `none`          Empty `option<T>`
  `ok(value)`     Successful `result<T, E>`
  `err(error)`    Failed `result<T, E>`
  `name`          Any value; binds it to `name`

The binding introduced by a successful pattern is scoped to its
corresponding block.

A plain `str` or other ordinary value MUST NOT be matched with `ok()` or
`some()`.

### 9.5 Match

`match` may be used as a statement or as an expression. As an
expression, every arm body MUST be an expression.

``` rust
enum Color { Red, Green, Blue }

fn name(c: Color): str {
    return match c {
        Color::Red => "r",
        Color::Green | Color::Blue => "gb",
    };
}
```

Patterns are `_` (matches anything), a name (binds the value),
`Enum::Variant` (a bare variant name also works when the value's enum
type is known), integer/string/bool literals, `none`, `some(p)`,
`ok(p)`, `err(p)`, and alternatives `A | B`. Alternatives MUST NOT bind
variables. A `match` MUST be exhaustive: every variant of an enum MUST
be covered, or a catch-all (`_` or a binding name) MUST be present;
matching a `json` value therefore needs a catch-all. Exhaustiveness
is checked statically.

## 10. Functions

### 10.1 Function declaration

``` rust
fn do_stuff() {
    print("void");
}
```

A function without a return type annotation returns `void`.

A function that returns a value MUST declare its return type —
returning a value from a function annotated `void` (explicitly or by
omission) is a type error:

``` rust
fn get_age(): int {
    return 18;
}
```

### 10.2 Function parameters

All function parameters MUST have explicit type annotations.

``` rust
fn greet(name: str) {
    print("Hello {name}");
}
```

### 10.3 Default arguments

Function parameters MAY specify default values.

``` rust
fn greet(name: str, prefix: str = "Hello") {
    print("{prefix} {name}");
}
```

Calls:

``` rust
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

``` rust
fn get_message(): str {
    return "Hello";
}
```

A non-void function MUST return a compatible value on every reachable
execution path. Returning a value from a void function MUST produce a
type error.

### 10.5 Function calls

``` rust
let age: int = get_age();
do_stuff();
```

Functions are statically checked against their declared parameter and
return types.

`fn`, `json`, and `enum` declarations are only allowed at the top
level. Functions may be called before their declaration appears
(forward references) and may recurse; call depth is bounded by the
execution limits (Section 14.1). Values are copied into parameters.
`main()` is not called automatically.

## 11. Built-in functions

### 11.1 Print and format

`print` and `format` take a string literal with Rust-style
placeholders. The placeholders are checked when the script is compiled.

``` rust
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
  `{0}`, `{:?}`) is an error: pass the expression as an argument.
- `{{` and `}}` are literal braces. The number of placeholders MUST
  match the number of supplied arguments exactly; unused or missing
  arguments are compile errors.
- Vectors, objects, and `null` print as (spaced) JSON; strings print
  as-is. Interpolating a `void` value is a type error.
- `print(value)` with a single non-literal argument prints it
  unchanged, so text held in a variable is never re-interpreted as a
  template: `let s = "100% {not a placeholder}"; print(s);` prints
  `s` verbatim. `format` requires a string literal first argument.
- Backtick template strings (Section 8.2) may span lines and
  interpolate `${expr}` directly, which makes them good templates for
  JSON or code (braces need no escaping), e.g.
  `` `{"id": ${id}, "name": ${serialize(name)}}` ``.
  `format` applied to a backtick template returns it unchanged and
  takes no extra arguments; `print` of a backtick template prints the
  interpolated string.

### 11.2 Type inspection

``` rust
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
`sqrt`, and `pow`. The math names MAY be shadowed by user or host
functions; `print`, `format`, `typeof`, `int`, `float`, `str`,
`serialize`, `serialize_pretty`, `json_parse`, `decode`, and
`deserialize` are reserved and MUST NOT be redefined.

### 11.4 JSON functions

`json_parse(text)` returns `result<json, str>`; `serialize(v)` and
`serialize_pretty(v)` return JSON text. `deserialize<T>(text)` and
`decode<T>(j)` are described in Section 6.7. `decode` and
`deserialize` are the only names followed by a `<Type>` argument.

## 12. Scope and name resolution

-   Variables declared inside a block are scoped to that block.
-   Function parameters are scoped to the function body.
-   Inner scopes MAY shadow outer variables.
-   A variable MUST be declared before it is referenced.
-   Duplicate declarations in the same scope MUST produce a compile-time
    error.
-   A function's local variables MUST NOT be accessible outside that
    function. Top-level variables ARE visible (and, if `let`, mutable)
    inside functions.
-   Loop variables are scoped to the loop body and are immutable.

Modules: `import another;` loads `another.ntek`, and
`import utils::strings;` loads `utils/strings.ntek`, resolved from the
directory of the script being run (or a host-provided loader). An
imported file MAY contain only `import`, `fn`, `json`, `enum`, `let`,
and `const` declarations. Everything a module declares joins one
shared namespace; each file is loaded once, and declaring the same
name twice is an error reported at the second declaration. Errors
inside a module are reported with that module's name and location.

## 13. Static type checking

The interpreter MUST validate:

-   Variable declarations and assignments.
-   Function argument counts and types, including defaults.
-   Function return types and return paths.
-   Object construction and field access.
-   Vector element types and indexing expressions.
-   Boolean conditions.
-   Operator operand compatibility.
-   `if let` pattern compatibility.
-   Type conversions.
-   Method existence, argument counts, and mutability of the receiver.
-   `print`/`format` placeholder counts and embedded paths.
-   `match` exhaustiveness and arm type compatibility.
-   Enum variants, and the `<Type>` argument of `decode`/`deserialize`.
-   Imports, and duplicate declarations across modules.

Type errors MUST be reported before program execution begins; nothing
runs if type checking fails. The checker reports the first error only.

The only implicit conversion is `int` to `float` (not inside generic
types). A `json` slot accepts any value; per-field guarantees for
dynamic JSON are runtime checks, not type errors.

## 14. Runtime behavior and errors

The interpreter MUST avoid undefined behavior.

Runtime errors include:

-   Out-of-range vector or JSON-array indexing.
-   Division by zero and integer overflow.
-   Missing fields in dynamic JSON, and invalid field/index access on
    a `json` value of the wrong kind.
-   Calling a method on a value of the wrong kind (reachable through
    dynamic `json`).
-   Call-stack overflow, and exceeding an execution limit (Section 14.1).
-   Calling a function with invalid runtime values through host-provided
    APIs.

Errors MUST include source location information (file, line, and
column, rendered with a caret under the offending span). Errors are
structured values (`ntek::Error`); malformed input and hostile scripts
produce errors, never panics or undefined behavior.

### 14.1 Execution limits

Every engine runs scripts under configurable `Limits`. A script that
exceeds a limit stops with a runtime error instead of hanging or
exhausting memory:

  Limit               Default        Untrusted preset
  ------------------- -------------- ------------------
  `max_steps`         10,000,000     1,000,000
  `max_duration`      (none)         1 s
  `max_call_depth`    128            64
  `max_string_len`    16 MiB         256 KiB
  `max_collection_len` 1,000,000     10,000
  `max_value_depth`   64             32
  `max_output_bytes`  16 MiB         64 KiB
  `max_source_len`    4 MiB          256 KiB
  `max_nesting`       200            100

The budgets are per run/call. In addition, JSON text is parsed with a
depth limit, and hostile nesting in source text is a parse error, not
a crash. There is no global memory cap beyond the per-value limits;
host functions are trusted and are not interrupted by these limits.

The Rust embedding layer MUST be able to receive and handle interpreter
errors without panicking.

## 15. Rust embedding requirements

The language is designed to be embedded in Rust applications.

The host API (`Engine`) supports:

-   Registering Rust functions as script-callable functions
    (`register_fn`, arity 0–4), taking/returning `i64`, `f64`, `bool`,
    `String`, `Vec<T>`, `Option<T>`, `Result<T, E>`,
    `HashMap<String, T>`, `BTreeMap<String, T>`, and `json` values.
-   Compiling source (`compile`), running it (`run`), and calling a
    compiled script function from Rust (`call_fn`), including
    file-based variants (`compile_file`/`run_file`) that resolve
    `import`s from disk; in-memory scripts use a module loader.
-   Passing values between Rust and the interpreter (`Value`,
    `Value::from_json`, `value.to_json()`), including whole JSON trees.
-   Setting execution `Limits`, and receiving printed output lines.
-   Receiving structured lex/parse/type/runtime errors (`ntek::Error`).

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

``` ebnf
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
                   [ identifier { "," identifier } [ "," ] ] "}" ;

import_stmt      = "import" identifier { "::" identifier } ";" ;

function_decl    = "fn" identifier "(" [ parameters ] ")"
                   [ ":" type ] block ;

parameters       = parameter { "," parameter } ;

parameter        = identifier ":" type [ "=" expression ] ;

type             = primitive_type
                 | generic_type
                 | identifier ;

primitive_type   = "int" | "float" | "bool" | "str"
                 | "json" | "void" ;

generic_type     = "vec" "<" type ">"
                 | "option" "<" type ">"
                 | "result" "<" type "," type ">" ;

statement        = variable_decl
                 | expression_stmt
                 | return_stmt
                 | if_stmt
                 | while_stmt
                 | for_stmt
                 | match_stmt
                 | block ;

expression_stmt = expression ";" ;

return_stmt      = "return" [ expression ] ";" ;

if_stmt          = "if" expression block
                   [ "else" ( block | if_stmt ) ]
                 | "if" "let" pattern "=" expression block
                   [ "else" block ] ;

pattern          = pattern_alt { "|" pattern_alt } ;

pattern_alt      = identifier
                 | "_" 
                 | identifier "::" identifier
                 | integer_literal
                 | "-" integer_literal
                 | string_literal
                 | boolean_literal
                 | "none"
                 | identifier "(" pattern ")"
                 | "(" pattern ")" ;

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

match_arm_expr   = pattern "=>" expression [ "," ] ;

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

unary            = ( "!" | "-" ) unary
                 | postfix ;

postfix          = primary
                   { "(" [ arguments ] ")"
                   | "[" expression "]"
                   | "." identifier } ;

arguments        = expression { "," expression } ;

primary          = integer_literal
                 | float_literal
                 | string_literal
                 | boolean_literal
                 | "null"
                 | identifier
                 | identifier "::" identifier
                 | "(" expression ")"
                 | array_literal
                 | object_literal
                 | match_expr
                 | decode_expr ;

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
9.  Support `import` modules with a single shared namespace.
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

-   Classes and inheritance.
-   Interfaces and traits.
-   Closures and anonymous functions; nested functions are rejected by
    the checker (`fn`/`json`/`enum` are top-level only).
-   Async/await and concurrency.
-   Generators and coroutines.
-   Named function arguments.
-   Variadic function parameters.
-   Interpolation inside plain `"..."`/`'...'` strings (backtick
    templates and `print`/`format` literals interpolate; see Sections
    8.2 and 11.1), nested backtick templates inside an interpolation,
    and `some(..)`/`ok(..)`/`err(..)` constructor expressions (`null`
    is `none` where an `option<T>` is expected).
-   `break` and `continue`.
-   User-defined operator overloading.
-   Implicit `float`-to-`int` conversion.
-   C-style `for` loops.
-   Exception handling with `try/catch`.
-   Host-defined types usable inside scripts, and multiple type-error
    diagnostics (the checker reports the first error only).

These features should not be added implicitly by an implementation
claiming compatibility with this specification.

## 19. Canonical examples

``` rust
const APP_NAME: str = "PhotoCraft";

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
first; other top-level statements are not re-run.

This completes the normative specification.
