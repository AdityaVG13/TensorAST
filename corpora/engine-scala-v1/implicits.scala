object Implicits {
  case class Meters(value: Double) extends AnyVal

  implicit class RichInt(val n: Int) extends AnyVal {
    def meters: Meters = Meters(n.toDouble)
    def times(f: => Unit): Unit = (1 to n).foreach(_ => f)
  }

  trait Show[A] {
    def show(a: A): String
  }

  object Show {
    def apply[A](implicit s: Show[A]): Show[A] = s
    implicit val intShow: Show[Int] = (a: Int) => s"Int($a)"
    implicit def listShow[A](implicit s: Show[A]): Show[List[A]] =
      (as: List[A]) => as.map(s.show).mkString("[", ", ", "]")
  }

  def display[A: Show](a: A): String = Show[A].show(a)

  def withContext[A](body: => A)(implicit ctx: String): A = {
    println(ctx)
    body
  }

  implicit val defaultCtx: String = "default"
  val distance = 5.meters
  val text = display(List(1, 2, 3))
}
