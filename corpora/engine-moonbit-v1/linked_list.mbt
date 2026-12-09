///|
/// An immutable singly linked list.
pub enum List[T] {
  Nil
  Cons(T, List[T])
}

///|
pub fn[T] List::empty() -> List[T] {
  Nil
}

///|
pub fn[T] List::prepend(self : List[T], x : T) -> List[T] {
  Cons(x, self)
}

///|
pub fn[T] List::length(self : List[T]) -> Int {
  match self {
    Nil => 0
    Cons(_, tail) => 1 + tail.length()
  }
}

///|
pub fn[T, U] List::map(self : List[T], f : (T) -> U) -> List[U] {
  match self {
    Nil => Nil
    Cons(head, tail) => Cons(f(head), tail.map(f))
  }
}

///|
pub fn[T] List::reverse(self : List[T]) -> List[T] {
  fn go(acc : List[T], rest : List[T]) -> List[T] {
    match rest {
      Nil => acc
      Cons(x, xs) => go(Cons(x, acc), xs)
    }
  }

  go(Nil, self)
}

///|
pub fn[T] List::from_array(arr : Array[T]) -> List[T] {
  let mut out = Nil
  for i = arr.length() - 1; i >= 0; i = i - 1 {
    out = Cons(arr[i], out)
  }
  out
}

///|
pub fn[T : Show] List::to_array_string(self : List[T]) -> String {
  let parts = []
  let mut cur = self
  while true {
    match cur {
      Nil => break
      Cons(x, rest) => {
        parts.push(x.to_string())
        cur = rest
      }
    }
  }
  "[" + parts.join(", ") + "]"
}

///|
test "list" {
  let l = List::from_array([1, 2, 3])
  assert_eq(l.length(), 3)
  let doubled = l.map(fn(x) { x * 2 })
  inspect(doubled.to_array_string(), content="[2, 4, 6]")
  inspect(l.reverse().to_array_string(), content="[3, 2, 1]")
  let e : List[Int] = List::empty()
  assert_eq(e.prepend(5).length(), 1)
}
