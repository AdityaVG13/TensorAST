object Patterns {
  sealed trait Expr
  case class Num(v: Int) extends Expr
  case class Add(l: Expr, r: Expr) extends Expr
  case class Mul(l: Expr, r: Expr) extends Expr

  def eval(e: Expr): Int = e match {
    case Num(v)    => v
    case Add(l, r) => eval(l) + eval(r)
    case Mul(l, r) => eval(l) * eval(r)
  }

  def describe(x: Any): String = x match {
    case 0 | 1           => "small"
    case i: Int if i > 100 => "big int"
    case s: String       => s"string of ${s.length}"
    case (a, b)          => s"pair $a $b"
    case head :: tail    => s"list starting with $head"
    case Some(v) => v.toString
    case None => "none"
    case _               => "other"
  }

  def firstTwo(xs: List[Int]): Option[(Int, Int)] = xs match {
    case a :: b :: _ => Some((a, b))
    case _ => None
  }

  val pf: PartialFunction[Int, String] = {
    case 1 => "one"
    case 2 => "two"
  }
}
