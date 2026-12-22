//! Deterministic fuzzing: mutate valid programs and check that nothing
//! panics, overflows the stack or hangs. Failures print the iteration and the
//! exact input, so they are reproducible.

use std::panic::{AssertUnwindSafe, catch_unwind};

use ntek::lexer::Lexer;
use ntek_lsp::Server;
use ntek::{Engine, Limits, Value, json};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

const SEEDS: &[&str] = &[
    include_str!("../examples/spec_example.ntek"),
    include_str!("../examples/payload.ntek"),
    r####"let d: json = { a: [1, "x", null], b: { c: true } };
for k, v in d { print("{k}={v}"); }
print(serialize_pretty(d));"####,
    r####"json U = { n: str, a: option<int> };
let r: result<U, str> = deserialize<U>(`{"n":"x"}`);
if let ok(u) = r { print("{}", u.n); }
if let err(m) = r { print("{}", m); }"####,
    r####"fn fib(n: int): int { if n < 2 { return n; } return fib(n - 1) + fib(n - 2); }
let total: int = 0;
for i in 0..10 { total += fib(i); }
print("{}", total);"####,
    r####"let v: vec<float> = [1, 2.5];
v.push(3);
let i: int = 0;
while i < v.len() { v[i] *= 2; i += 1; }
print("{} {}", v, typeof(v[0]) == float);"####,
    r####"let s: str = "a" + "b";
let t: str = s == "ab" ? format("yes {s}") : "no";
print(t);
print("100%");"####,
    r####"enum Color { Red, Green, Blue }
fn name(c: Color): str { return match c { Color::Red => "r", Color::Green => "g", _ => "b" }; }
let c = Color::Green;
match c { Red => print("red"), Color::Green => { print("{}", name(c)); } Blue => {} }
let f = format("{c} {}", 1 + 1);
print(f);"####,
    r####"let d: json = {};
d.x = 1; d["y"] = [1, 2]; d.y.push(3);
if let some(v) = d.get("y") { print("{}", v); }
print("{} {}", d.keys(), d.remove("x"));"####,
];

const POOL: &[&str] = &[
    "{",
    "}",
    "(",
    ")",
    "[",
    "]",
    "<",
    ">",
    "\"",
    "\"\"\"",
    "'",
    "`",
    "\\",
    ";",
    ":",
    ",",
    ".",
    "..",
    "..=",
    "+",
    "-",
    "*",
    "/",
    "%",
    "=",
    "==",
    "!",
    "&&",
    "||",
    "?",
    "0",
    "1",
    "99999999999999999999",
    "9223372036854775807",
    "2.5",
    "let ",
    "const ",
    "fn ",
    "return ",
    "if ",
    "else ",
    "for ",
    "in ",
    "while ",
    "json ",
    "true",
    "false",
    "null",
    "print",
    "decode<",
    "deserialize<",
    "match ",
    "enum ",
    "import ",
    "=>",
    "::",
    "|",
    "_",
    "format(",
    "Color::Red",
    "{{",
    "}}",
    "\n",
    "\r\n",
    "é",
    "😀",
    "\u{0}",
    "/*",
    "*/",
    "//",
    "x",
    "int",
    "vec<int>",
    "some(",
    "none",
    "$",
    "#",
    "@",
    "\u{202e}",
];
const CHARS: &str = "{}()[]<>\"'`\\;:,.+-*/%=!&|?0123456789abx \n\té😀\u{0}$#@";

fn mutate(rng: &mut Rng, src: &str) -> String {
    let pool_chars: Vec<char> = CHARS.chars().collect();
    let mut chars: Vec<char> = src.chars().collect();
    for _ in 0..(1 + rng.below(4)) {
        match rng.below(6) {
            0 if !chars.is_empty() => {
                let i = rng.below(chars.len());
                let end = (i + 1 + rng.below(8)).min(chars.len());
                chars.drain(i..end);
            }
            1 => {
                let i = rng.below(chars.len() + 1);
                let piece: Vec<char> = POOL[rng.below(POOL.len())].chars().collect();
                let _ = chars.splice(i..i, piece);
            }
            2 if !chars.is_empty() => {
                let i = rng.below(chars.len());
                let end = (i + 1 + rng.below(40)).min(chars.len());
                let copy: Vec<char> = chars[i..end].to_vec();
                let at = rng.below(chars.len() + 1);
                let _ = chars.splice(at..at, copy);
            }
            3 if chars.len() > 1 => {
                let cut = rng.below(chars.len());
                chars.truncate(cut);
            }
            4 if !chars.is_empty() => {
                let i = rng.below(chars.len());
                chars[i] = pool_chars[rng.below(pool_chars.len())];
            }
            5 if !chars.is_empty() => {
                let (a, b) = (rng.below(chars.len()), rng.below(chars.len()));
                chars.swap(a, b);
            }
            _ => {}
        }
    }
    chars.into_iter().collect()
}

/// Run `body` on a thread with a large stack, so an accidental deep recursion
/// is a test failure rather than a crash of the whole test binary.
fn on_big_stack(body: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(body)
        .expect("spawn")
        .join()
        .expect("fuzz thread panicked");
}

