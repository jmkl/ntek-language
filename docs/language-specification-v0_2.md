# Language Specification v0.2

**Status:** Normative draft\
**Version:** 0.2

This specification defines a small, statically typed, Rust-inspired
scripting language designed for embedding in Rust applications. It uses
a tree-walking interpreter, requires explicit variable type annotations,
supports automatic integer-to-float conversion, declares named object
types with `json`, and supports default function arguments.

The terms **MUST**, **MUST NOT**, **SHOULD**, and **MAY** are normative.

## 1. Language fundamentals

  Property                Specification
  ----------------------- ---------------------------------------
  Typing                  Static
  Execution               Tree-walking interpreter
  Variable declarations   Explicit type annotations required
  Mutability              `let` mutable, `const` immutable
  Integer type            `int` --- signed 64-bit
  Float type              `float` --- 64-bit floating point
  String type             `str`
  Boolean type            `bool`
  Collections             `vec<T>`
  Object types            Named declarations using `json`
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
```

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
  `json`    Dynamic JSON value      JSON value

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

### 3.3 Type annotations are mandatory

Every variable declaration MUST specify its type.

``` rust
let age: int = 25;
let name: str = "John";
let active: bool = true;
let scores: vec<int> = [10, 20, 30];
```

The following is invalid:

``` rust
let age = 25;
```

Type annotations are also required for function parameters and object
fields.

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

An explicit conversion mechanism, such as `int(value)`, MAY be provided
by the standard library.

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

Reassignment MUST preserve the declared type, subject to the permitted
`int`-to-`float` conversion.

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
-   `len()` returns the number of elements.

The vector implementation MAY provide additional operations in future
versions.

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
guarantees as named object types. Accessing an absent or incompatible
field MUST produce a runtime error or an explicit failure value,
depending on the operation's API.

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

## 8. Strings

### 8.1 Standard strings

``` rust
let message: str = "Hello World";
let another: str = 'Hello World';
```

Both quote styles represent string literals.

### 8.2 Multiline strings

Backticks define multiline string literals.

``` rust
let message: str = `THIS IS
A MULTILINE
STRING`;
```

The newline characters MUST be preserved. Backtick strings do not
perform interpolation in v0.2.

### 8.3 String concatenation

``` rust
let message: str = "Hello " + "World";
```

The `+` operator concatenates strings when both operands are `str`.

## 9. Control flow

### 9.1 If / else

``` rust
if age >= 18 {
    print("Adult");
} else {
    print("Minor");
}
```

Conditions MUST evaluate to `bool`.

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
    print("%", x);
}
```

`..` defines an exclusive upper bound.

``` rust
for x in 0..=10 {
    print("%", x);
}
```

`..=` defines an inclusive upper bound.

The range endpoints MUST be integers in v0.2. The loop variable is
immutable within the loop body.

### 9.4 If-let pattern matching

`if let` conditionally matches a value against a pattern.

``` rust
if let some(name) = maybe_name {
    print("Hello %", name);
}
```

For result values:

