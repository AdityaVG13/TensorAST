import scala.collection.immutable.{Map, Set}

object Collections {
  val nums = List(1, 2, 3, 4, 5)
  val evens = nums.filter(_ % 2 == 0)
  val squares = nums.map(n => n * n)
  val total = nums.foldLeft(0)(_ + _)
  val pairs = nums.zip(nums.tail)
  val grouped = nums.groupBy(n => n % 3)
  val lookup: Map[String, Int] = Map("a" -> 1, "b" -> 2)
  val tags = Set("x", "y") ++ Set("z")
  val arr = Array.fill(3)(0)
  val vec = Vector(1, 2) :+ 3
  val prepended = 0 +: vec
  val combined = nums ::: List(6, 7)

  def stats(xs: Seq[Double]): (Double, Double) = {
    val mean = xs.sum / xs.size
    val variance = xs.map(x => math.pow(x - mean, 2)).sum / xs.size
    (mean, math.sqrt(variance))
  }

  val flat = List(List(1), List(2, 3)).flatten
  val chained = nums
    .filter(_ > 1)
    .map(_ * 10)
    .take(2)
  val isEmpty = !nums.isEmpty && nums.length > 0 || false
}