fn seed_for(iteration: u64) -> u64 {
    0x9E37_79B9_7F4A_7C15u64.wrapping_mul(iteration + 1)
}

fn assert_no_panic(what: &str, iteration: u64, input: &str, f: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(f)).is_err() {
        panic!("{what} panicked at iteration {iteration} on input:\n{input:?}");
    }
}

fn quiet_engine() -> Engine {
    let mut engine = Engine::new();
    engine.on_print(|_| {});
    engine.set_limits(Limits {
        max_steps: Some(20_000),
        max_string_len: 100_000,
        max_collection_len: 1_000,
        max_output_bytes: 10_000,
        ..Limits::default()
    });
    engine
}

#[test]
fn compiling_mutated_programs_never_panics() {
    on_big_stack(|| {
        for i in 0..4_000u64 {
            let mut rng = Rng::new(seed_for(i));
            let seed = SEEDS[rng.below(SEEDS.len())];
            let src = mutate(&mut rng, seed);
            assert_no_panic("compile", i, &src, || {
                let _ = quiet_engine().compile(&src);
            });
        }
    });
}

#[test]
fn running_mutated_programs_never_panics_or_hangs() {
    on_big_stack(|| {
        for i in 0..1_000u64 {
            let mut rng = Rng::new(seed_for(i + 10_000));
            let seed = SEEDS[rng.below(SEEDS.len())];
            let src = mutate(&mut rng, seed);
            assert_no_panic("run", i, &src, || {
                let _ = quiet_engine().run(&src);
            });
        }
    });
}

#[test]
fn the_lexer_survives_arbitrary_unicode() {
    on_big_stack(|| {
        for i in 0..3_000u64 {
            let mut rng = Rng::new(seed_for(i + 20_000));
            let len = rng.below(60);
            let text: String = (0..len)
                .filter_map(|_| char::from_u32((rng.next() % 0x11_0000) as u32))
                .collect();
            assert_no_panic("lexer", i, &text, || {
                let _ = Lexer::new(&text).tokenize();
            });
        }
    });
}

const JSON_SEEDS: &[&str] = &[
    r#"{"a":[1,2.5,-3,1e3,true,null],"b":{"c":"d\n\u00e9\ud83d\ude00"},"e":[]}"#,
    r#"[[[[]]],{"x":{"y":{"z":[1]}}}]"#,
    r#""just a string with \"escapes\" and \\ backslashes""#,
    "12345678901234567890123456789",
];

#[test]
fn the_json_parser_never_panics_and_what_it_accepts_can_be_written() {
    on_big_stack(|| {
        for i in 0..20_000u64 {
            let mut rng = Rng::new(seed_for(i + 30_000));
            let seed = JSON_SEEDS[rng.below(JSON_SEEDS.len())];
            let text = mutate(&mut rng, seed);
            assert_no_panic("json", i, &text, || {
                if let Ok(value) = json::parse(&text) {
                    // anything it accepts must serialise without error
                    let written = value.to_json().expect("accepted json must serialise");
                    assert!(
                        json::parse(&written).is_ok(),
                        "re-parse failed for {written:?}"
                    );
                    let _ = value.to_json_pretty();
                    let _ = value.to_string();
                }
            });
        }
    });
}

fn msg(method: &str, id: Option<i64>, params: Value) -> Value {
    let mut fields = vec![
        ("jsonrpc", Value::Str("2.0".into())),
        ("method", Value::Str(method.into())),
        ("params", params),
    ];
    if let Some(id) = id {
        fields.push(("id", Value::Int(id)));
    }
    Value::json_object(fields)
}

#[test]
fn the_language_server_survives_mutated_documents_and_wild_positions() {
    on_big_stack(|| {
        for i in 0..400u64 {
            let mut rng = Rng::new(seed_for(i + 40_000));
            let seed = SEEDS[rng.below(SEEDS.len())];
            let text = mutate(&mut rng, seed);
            assert_no_panic("lsp", i, &text, || {
                let mut server = Server::new();
                let open = Value::json_object([(
                    "textDocument",
                    Value::json_object([
                        ("uri", Value::Str("file:///f.ntek".into())),
                        ("text", Value::Str(text.as_str().into())),
                    ]),
                )]);
                server.handle(&msg("textDocument/didOpen", None, open));
                let mut rng = Rng::new(seed_for(i));
                for (n, method) in [
                    "textDocument/hover",
                    "textDocument/completion",
                    "textDocument/definition",
                    "textDocument/documentSymbol",
                ]
                .iter()
                .cycle()
                .take(12)
                .enumerate()
                {
                    let params = Value::json_object([
                        (
                            "textDocument",
                            Value::json_object([("uri", Value::Str("file:///f.ntek".into()))]),
                        ),
                        (
                            "position",
                            Value::json_object([
                                ("line", Value::Int(rng.below(40) as i64 - 2)),
                                ("character", Value::Int(rng.below(120) as i64 - 2)),
                            ]),
                        ),
                    ]);
                    server.handle(&msg(method, Some(n as i64), params));
                }
            });
        }
    });
}
