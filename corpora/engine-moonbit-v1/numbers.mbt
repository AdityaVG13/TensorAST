///|
/// Numeric literals of every flavour.
const MAX_ITER : Int = 1_000

///|
const PI : Double = 3.141_592_653

///|
let big : Int64 = 9_223_372_036_854_775_807L

///|
let unsigned : UInt = 42U

///|
let mask : Int = 0xFF_FF

///|
let octal : Int = 0o755

///|
let binary : Int = 0b1010_1010

///|
let tiny : Double = 1.0e-10

///|
let huge : Double = 6.02E+23

///|
let hexfloat : Double = 0x1.8p3

///|
let single : Float = 2.5F

///|
let trailing_dot : Double = 10.

///|
let big_n : BigInt = 12345678901234567890N

///|
fn clamp(x : Double, lo : Double, hi : Double) -> Double {
  if x < lo {
    lo
  } else if x > hi {
    hi
  } else {
    x
  }
}

///|
fn mean(xs : Array[Double]) -> Double {
  let mut s = 0.0
  for x in xs {
    s = s + x
  }
  s / xs.length().to_double()
}

///|
fn bits(x : Int) -> Int {
  let a = x & 0xF
  let b = x | 0x10
  let c = x ^ a
  let d = x << 2
  let e = x >> 1
  a + b + c + d + e
}

///|
fn tuple_fields() -> Int {
  let t = (1, 2.5, "three")
  let n = t.0
  let pair = ((1, 2), 3)
  n + pair.0.1
}

///|
test "numbers" {
  assert_eq(clamp(1.5, 0.0, 1.0), 1.0)
  assert_eq(mean([1.0, 2.0, 3.0]), 2.0)
  assert_eq(bits(3), 43)
  assert_eq(tuple_fields(), 3)
  assert_true(PI > 3. && PI < 4.)
  assert_eq(mask, 65535)
  assert_eq(-1.5.abs(), -1.5)
  let r = 0.5 * MAX_ITER.to_double()
  assert_eq(r, 500.0)
}
