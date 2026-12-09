///|
/// A generic stack backed by an array.
struct Stack[T] {
  mut items : Array[T]
  mut size : Int
}

///|
pub fn[T] Stack::new() -> Stack[T] {
  { items: [], size: 0 }
}

///|
pub fn[T] Stack::push(self : Stack[T], value : T) -> Unit {
  self.items.push(value)
  self.size = self.size + 1
}

///|
pub fn[T] Stack::pop(self : Stack[T]) -> T? {
  if self.size == 0 {
    None
  } else {
    self.size -= 1
    self.items.pop()
  }
}

///|
pub fn[T] Stack::peek(self : Stack[T]) -> T? {
  if self.size > 0 {
    Some(self.items[self.size - 1])
  } else {
    None
  }
}

///|
pub fn[T] Stack::is_empty(self : Stack[T]) -> Bool {
  self.size == 0
}

///|
pub fn[T : Show] Stack::to_string(self : Stack[T]) -> String {
  let buf = StringBuilder::new()
  buf.write_string("Stack[")
  for i, item in self.items {
    if i > 0 {
      buf.write_string(", ")
    }
    buf.write_string(item.to_string())
  }
  buf.write_string("]")
  buf.to_string()
}

///|
fn balanced(s : String) -> Bool {
  let st : Stack[Char] = Stack::new()
  for c in s {
    match c {
      '(' | '[' | '{' => st.push(c)
      ')' => if st.pop() != Some('(') { return false }
      ']' => if st.pop() != Some('[') { return false }
      '}' => if st.pop() != Some('{') { return false }
      _ => ()
    }
  }
  st.is_empty()
}

///|
test "stack" {
  let s = Stack::new()
  s.push(1)
  s.push(2)
  s.push(3)
  assert_eq(s.pop(), Some(3))
  assert_eq(s.peek(), Some(2))
  assert_false(s.is_empty())
  assert_true(balanced("([]{})"))
  assert_false(balanced("(]"))
}
