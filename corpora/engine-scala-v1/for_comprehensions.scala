object Fors {
  val xs = List(1, 2, 3)
  val ys = List("a", "b")

  val product = for {
    x <- xs
    y <- ys
  } yield (x, y)

  val filtered = for (x <- xs if x % 2 == 1) yield x * 10

  val nested = for {
    x <- xs
    if x > 1
    z = x * x
    y <- ys
  } yield s"$y$z"

  def printAll(): Unit = {
    for (x <- xs; y <- ys) {
      println(s"$x-$y")
    }
    for (i <- 0 until 10 by 2) print(i)
    xs.foreach { x =>
      println(x)
    }
  }

  val opt = for {
    a <- Some(1)
    b <- Option(2)
  } yield a + b
}
