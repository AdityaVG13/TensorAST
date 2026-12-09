package shapes

trait Shape {
  def area: Double
  def name: String = getClass.getSimpleName
}

abstract class Polygon(val sides: Int) extends Shape

final case class Circle(radius: Double) extends Shape {
  def area: Double = math.Pi * radius * radius
}

case class Rect(w: Double, h: Double) extends Polygon(4) with Ordered[Rect] {
  def area: Double = w * h
  def compare(that: Rect): Int = area.compare(that.area)
}

sealed trait Color
case object Red extends Color
case object Green extends Color

class Counter private (private var count: Int) {
  def this() = this(0)
  def increment(): Counter = {
    count += 1
    this
  }
  override def toString: String = s"Counter($count)"
}

object Counter {
  def apply(): Counter = new Counter()
}

class Box[+A](val value: A) {
  def map[B](f: A => B): Box[B] = new Box(f(value))
}
