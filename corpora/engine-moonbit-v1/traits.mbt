///|
pub(open) trait Animal {
  name(Self) -> String
  sound(Self) -> String
  speak(Self) -> String = _
}

///|
impl Animal with speak(self) {
  "\{self.name()} says \{self.sound()}"
}

///|
struct Dog {
  name : String
}

///|
struct Cat {
  name : String
  lives : Int
}

///|
impl Animal for Dog with name(self) {
  self.name
}

///|
impl Animal for Dog with sound(_self) {
  "woof"
}

///|
impl Animal for Cat with name(self) {
  self.name
}

///|
impl Animal for Cat with sound(self) {
  if self.lives > 1 {
    "meow"
  } else {
    "hiss"
  }
}

///|
impl Show for Cat with output(self, logger) {
  logger.write_string("Cat(")
  logger.write_string(self.name)
  logger.write_string(")")
}

///|
pub trait Measurable : Show {
  measure(Self) -> Int
}

///|
fn[T : Measurable] total(xs : Array[T]) -> Int {
  xs.fold(init=0, fn(acc, x) { acc + x.measure() })
}

///|
fn chorus(animals : Array[&Animal]) -> Array[String] {
  animals.map(fn(a) { a.speak() })
}

///|
test "animals" {
  let d = Dog::{ name: "Rex" }
  let c : Cat = { name: "Tom", lives: 9 }
  inspect(d.speak(), content="Rex says woof")
  inspect(c.speak(), content="Tom says meow")
  let all : Array[&Animal] = [d, c]
  assert_eq(chorus(all).length(), 2)
}