``` rust
if let ok(value) = operation() {
    print("%", value);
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

The binding introduced by a successful pattern is scoped to its
corresponding block.

A plain `str` or other ordinary value MUST NOT be matched with `ok()` or
`some()`.

## 10. Functions

### 10.1 Function declaration

``` rust
fn do_stuff() {
    print("void");
}
```

A function without a return type annotation returns `void`.

Functions returning values MUST declare their return type:

``` rust
fn get_age(): int {
    return 18;
}
```

### 10.2 Function parameters

All function parameters MUST have explicit type annotations.

``` rust
fn greet(name: str) {
    print("Hello %", name);
}
```

### 10.3 Default arguments

Function parameters MAY specify default values.

``` rust
fn greet(name: str, prefix: str = "Hello") {
    print("% %", prefix, name);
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
    while supplying a later one in v0.2. Named arguments are not part of
    this version.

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

## 11. Built-in functions

### 11.1 Print

``` rust
print("Hello World");
print("Hello %", name);
print("Name: %, Age: %", name, age);
```

`%` represents one argument. Each placeholder consumes exactly one
argument, in order. `%%` represents a literal percent sign.

The number of placeholders MUST match the number of supplied formatting
arguments.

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

## 12. Scope and name resolution

-   Variables declared inside a block are scoped to that block.
-   Function parameters are scoped to the function body.
-   Inner scopes MAY shadow outer variables.
-   A variable MUST be declared before it is referenced.
-   Duplicate declarations in the same scope MUST produce a compile-time
    error.
-   A function's local variables MUST NOT be accessible outside that
    function.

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

Type errors MUST be reported before program execution begins.

The only implicit numeric conversion in v0.2 is `int` to `float`.

## 14. Runtime behavior and errors

The interpreter MUST avoid undefined behavior.

Runtime errors include:

-   Out-of-range vector indexing.
-   Division by zero.
-   Missing fields in dynamic JSON.
-   Invalid dynamic JSON conversions.
-   Calling a function with invalid runtime values through host-provided
    APIs.

Errors SHOULD include source location information, including line and
column.

The Rust embedding layer MUST be able to receive and handle interpreter
errors without panicking.

## 15. Rust embedding requirements

The language is designed to be embedded in Rust applications.

The host API SHOULD support:

-   Registering Rust functions as script-callable functions.
-   Registering host-defined types and objects.
-   Passing values between Rust and the interpreter.
-   Executing source code.
-   Receiving returned values.
-   Receiving structured runtime and type errors.

Host functions MUST declare their parameter and return types.
Host-provided values MUST be checked against the language's type system.

The interpreter MUST NOT require arbitrary native code execution or
unrestricted access to Rust internals.

## 16. Normative grammar (EBNF)

The following grammar defines the core syntax of v0.2. It is
intentionally limited to the language features specified above.

``` ebnf
program          = { declaration | statement } ;

declaration      = variable_decl
                 | object_decl
                 | function_decl ;

variable_decl    = ( "let" | "const" ) identifier
                   ":" type "=" expression ";" ;

object_decl      = "json" identifier "="
                   "{" [ field_decl { "," field_decl } [ "," ] ] "}"
                   ";" ;

field_decl       = identifier ":" type ;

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
                 | block ;

expression_stmt = expression ";" ;

return_stmt      = "return" [ expression ] ";" ;

if_stmt          = "if" expression block
                   [ "else" ( block | if_stmt ) ]
                 | "if" "let" pattern "=" expression block
                   [ "else" block ] ;

pattern          = identifier
                 | "some" "(" identifier ")"
                 | "none"
                 | "ok" "(" identifier ")"
                 | "err" "(" identifier ")" ;

while_stmt       = "while" expression block ;

for_stmt         = "for" identifier "in" range_expr block ;

range_expr       = expression ( ".." | "..=" ) expression ;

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
                 | identifier
                 | "(" expression ")"
                 | array_literal
                 | object_literal ;

array_literal    = "[" [ expression { "," expression } ] "]" ;

object_literal   = "{"
                   [ object_field { "," object_field } [ "," ] ]
                   "}" ;

object_field     = identifier ":" expression ;

boolean_literal  = "true" | "false" ;
```

Lexical rules for numeric and string literals, identifiers, and comments
are defined in Sections 2 and 8.

## 17. Version 0.2 conformance rules

An implementation claiming v0.2 compatibility MUST satisfy these
requirements:

1.  Require explicit type annotations for every variable declaration and
    function parameter.
2.  Support mutable `let` and immutable `const`.
3.  Support `int`, `float`, `bool`, `str`, `void`, and dynamic `json`.
4.  Support `vec<T>`, `option<T>`, and `result<T, E>`.
5.  Support named object schemas using `json Name = { ... };`.
6.  Permit implicit `int`-to-`float` conversion, but not implicit
    `float`-to-`int`.
7.  Support functions with typed parameters, return types, and trailing
    default arguments.
8.  Support `if`, `else`, `if let`, `while`, and range-based `for`.
9.  Support the operators and precedence defined in Section 7.
10. Perform static type checking before execution.
11. Report runtime errors safely, without undefined behavior or
    interpreter panics.

## 18. Explicitly out of scope for v0.2

The following features are not part of this version unless explicitly
added later:

-   Classes and inheritance.
-   Interfaces and traits.
-   Modules and imports.
-   Closures and anonymous functions.
-   Async/await and concurrency.
-   Generators and coroutines.
-   Named function arguments.
-   Variadic function parameters.
-   String interpolation.
-   User-defined operator overloading.
-   Implicit `float`-to-`int` conversion.
-   C-style `for` loops.
-   Exception handling with `try/catch`.

These features should not be added implicitly by an implementation
claiming v0.2 compatibility.

## 19. Canonical examples

``` rust
const APP_NAME: str = "PhotoCraft";

json Person = {
    name: str,
    age: int
};

fn greet(person: Person, prefix: str = "Hello") {
    print("%, %", prefix, person.name);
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
        print("Index: %", i);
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

## 20. Implementation note

The grammar describes the intended syntax. The parser and type checker
MUST additionally enforce semantic restrictions that EBNF cannot
express, especially parameter default ordering, assignment targets,
return-path completeness, and `if let` pattern compatibility.

The `json` keyword is interpreted as a named object declaration when
followed by an identifier and `=`, while `json` in a type position
denotes the dynamic JSON type.

This completes the v0.2 normative specification.
