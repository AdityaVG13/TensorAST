///|
pub enum JsonValue {
  Null
  Bool(Bool)
  Number(Double)
  Str(String)
  Arr(Array[JsonValue])
  Obj(Map[String, JsonValue])
} derive(Eq)

///|
pub fn JsonValue::stringify(self : JsonValue) -> String {
  match self {
    Null => "null"
    Bool(true) => "true"
    Bool(false) => "false"
    Number(n) => n.to_string()
    Str(s) => "\"" + s + "\""
    Arr(items) => {
      let parts = items.map(fn(v) { v.stringify() })
      "[" + parts.join(",") + "]"
    }
    Obj(m) => {
      let parts = []
      m.each(fn(k, v) { parts.push("\"\{k}\":\{v.stringify()}") })
      "{" + parts.join(",") + "}"
    }
  }
}

///|
fn depth(v : JsonValue) -> Int {
  match v {
    Arr([]) => 1
    Arr([first, .. rest]) => {
      let mut d = depth(first)
      for r in rest {
        d = @math.maximum(d, depth(r))
      }
      d + 1
    }
    Obj(m) if m.is_empty() => 1
    Obj(_) => 2
    _ => 0
  }
}

///|
fn sample() -> JsonValue {
  let m : Map[String, JsonValue] = {
    "name": Str("moon"),
    "version": Number(0.1),
    "tags": Arr([Str("lang"), Str("wasm")]),
    "stable": Bool(false),
  }
  Obj(m)
}

///|
fn builtin_json() -> Json {
  {
    "id": 1,
    "ratio": 1.5e-3,
    "items": [1, 2, 3],
    "nested": { "ok": true, "none": null },
  }
}

///|
test "json" {
  assert_eq(Null.stringify(), "null")
  assert_eq(Arr([Number(1.0), Bool(true)]).stringify(), "[1,true]")
  assert_eq(depth(sample()), 2)
  assert_eq(depth(Arr([Arr([Null])])), 2)
  let j = builtin_json()
  match j {
    { "id": Number(id, ..), .. } => assert_eq(id, 1.0)
    _ => fail("bad json")
  }
}
