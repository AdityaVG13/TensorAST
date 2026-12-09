object Types {
  type Callback = Int => Unit
  type StringMap[V] = Map[String, V]

  trait Container {
    type Elem
    def get: Elem
  }

  def first[A, B](pair: (A, B)): A = pair._1

  val handler: Callback = x => println(x)
  val fn: (Int, Int) => Int = (a, b) => a + b
  val curried: Int => Int => Int = a => b => a * b

  def lengths(xs: List[_ <: CharSequence]): List[Int] = xs.map(_.length)

  class Node[T](val value: T, val next: Option[Node[T]] = None)

  def tupled(x: Int)(y: String = "default"): (Int, String) = (x, y)

  val anon = new Container {
    type Elem = String
    def get: Elem = "anon"
  }

  def compose[A, B, C](f: B => C, g: A => B): A => C = a => f(g(a))
  val union: Int | String = 1
  def isString(x: Any): Boolean = x.isInstanceOf[String]
}
